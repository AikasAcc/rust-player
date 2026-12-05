//! Script panels: panels of the free layout whose content a Rhai script
//! draws, similar to JScript Panel in foobar2000. Scripts run under the same
//! time and memory limits as plugins and cannot read files, reach the
//! network or start programs.
//!
//! - `fn on_paint(width, height, now)` returns an array of shapes made with
//!   `text`, `rect`, `outline`, `line` and `cover`. Coordinates are pixels
//!   from the panel's top left corner.
//! - `fn on_click(x, y, now)`, optional, may return an action: `"play_pause"`,
//!   `"next"`, `"previous"`, `"stop"`, `"mute"`, `"favorite"`, `"shuffle"` or
//!   `seek(seconds)`.
//! - `now` is `#{ state, position, length, track }`; `track` is the map
//!   plugins get, or `()` when nothing plays.
//! - `this` is a map the script keeps between calls, for its own state.

use crate::plugins::{self, Track};
use eframe::egui::{Color32, Visuals};
use rhai::{AST, Array, CallFnOptions, Dynamic, Engine, INT, ImmutableString, Map, Scope};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

/// Shapes one paint may return; the rest are left out.
pub const MAX_SHAPES: usize = 2_000;
const MAX_TEXT_CHARS: usize = 512;

/// A color by value or by its role in the theme, so a theme change needs no
/// new paint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Rgba(Color32),
    Text,
    Weak,
    Strong,
    Accent,
    Background,
}

impl Paint {
    pub fn color(self, visuals: &Visuals) -> Color32 {
        match self {
            Self::Rgba(color) => color,
            Self::Text => visuals.text_color(),
            Self::Weak => visuals.weak_text_color(),
            Self::Strong => visuals.strong_text_color(),
            Self::Accent => visuals.selection.bg_fill,
            Self::Background => visuals.panel_fill,
        }
    }

    fn read(value: Option<&Dynamic>, default: Self) -> Self {
        let Some(value) = value else { return default };
        if let Some(parts) = value.clone().try_cast::<Array>() {
            let part = |index: usize, default: INT| {
                parts
                    .get(index)
                    .and_then(|part| part.as_int().ok())
                    .unwrap_or(default)
                    .clamp(0, 255) as u8
            };
            return Self::Rgba(Color32::from_rgba_unmultiplied(
                part(0, 0),
                part(1, 0),
                part(2, 0),
                part(3, 255),
            ));
        }
        let Ok(text) = value.clone().into_string() else {
            return default;
        };
        match text.trim().to_lowercase().as_str() {
            "text" => Self::Text,
            "weak" => Self::Weak,
            "strong" => Self::Strong,
            "accent" => Self::Accent,
            "background" => Self::Background,
            hex => hex_color(hex).map_or(default, Self::Rgba),
        }
    }
}

fn hex_color(text: &str) -> Option<Color32> {
    let hex = text.strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    let byte = |index: usize| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
    match hex.len() {
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(
            byte(0)?,
            byte(2)?,
            byte(4)?,
            byte(6)?,
        )),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        color: Paint,
        align: Align,
    },
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: Paint,
        radius: f32,
        filled: bool,
    },
    Line {
        from: (f32, f32),
        to: (f32, f32),
        color: Paint,
    },
    /// The playing track's cover, fitted into the box.
    Cover {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

/// What a click asked the player to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PlayPause,
    Next,
    Previous,
    Stop,
    Mute,
    Favorite,
    Shuffle,
    Seek(Duration),
}

/// What the panel shows about playback.
#[derive(Clone, Default)]
pub struct Now {
    /// `"playing"`, `"paused"` or `"stopped"`.
    pub state: &'static str,
    pub position: Duration,
    pub length: Option<Duration>,
    pub track: Option<Track>,
    /// Title, artist and album as just read for playback.
    pub media: [String; 3],
}

impl Now {
    fn to_map(&self) -> Map {
        let mut map = Map::new();
        map.insert(
            "state".into(),
            Dynamic::from(ImmutableString::from(self.state)),
        );
        map.insert(
            "position".into(),
            Dynamic::from_int(self.position.as_secs() as INT),
        );
        map.insert(
            "length".into(),
            self.length.map_or(Dynamic::UNIT, |length| {
                Dynamic::from_int(length.as_secs() as INT)
            }),
        );
        let track = self.track.as_ref().map_or(Dynamic::UNIT, |track| {
            let mut track = track.to_map();
            for (key, value) in ["title", "artist", "album"].into_iter().zip(&self.media) {
                if !value.is_empty() {
                    track.insert(
                        key.into(),
                        Dynamic::from(ImmutableString::from(value.as_str())),
                    );
                }
            }
            Dynamic::from_map(track)
        });
        map.insert("track".into(), track);
        map
    }

    /// Paints are kept until something they could show changes.
    fn key(&self, size: (i64, i64)) -> Key {
        Key {
            size,
            state: self.state,
            position: self.position.as_secs(),
            length: self.length.map(|length| length.as_secs()),
            path: self.track.as_ref().map(|track| track.path.clone()),
            media: self.media.clone(),
        }
    }
}

#[derive(Clone, PartialEq)]
struct Key {
    size: (i64, i64),
    state: &'static str,
    position: u64,
    length: Option<u64>,
    path: Option<PathBuf>,
    media: [String; 3],
}

struct Panel {
    path: PathBuf,
    loading: Option<mpsc::Receiver<Result<String, String>>>,
    script: Option<AST>,
    error: Option<String>,
    state: Dynamic,
    shapes: Vec<Shape>,
    painted: Option<Key>,
}

/// The script panels of the free layout, by panel id.
pub struct Panels {
    engine: Engine,
    panels: HashMap<u32, Panel>,
}

impl Default for Panels {
    fn default() -> Self {
        Self::new()
    }
}

fn shape(kind: &str, fields: Vec<(&str, Dynamic)>) -> Map {
    let mut map = Map::new();
    map.insert("shape".into(), Dynamic::from(ImmutableString::from(kind)));
    for (key, value) in fields {
        map.insert(key.into(), value);
    }
    map
}

fn engine() -> Engine {
    let mut engine = plugins::limited_engine();
    let int = Dynamic::from_int;
    // Helpers only build values; drawing happens in the player.
    engine.register_fn("text", move |x: INT, y: INT, text: ImmutableString| {
        shape(
            "text",
            vec![("x", int(x)), ("y", int(y)), ("text", text.into())],
        )
    });
    engine.register_fn(
        "text",
        move |x: INT, y: INT, text: ImmutableString, options: Map| {
            let mut map = options;
            map.extend(shape(
                "text",
                vec![("x", int(x)), ("y", int(y)), ("text", text.into())],
            ));
            map
        },
    );
    engine.register_fn(
        "rect",
        move |x: INT, y: INT, w: INT, h: INT, color: Dynamic| {
            shape(
                "rect",
                vec![
                    ("x", int(x)),
                    ("y", int(y)),
                    ("w", int(w)),
                    ("h", int(h)),
                    ("color", color),
                ],
            )
        },
    );
    engine.register_fn(
        "rect",
        move |x: INT, y: INT, w: INT, h: INT, color: Dynamic, radius: INT| {
            shape(
                "rect",
                vec![
                    ("x", int(x)),
                    ("y", int(y)),
                    ("w", int(w)),
                    ("h", int(h)),
                    ("color", color),
                    ("radius", int(radius)),
                ],
            )
        },
    );
    engine.register_fn(
        "outline",
        move |x: INT, y: INT, w: INT, h: INT, color: Dynamic| {
            shape(
                "outline",
                vec![
                    ("x", int(x)),
                    ("y", int(y)),
                    ("w", int(w)),
                    ("h", int(h)),
                    ("color", color),
                ],
            )
        },
    );
    engine.register_fn(
        "line",
        move |x1: INT, y1: INT, x2: INT, y2: INT, color: Dynamic| {
            shape(
                "line",
                vec![
                    ("x", int(x1)),
                    ("y", int(y1)),
                    ("x2", int(x2)),
                    ("y2", int(y2)),
                    ("color", color),
                ],
            )
        },
    );
    engine.register_fn("cover", move |x: INT, y: INT, w: INT, h: INT| {
        shape(
            "cover",
            vec![("x", int(x)), ("y", int(y)), ("w", int(w)), ("h", int(h))],
        )
    });
    engine.register_fn("seek", move |seconds: INT| {
        shape("seek", vec![("to", int(seconds))])
    });
    engine
}

/// Reads one shape the script returned.
fn read_shape(value: Dynamic) -> Option<Shape> {
    let map = value.try_cast::<Map>()?;
    let number = |key: &str| -> f32 {
        map.get(key)
            .and_then(|value| value.as_int().ok())
            .unwrap_or(0)
            .clamp(-100_000, 100_000) as f32
    };
    let kind = map.get("shape")?.clone().into_string().ok()?;
    let color = |default| Paint::read(map.get("color"), default);
    Some(match kind.as_str() {
        "text" => Shape::Text {
            x: number("x"),
            y: number("y"),
            text: map
                .get("text")?
                .clone()
                .into_string()
                .ok()?
                .chars()
                .take(MAX_TEXT_CHARS)
                .collect(),
            size: map
                .get("size")
                .and_then(|size| size.as_int().ok())
                .map_or(14.0, |size| size.clamp(6, 96) as f32),
            color: color(Paint::Text),
            align: match map
                .get("align")
                .and_then(|align| align.clone().into_string().ok())
                .as_deref()
            {
                Some("center") => Align::Center,
                Some("right") => Align::Right,
                _ => Align::Left,
            },
        },
        "rect" | "outline" => Shape::Rect {
            x: number("x"),
            y: number("y"),
            width: number("w").max(0.0),
            height: number("h").max(0.0),
            color: color(Paint::Accent),
            radius: number("radius").clamp(0.0, 1_000.0),
            filled: kind == "rect",
        },
        "line" => Shape::Line {
            from: (number("x"), number("y")),
            to: (number("x2"), number("y2")),
            color: color(Paint::Weak),
        },
        "cover" => Shape::Cover {
            x: number("x"),
            y: number("y"),
            width: number("w").max(0.0),
            height: number("h").max(0.0),
        },
        _ => return None,
    })
}

fn read_action(value: Dynamic) -> Option<Action> {
    if let Some(map) = value.clone().try_cast::<Map>() {
        let seconds = map.get("to")?.as_int().ok()?.max(0);
        return Some(Action::Seek(Duration::from_secs(seconds as u64)));
    }
    Some(match value.into_string().ok()?.as_str() {
        "play_pause" => Action::PlayPause,
        "next" => Action::Next,
        "previous" => Action::Previous,
        "stop" => Action::Stop,
        "mute" => Action::Mute,
        "favorite" => Action::Favorite,
        "shuffle" => Action::Shuffle,
        _ => return None,
    })
}

fn has(ast: &AST, name: &str, params: usize) -> bool {
    ast.iter_functions()
        .any(|function| function.name == name && function.params.len() == params)
}

impl Panels {
    pub fn new() -> Self {
        Self {
            engine: engine(),
            panels: HashMap::new(),
        }
    }

    /// Makes sure panel `id` runs the script at `path`, reading it on a
    /// worker thread when it is new. `wake` is called once it was read.
    pub fn open(&mut self, id: u32, path: &Path, wake: impl FnOnce() + Send + 'static) {
        if self.panels.get(&id).is_some_and(|panel| panel.path == path) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let file = path.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(plugins::read_source(&file));
            wake();
        });
        self.panels.insert(
            id,
            Panel {
                path: path.to_path_buf(),
                loading: Some(rx),
                script: None,
                error: None,
                state: Dynamic::from_map(Map::new()),
                shapes: Vec::new(),
                painted: None,
            },
        );
    }

    /// Reads the script again, with fresh state.
    pub fn reload(&mut self, id: u32) {
        self.panels.remove(&id);
    }

    /// Keeps only the panels whose ids `keep` accepts.
    pub fn retain(&mut self, mut keep: impl FnMut(u32) -> bool) {
        self.panels.retain(|id, _| keep(*id));
    }

    /// Compiles a script that has been read. True while it is still read.
    pub fn loading(&mut self, id: u32) -> bool {
        let Some(panel) = self.panels.get_mut(&id) else {
            return false;
        };
        let Some(rx) = &panel.loading else {
            return false;
        };
        let source = match rx.try_recv() {
            Ok(source) => source,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => Err("The script could not be read".into()),
        };
        panel.loading = None;
        match source.and_then(|source| self.engine.compile(&source).map_err(|e| e.to_string())) {
            Ok(ast) if has(&ast, "on_paint", 3) => panel.script = Some(ast),
            Ok(_) => panel.error = Some("Expected fn on_paint(width, height, now)".into()),
            Err(error) => panel.error = Some(error),
        }
        false
    }

    /// Why the panel shows nothing, if it failed.
    pub fn error(&self, id: u32) -> Option<&str> {
        self.panels.get(&id)?.error.as_deref()
    }

    fn call(&mut self, id: u32, hook: &str, args: (INT, INT, Map)) -> Option<Dynamic> {
        let panel = self.panels.get_mut(&id)?;
        let ast = panel.script.as_ref()?;
        if !has(ast, hook, 3) {
            return None;
        }
        let result = self.engine.call_fn_with_options::<Dynamic>(
            CallFnOptions::new()
                .eval_ast(false)
                .bind_this_ptr(&mut panel.state),
            &mut Scope::new(),
            ast,
            hook,
            args,
        );
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                panel.error = Some(format!("Script error: {error}"));
                panel.shapes.clear();
                None
            }
        }
    }

    /// The shapes for a panel of `width` × `height`, painting again only
    /// when something they could show has changed.
    pub fn paint(&mut self, id: u32, width: f32, height: f32, now: &Now) -> &[Shape] {
        let size = (width.round() as i64, height.round() as i64);
        let key = now.key(size);
        let fresh = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.script.is_some() && panel.painted.as_ref() != Some(&key));
        if fresh {
            let value = self.call(id, "on_paint", (size.0 as INT, size.1 as INT, now.to_map()));
            if let Some(panel) = self.panels.get_mut(&id) {
                panel.painted = Some(key);
                if let Some(value) = value {
                    panel.error = None;
                    panel.shapes = value
                        .try_cast::<Array>()
                        .unwrap_or_default()
                        .into_iter()
                        .take(MAX_SHAPES)
                        .filter_map(read_shape)
                        .collect();
                }
            }
        }
        self.panels
            .get(&id)
            .map_or(&[], |panel| panel.shapes.as_slice())
    }

    /// A click at `x`, `y` inside the panel. The panel paints again after.
    pub fn click(&mut self, id: u32, x: f32, y: f32, now: &Now) -> Option<Action> {
        let value = self.call(id, "on_click", (x as INT, y as INT, now.to_map()));
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.painted = None;
        }
        read_action(value?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::TrackInfo;

    fn panels(source: &str) -> (tempfile::TempDir, Panels) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("panel.rhai");
        std::fs::write(&path, source).unwrap();
        let mut panels = Panels::new();
        panels.open(0, &path, || {});
        let started = std::time::Instant::now();
        while panels.loading(0) {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        (folder, panels)
    }

    fn playing() -> Now {
        Now {
            state: "playing",
            position: Duration::from_secs(30),
            length: Some(Duration::from_secs(120)),
            track: Some(Track {
                path: PathBuf::from("Music/a.flac"),
                info: Some(TrackInfo {
                    title: "Old".into(),
                    ..TrackInfo::default()
                }),
                stats: crate::search::Stats::default(),
            }),
            media: ["Moon".into(), "Air".into(), String::new()],
        }
    }

    const PANEL: &str = r##"
        fn on_paint(width, height, now) {
            let shapes = [rect(0, 0, width, height, "background")];
            if now.track == () {
                shapes.push(text(width / 2, 10, "Nothing playing", #{ align: "center", color: "weak" }));
                return shapes;
            }
            shapes.push(cover(0, 0, 40, 40));
            shapes.push(text(48, 4, now.track.artist + " - " + now.track.title, #{ size: 18 }));
            let done = width * now.position / now.length;
            shapes.push(rect(0, height - 4, done, 4, "#ff8000", 2));
            shapes.push(outline(0, height - 4, width, 4, [255, 128, 0, 100]));
            shapes.push(line(0, 44, width, 44, "accent"));
            shapes.push(text(0, 60, "clicks: " + if this.clicks == () { 0 } else { this.clicks }));
            shapes
        }
        fn on_click(x, y, now) {
            this.clicks = if this.clicks == () { 1 } else { this.clicks + 1 };
            if y > 90 { seek(now.length * x / 200) } else { "play_pause" }
        }
    "##;

    #[test]
    fn a_panel_draws_shapes_and_remembers_its_state_between_clicks() {
        let (_folder, mut panels) = panels(PANEL);
        assert_eq!(panels.error(0), None);
        let now = playing();
        let shapes = panels.paint(0, 200.0, 100.0, &now).to_vec();
        assert_eq!(shapes.len(), 7);
        assert_eq!(
            shapes[2],
            Shape::Text {
                x: 48.0,
                y: 4.0,
                text: "Air - Moon".into(),
                size: 18.0,
                color: Paint::Text,
                align: Align::Left,
            }
        );
        assert!(
            matches!(shapes[3], Shape::Rect { width, filled: true, color: Paint::Rgba(color), .. }
            if width == 50.0 && color == Color32::from_rgb(255, 128, 0))
        );
        assert!(matches!(shapes[4], Shape::Rect { filled: false, .. }));
        assert!(matches!(
            shapes[5],
            Shape::Line {
                color: Paint::Accent,
                ..
            }
        ));

        assert_eq!(panels.click(0, 10.0, 10.0, &now), Some(Action::PlayPause));
        assert_eq!(
            panels.click(0, 100.0, 95.0, &now),
            Some(Action::Seek(Duration::from_secs(60)))
        );
        let shapes = panels.paint(0, 200.0, 100.0, &now);
        assert!(
            shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Text { text, .. } if text == "clicks: 2"))
        );

        let stopped = Now {
            state: "stopped",
            ..Now::default()
        };
        let shapes = panels.paint(0, 200.0, 100.0, &stopped);
        assert!(matches!(
            &shapes[1],
            Shape::Text {
                align: Align::Center,
                color: Paint::Weak,
                ..
            }
        ));
    }

    #[test]
    fn broken_or_endless_scripts_show_why_instead_of_hanging() {
        let (_folder, panels_a) = panels("fn other() {}");
        assert!(panels_a.error(0).unwrap().contains("on_paint"));
        let (_folder, panels_b) = panels("fn on_paint(w, h, now) {");
        assert!(panels_b.error(0).is_some());
        let (_folder, mut endless) = panels("fn on_paint(w, h, now) { loop {} }");
        assert!(endless.paint(0, 10.0, 10.0, &Now::default()).is_empty());
        assert!(endless.error(0).unwrap().starts_with("Script error"));
        // Too many shapes are cut, unknown values are skipped.
        let (_folder, mut many) = panels(
            "fn on_paint(w, h, now) { let s = [1, \"x\"]; for i in 0..3000 { s.push(rect(i, 0, 1, 1, \"#zz\")); } s }",
        );
        let shapes = many.paint(0, 10.0, 10.0, &Now::default()).to_vec();
        assert_eq!(shapes.len(), MAX_SHAPES - 2);
        assert!(matches!(
            shapes[0],
            Shape::Rect {
                color: Paint::Accent,
                ..
            }
        ));
        let (_folder, mut quiet) = panels("fn on_paint(w, h, now) { [] }");
        assert_eq!(quiet.click(0, 1.0, 1.0, &Now::default()), None);
        assert_eq!(
            hex_color("#11223344"),
            Some(Color32::from_rgba_unmultiplied(0x11, 0x22, 0x33, 0x44))
        );
        assert_eq!(hex_color("#1234"), None);
    }

    #[test]
    fn the_example_panel_draws_and_seeks() {
        let (_folder, mut panels) = panels(include_str!("../examples/now-playing-panel.rhai"));
        assert_eq!(panels.error(0), None);
        let empty = panels.paint(0, 400.0, 140.0, &Now::default()).to_vec();
        assert!(matches!(&empty[1], Shape::Text { text, .. } if text == "Nothing playing"));
        let now = playing();
        let shapes = panels.paint(0, 400.0, 140.0, &now).to_vec();
        assert_eq!(panels.error(0), None);
        assert!(
            shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Text { text, .. } if text == "0:30 / 2:00"))
        );
        assert!(
            shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Cover { .. }))
        );
        assert_eq!(
            panels.click(0, 200.0, 135.0, &now),
            Some(Action::Seek(Duration::from_secs(60)))
        );
        assert_eq!(panels.click(0, 200.0, 50.0, &now), Some(Action::PlayPause));
    }

    #[test]
    fn panels_paint_again_only_when_something_shown_changed() {
        let (_folder, mut panels) = panels(
            "fn on_paint(w, h, now) { this.n = if this.n == () { 1 } else { this.n + 1 }; [text(0, 0, \"\" + this.n)] }",
        );
        let now = playing();
        let count = |panels: &mut Panels, now: &Now, width: f32| match &panels
            .paint(0, width, 50.0, now)[0]
        {
            Shape::Text { text, .. } => text.clone(),
            _ => unreachable!(),
        };
        assert_eq!(count(&mut panels, &now, 100.0), "1");
        assert_eq!(count(&mut panels, &now, 100.2), "1");
        assert_eq!(count(&mut panels, &now, 120.0), "2");
        let later = Now {
            position: Duration::from_secs(31),
            ..playing()
        };
        assert_eq!(count(&mut panels, &later, 120.0), "3");
        panels.reload(0);
        assert!(panels.paint(0, 120.0, 50.0, &later).is_empty());
    }
}
