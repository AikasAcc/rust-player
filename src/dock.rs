//! The free layout: the panels of the main window as tabs that can be docked,
//! split and stacked. The header and the playback controls stay where the
//! fixed layout puts them; everything between them is the dock.

use crate::layout::{Layout, Side};
use crate::library::Sort;
use egui_dock::{DockState, NodeIndex};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Library,
    Playlists,
    Playlist,
    AlbumList,
    Queue,
    Track,
    Cover,
    Lyrics,
    Spectrum,
    /// Drawn by a Rhai script.
    Script,
}

impl Kind {
    pub const ALL: [Self; 10] = [
        Self::Library,
        Self::Playlists,
        Self::Playlist,
        Self::AlbumList,
        Self::Queue,
        Self::Track,
        Self::Cover,
        Self::Lyrics,
        Self::Spectrum,
        Self::Script,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Playlists => "Playlists",
            Self::Playlist => "Playlist",
            Self::AlbumList => "Album list",
            Self::Queue => "Queue",
            Self::Track => "Track",
            Self::Cover => "Cover",
            Self::Lyrics => "Lyrics",
            Self::Spectrum => "Spectrum",
            Self::Script => "Script panel",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub kind: Kind,
    /// Tells apart several panels of the same kind.
    #[serde(default)]
    pub id: u32,
    /// Levels of a further album list. `None` is the shared album list,
    /// whose levels are set in its view menu and kept in Settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// The script a script panel runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<std::path::PathBuf>,
}

impl Tab {
    pub fn new(kind: Kind, id: u32) -> Self {
        Self {
            kind,
            id,
            format: None,
            script: None,
        }
    }
}

/// What the free layout needs between frames but does not save.
#[derive(Default)]
pub struct Session {
    /// Tabs can be moved, closed and added only while this is on.
    pub editing: bool,
    /// A sort picked in the Library panel for the Playlist panel.
    pub pending_sort: Option<Sort>,
    /// The layout as last saved, to notice moved splitters and tabs.
    pub saved: Option<String>,
}

/// The free layout that matches a fixed one, as a starting point.
pub fn from_layout(layout: &Layout) -> DockState<Tab> {
    let mut state = DockState::new(vec![
        Tab::new(Kind::Playlist, 0),
        Tab::new(Kind::AlbumList, 0),
    ]);
    let tree = state.main_surface_mut();
    let library = vec![Tab::new(Kind::Library, 0)];
    // Each split returns the old node and the new one beside it. The
    // fraction is always the share of the left (or upper) of the two.
    let [center, sidebar] = match layout.sidebar {
        Side::Left => tree.split_left(NodeIndex::root(), 0.15, library),
        Side::Right => tree.split_right(NodeIndex::root(), 0.85, library),
    };
    tree.split_below(sidebar, 0.38, vec![Tab::new(Kind::Playlists, 0)]);
    if let Some(side) = layout.inspector.side() {
        let tabs = vec![Tab::new(Kind::Track, 0), Tab::new(Kind::Queue, 0)];
        let [_, inspector] = match side {
            Side::Left => tree.split_left(center, 0.22, tabs),
            Side::Right => tree.split_right(center, 0.78, tabs),
        };
        tree.split_below(inspector, 0.55, vec![Tab::new(Kind::Lyrics, 0)]);
    }
    state
}

/// An id for a new panel of `kind` that no open panel of it uses.
pub fn next_id(state: &DockState<Tab>, kind: Kind) -> u32 {
    state
        .iter_all_tabs()
        .filter(|(_, tab)| tab.kind == kind)
        .map(|(_, tab)| tab.id + 1)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
pub fn contains(state: &DockState<Tab>, kind: Kind) -> bool {
    state.iter_all_tabs().any(|(_, tab)| tab.kind == kind)
}

/// Brings the first panel of `kind` to the front of its stack.
pub fn focus(state: &mut DockState<Tab>, kind: Kind) -> bool {
    match state.find_tab_from(|tab| tab.kind == kind) {
        Some(found) => {
            if state.set_active_tab(found).is_err() {
                return false;
            }
            state.set_focused_node_and_surface(egui_dock::NodePath {
                surface: found.surface,
                node: found.node,
            });
            true
        }
        None => false,
    }
}

/// Saving in the library. egui_dock keeps the last drawn rectangles in the
/// layout, NaN until drawn, and JSON writes those as `null`, which it then
/// cannot read back. They are recomputed every frame, so they are stored as
/// zero. A layout that cannot be read falls back to the fixed layout rather
/// than failing the whole library.
pub mod saved {
    use super::Tab;
    use egui_dock::DockState;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;

    pub fn serialize<S: Serializer>(
        state: &Option<DockState<Tab>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        state.as_ref().map(to_value).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<DockState<Tab>>, D::Error> {
        let value = Option::<Value>::deserialize(deserializer)?;
        Ok(value.and_then(|mut value| {
            zero_rects(&mut value, false);
            serde_json::from_value(value).ok()
        }))
    }

    pub fn to_value(state: &DockState<Tab>) -> Value {
        let mut value = serde_json::to_value(state).unwrap_or(Value::Null);
        zero_rects(&mut value, false);
        value
    }

    /// The arrangement without the drawn rectangles, to tell whether the
    /// user changed something worth saving.
    pub fn arrangement(state: &DockState<Tab>) -> String {
        let mut value = serde_json::to_value(state).unwrap_or(Value::Null);
        strip_rects(&mut value);
        value.to_string()
    }

    fn is_rect(key: &str) -> bool {
        matches!(key, "rect" | "viewport")
    }

    fn zero_rects(value: &mut Value, in_rect: bool) {
        match value {
            Value::Null if in_rect => *value = Value::from(0.0),
            Value::Array(items) => items.iter_mut().for_each(|item| zero_rects(item, in_rect)),
            Value::Object(map) => {
                for (key, item) in map.iter_mut() {
                    zero_rects(item, in_rect || is_rect(key));
                }
            }
            _ => {}
        }
    }

    fn strip_rects(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(strip_rects),
            Value::Object(map) => {
                map.retain(|key, _| !is_rect(key) && key != "scroll");
                map.values_mut().for_each(strip_rects);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::PRESETS;

    fn kinds(state: &DockState<Tab>) -> Vec<Kind> {
        let mut kinds: Vec<Kind> = state.iter_all_tabs().map(|(_, tab)| tab.kind).collect();
        kinds.sort_by_key(|kind| Kind::ALL.iter().position(|k| k == kind));
        kinds
    }

    #[test]
    fn every_preset_becomes_a_free_layout_with_its_panels() {
        let classic = from_layout(&PRESETS[0].1);
        assert_eq!(
            kinds(&classic),
            [
                Kind::Library,
                Kind::Playlists,
                Kind::Playlist,
                Kind::AlbumList,
                Kind::Queue,
                Kind::Track,
                Kind::Lyrics
            ]
        );
        let focus = from_layout(&PRESETS[2].1);
        assert!(!contains(&focus, Kind::Queue));
        assert!(contains(&focus, Kind::Playlists));
        let mirrored = from_layout(&PRESETS[1].1);
        assert_eq!(kinds(&mirrored), kinds(&classic));
        // The playlist area gets most of the width in either direction.
        let fractions = |state: &DockState<Tab>| -> Vec<f32> {
            state
                .main_surface()
                .iter()
                .filter_map(|node| match node {
                    egui_dock::Node::Horizontal(split) => Some(split.fraction),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(fractions(&classic), [0.15, 0.78]);
        assert_eq!(fractions(&mirrored), [0.85, 0.22]);
    }

    #[test]
    fn the_layout_survives_saving_and_new_ids_do_not_collide() {
        let mut state = from_layout(&Layout::default());
        let id = next_id(&state, Kind::AlbumList);
        assert_eq!(id, 1);
        state.push_to_first_leaf(Tab {
            kind: Kind::AlbumList,
            id,
            format: Some("%genre%|%album%".into()),
            script: None,
        });
        // Saved inside the library, before it was ever drawn.
        #[derive(Serialize, Deserialize)]
        struct Holder {
            #[serde(with = "saved", default)]
            dock: Option<DockState<Tab>>,
        }
        let json = serde_json::to_string(&Holder { dock: Some(state) }).unwrap();
        let back = serde_json::from_str::<Holder>(&json).unwrap().dock.unwrap();
        assert_eq!(
            serde_json::to_string(&Holder {
                dock: Some(back.clone())
            })
            .unwrap(),
            json
        );
        // Unreadable layouts and old libraries keep the fixed layout.
        let broken: Holder = serde_json::from_str(r#"{"dock":{"surfaces":7}}"#).unwrap();
        assert!(broken.dock.is_none());
        let old: Holder = serde_json::from_str("{}").unwrap();
        assert!(old.dock.is_none());
        assert_eq!(next_id(&back, Kind::AlbumList), 2);
        assert_eq!(next_id(&back, Kind::Cover), 0);
        let mut back = back;
        assert!(focus(&mut back, Kind::AlbumList));
        assert!(!focus(&mut back, Kind::Cover));
    }
}
