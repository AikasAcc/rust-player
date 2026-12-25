//! Where the main areas of the window sit: the library sidebar, the queue and
//! track panel, and the playback controls. Presets cover the common choices;
//! every area can also be placed on its own in Settings → Appearance.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    #[default]
    Left,
    Right,
}

impl Side {
    pub fn panel(self, id: &'static str) -> eframe::egui::Panel {
        match self {
            Self::Left => eframe::egui::Panel::left(id),
            Self::Right => eframe::egui::Panel::right(id),
        }
    }
}

/// The queue and track panel can also be hidden for a wider playlist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Panel {
    Left,
    #[default]
    Right,
    Hidden,
}

impl Panel {
    pub fn side(self) -> Option<Side> {
        match self {
            Self::Left => Some(Side::Left),
            Self::Right => Some(Side::Right),
            Self::Hidden => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Top,
    #[default]
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub sidebar: Side,
    pub inspector: Panel,
    pub controls: Edge,
}

pub const PRESETS: [(&str, Layout); 3] = [
    (
        "Classic",
        Layout {
            sidebar: Side::Left,
            inspector: Panel::Right,
            controls: Edge::Bottom,
        },
    ),
    (
        "Mirrored",
        Layout {
            sidebar: Side::Right,
            inspector: Panel::Left,
            controls: Edge::Bottom,
        },
    ),
    (
        "Focus",
        Layout {
            sidebar: Side::Left,
            inspector: Panel::Hidden,
            controls: Edge::Top,
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_classic_layout_and_old_settings_keep_it() {
        assert_eq!(Layout::default(), PRESETS[0].1);
        let old: Layout = serde_json::from_str("{}").unwrap();
        assert_eq!(old, Layout::default());
        let partial: Layout = serde_json::from_str(r#"{"inspector":"Hidden"}"#).unwrap();
        assert_eq!(partial.inspector.side(), None);
        assert_eq!(partial.sidebar, Side::Left);
    }
}
