//! Rhai plugins. Scripts run inside the player with time and memory limits
//! and without access to files, the network or other programs.
//!
//! API v1: `fn on_track(title, artist, album)` returns a line of text.
//! API v2 adds, all optional:
//! - `fn plugin_info()` returns `#{ api: 2, menu: [...], commands: [...],
//!   permissions: ["changes"] }`.
//! - `fn on_track_change(track)` and `fn on_playback(state)` return a line
//!   of text or nothing.
//! - `fn on_menu(item, tracks, playlist)` and `fn on_command(name, tracks,
//!   playlist)` return nothing, a status line, or `#{ status, changes }`.
//!   Changes (`set_tag`, `add_to_playlist`, `remove_from_playlist`) are
//!   applied only when the user allowed the plugin to make them.

use crate::hotkeys::Hotkey;
use crate::library::{Media, TrackInfo};
use rhai::{
    AST, Array, CallFnOptions, Dynamic, Engine, FuncArgs, INT, ImmutableString, Map,
    OptimizationLevel, Scope,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

/// The newest plugin API; scripts can read it with `api_version()`.
pub const API_VERSION: INT = 2;
const ENTRY_POINT: &str = "on_track";
const MAX_SCRIPT_BYTES: u64 = 64 * 1024;
/// Tracks handed to a script at once; a larger playlist is cut here.
pub const MAX_TRACKS: usize = 5_000;
const MAX_OUTPUT_CHARS: usize = 512;
const MAX_ITEMS: usize = 16;

pub fn create_folder(library_path: &Path) -> io::Result<PathBuf> {
    let folder = library_path.with_file_name("Plugins");
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

#[derive(Serialize, Deserialize)]
pub struct PluginConfig {
    pub path: PathBuf,
    pub enabled: bool,
    /// The user let this plugin change tags and playlists. Off by default.
    #[serde(default)]
    pub allow_changes: bool,
}

impl PluginConfig {
    pub fn name(&self) -> String {
        self.path
            .file_stem()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

/// A command a plugin offers, with an optional key inside the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub key: Option<Hotkey>,
}

/// One track as plugins see it.
#[derive(Clone, Default)]
pub struct Track {
    pub path: PathBuf,
    pub info: Option<TrackInfo>,
    pub stats: crate::search::Stats,
}

impl Track {
    pub(crate) fn to_map(&self) -> Map {
        let info = self.info.clone().unwrap_or_default();
        let mut map = Map::new();
        let mut text = |key: &str, value: String| {
            map.insert(key.into(), Dynamic::from(ImmutableString::from(value)));
        };
        text("path", self.path.to_string_lossy().into_owned());
        text(
            "title",
            if info.title.is_empty() {
                crate::library::file_title(&self.path)
            } else {
                info.title.clone()
            },
        );
        text("artist", info.artist);
        text("album", info.album);
        text("album_artist", info.album_artist);
        text("genre", info.genre);
        let mut number = |key: &str, value: Option<INT>| {
            map.insert(key.into(), value.map_or(Dynamic::UNIT, Dynamic::from_int));
        };
        number("date", info.year.map(INT::from));
        number("tracknumber", info.number.map(INT::from));
        number("discnumber", info.disc.map(INT::from));
        number(
            "length",
            info.duration.map(|duration| duration.as_secs() as INT),
        );
        number(
            "rating",
            crate::listening::effective_rating(self.stats.rating, info.rating).map(INT::from),
        );
        number("play_count", Some(self.stats.plays as INT));
        map
    }
}

/// The playlist a menu entry or command was used in.
pub struct Playlist<'a> {
    pub name: &'a str,
    pub tracks: &'a [Track],
}

/// A change a plugin asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    SetTag {
        path: PathBuf,
        field: String,
        value: String,
    },
    AddToPlaylist {
        playlist: String,
        path: PathBuf,
    },
    RemoveFromPlaylist {
        playlist: String,
        path: PathBuf,
    },
}

/// What a menu entry or command answered.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: Option<String>,
    /// Changes the plugin may make.
    pub changes: Vec<Change>,
}

/// Tag fields plugins may write, by the names they use.
pub fn tag_key(field: &str) -> Option<lofty::tag::ItemKey> {
    use lofty::tag::ItemKey;
    Some(
        match field.trim().to_lowercase().replace(['_', ' '], "").as_str() {
            "title" => ItemKey::TrackTitle,
            "artist" => ItemKey::TrackArtist,
            "album" => ItemKey::AlbumTitle,
            "albumartist" => ItemKey::AlbumArtist,
            "genre" => ItemKey::Genre,
            "date" | "year" => ItemKey::RecordingDate,
            "tracknumber" => ItemKey::TrackNumber,
            "discnumber" => ItemKey::DiscNumber,
            "comment" => ItemKey::Comment,
            "composer" => ItemKey::Composer,
            _ => return None,
        },
    )
}

/// Reads keys such as `Ctrl+Alt+5` or `F7`.
pub fn parse_key(text: &str) -> Option<Hotkey> {
    let mut key = Hotkey::default();
    for part in text.split('+').map(str::trim) {
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => key.ctrl = true,
            "alt" => key.alt = true,
            "shift" => key.shift = true,
            _ if key.key.is_empty() => {
                key.key = eframe::egui::Key::from_name(part)
                    .or_else(|| eframe::egui::Key::from_name(&part.to_uppercase()))?
                    .name()
                    .to_owned();
            }
            _ => return None,
        }
    }
    (!key.key.is_empty()).then_some(key)
}

pub struct Host {
    engine: Engine,
    entries: Vec<Entry>,
}

#[derive(Default)]
struct Entry {
    script: Option<AST>,
    status: String,
    output: String,
    api: INT,
    menu: Vec<String>,
    commands: Vec<Command>,
    wants_changes: bool,
    allow_changes: bool,
}

impl Entry {
    fn has(&self, name: &str, params: usize) -> bool {
        self.script.as_ref().is_some_and(|ast| {
            ast.iter_functions()
                .any(|function| function.name == name && function.params.len() == params)
        })
    }
}

fn change(action: &str, fields: [(&str, ImmutableString); 3]) -> Map {
    let mut map = Map::new();
    map.insert(
        "action".into(),
        Dynamic::from(ImmutableString::from(action)),
    );
    for (key, value) in fields {
        if !key.is_empty() {
            map.insert(key.into(), Dynamic::from(value));
        }
    }
    map
}

/// An engine with the time and memory limits every script runs under, and
/// no way to print, read files or reach the network.
pub(crate) fn limited_engine() -> Engine {
    let mut engine = Engine::new();
    engine
        .set_max_operations(200_000)
        .set_max_call_levels(12)
        .set_max_expr_depths(32, 32)
        .set_max_string_size(2 * 1024 * 1024)
        .set_max_array_size(MAX_TRACKS + 16)
        // Rhai adds up the strings and map entries inside an array, so
        // a list of changes or shapes needs room for many small maps.
        .set_max_map_size(16 * (MAX_TRACKS + 16))
        .set_optimization_level(OptimizationLevel::None)
        .on_print(|_| {})
        .on_debug(|_, _, _| {});
    engine.register_fn("api_version", || API_VERSION);
    engine
}

fn engine() -> Engine {
    let mut engine = limited_engine();
    // Helpers only build values; nothing here reaches outside the script.
    engine.register_fn(
        "set_tag",
        |path: ImmutableString, field: ImmutableString, value: ImmutableString| {
            change(
                "set_tag",
                [("path", path), ("field", field), ("value", value)],
            )
        },
    );
    engine.register_fn(
        "add_to_playlist",
        |playlist: ImmutableString, path: ImmutableString| {
            change(
                "add_to_playlist",
                [("playlist", playlist), ("path", path), ("", "".into())],
            )
        },
    );
    engine.register_fn(
        "remove_from_playlist",
        |playlist: ImmutableString, path: ImmutableString| {
            change(
                "remove_from_playlist",
                [("playlist", playlist), ("path", path), ("", "".into())],
            )
        },
    );
    engine
}

fn short(text: &str) -> String {
    text.chars()
        .take(MAX_OUTPUT_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn strings(value: Option<&Dynamic>) -> Vec<String> {
    value
        .and_then(|value| value.clone().try_cast::<Array>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| item.into_string().ok())
        .map(|item| short(&item))
        .filter(|item| !item.is_empty())
        .take(MAX_ITEMS)
        .collect()
}

impl Host {
    pub fn load(configs: &[PluginConfig]) -> Self {
        let engine = engine();
        let entries = configs
            .iter()
            .map(|config| {
                if !config.enabled {
                    return Entry {
                        status: "Disabled".into(),
                        ..Entry::default()
                    };
                }
                match compile(&engine, config) {
                    Ok(ast) => {
                        let mut entry = Entry {
                            script: Some(ast),
                            status: "Ready".into(),
                            api: 1,
                            allow_changes: config.allow_changes,
                            ..Entry::default()
                        };
                        read_info(&engine, &mut entry);
                        entry
                    }
                    Err(error) => Entry {
                        status: error,
                        ..Entry::default()
                    },
                }
            })
            .collect();
        Self { engine, entries }
    }

    fn call(&self, index: usize, name: &str, args: impl FuncArgs) -> Result<Dynamic, String> {
        let ast = self.entries[index]
            .script
            .as_ref()
            .ok_or_else(|| "Plugin is not loaded".to_owned())?;
        self.engine
            .call_fn_with_options::<Dynamic>(
                CallFnOptions::new().eval_ast(false),
                &mut Scope::new(),
                ast,
                name,
                args,
            )
            .map_err(|error| format!("Plugin error: {error}"))
    }

    /// Keeps a hook's line of text, or its error, as the plugin's output.
    fn show(&mut self, index: usize, result: Result<Dynamic, String>) {
        let entry = &mut self.entries[index];
        match result {
            Ok(value) => {
                if let Ok(text) = value.into_string() {
                    entry.output = short(&text);
                }
                entry.status = "Ready".into();
            }
            Err(error) => {
                entry.status = error;
                entry.output.clear();
            }
        }
    }

    /// A new track started (or a stream sent a new title).
    pub fn track_changed(&mut self, media: &Media, track: Option<&Track>) {
        for index in 0..self.entries.len() {
            let entry = &self.entries[index];
            if entry.script.is_none() {
                continue;
            }
            if entry.has("on_track_change", 1) {
                let mut map = track.cloned().unwrap_or_default().to_map();
                // The tags just read for playback are the freshest.
                for (key, value) in [
                    ("title", &media.title),
                    ("artist", &media.artist),
                    ("album", &media.album),
                ] {
                    map.insert(
                        key.into(),
                        Dynamic::from(ImmutableString::from(value.as_str())),
                    );
                }
                let result = self.call(index, "on_track_change", (map,));
                self.show(index, result);
            } else if entry.has(ENTRY_POINT, 3) {
                let result = self.call(
                    index,
                    ENTRY_POINT,
                    (
                        media.title.clone(),
                        media.artist.clone(),
                        media.album.clone(),
                    ),
                );
                self.show(index, result);
            }
        }
    }

    /// Playback became `"playing"`, `"paused"` or `"stopped"`.
    pub fn playback_changed(&mut self, state: &str) {
        for index in 0..self.entries.len() {
            if self.entries[index].has("on_playback", 1) {
                let result = self.call(index, "on_playback", (ImmutableString::from(state),));
                self.show(index, result);
            }
        }
    }

    /// Menu entries per plugin: `(plugin, entries)`.
    pub fn menus(&self) -> impl Iterator<Item = (usize, &[String])> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.menu.is_empty() && entry.has("on_menu", 3))
            .map(|(index, entry)| (index, entry.menu.as_slice()))
    }

    /// Commands per plugin: `(plugin, command)`.
    pub fn commands(&self) -> impl Iterator<Item = (usize, &Command)> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.has("on_command", 3))
            .flat_map(|(index, entry)| entry.commands.iter().map(move |command| (index, command)))
    }

    pub fn run_menu(
        &mut self,
        index: usize,
        item: &str,
        tracks: &[Track],
        playlist: Playlist,
    ) -> Reply {
        self.answer(index, "on_menu", item, tracks, playlist)
    }

    pub fn run_command(
        &mut self,
        index: usize,
        name: &str,
        tracks: &[Track],
        playlist: Playlist,
    ) -> Reply {
        self.answer(index, "on_command", name, tracks, playlist)
    }

    fn answer(
        &mut self,
        index: usize,
        hook: &str,
        what: &str,
        tracks: &[Track],
        playlist: Playlist,
    ) -> Reply {
        if index >= self.entries.len() {
            return Reply::default();
        }
        let selected: Array = tracks
            .iter()
            .take(MAX_TRACKS)
            .map(|track| Dynamic::from_map(track.to_map()))
            .collect();
        let mut list = Map::new();
        list.insert(
            "name".into(),
            Dynamic::from(ImmutableString::from(playlist.name)),
        );
        list.insert(
            "count".into(),
            Dynamic::from_int(playlist.tracks.len() as INT),
        );
        let all: Array = playlist
            .tracks
            .iter()
            .take(MAX_TRACKS)
            .map(|track| Dynamic::from_map(track.to_map()))
            .collect();
        list.insert("tracks".into(), Dynamic::from_array(all));
        let result = self.call(index, hook, (ImmutableString::from(what), selected, list));
        let entry = &mut self.entries[index];
        match result {
            Err(error) => {
                entry.status = error.clone();
                Reply {
                    status: Some(error),
                    changes: Vec::new(),
                }
            }
            Ok(value) => {
                entry.status = "Ready".into();
                let mut reply = Reply::default();
                if let Some(map) = value.clone().try_cast::<Map>() {
                    reply.status = map
                        .get("status")
                        .and_then(|status| status.clone().into_string().ok())
                        .map(|status| short(&status));
                    let changes = map
                        .get("changes")
                        .and_then(|changes| changes.clone().try_cast::<Array>())
                        .unwrap_or_default();
                    let mut unreadable = 0;
                    for change in changes {
                        match read_change(change) {
                            Some(change) => reply.changes.push(change),
                            None => unreadable += 1,
                        }
                    }
                    if unreadable > 0 {
                        reply.status = Some(format!(
                            "{} change(s) from the plugin could not be read",
                            unreadable
                        ));
                    }
                } else if let Ok(text) = value.into_string() {
                    reply.status = Some(short(&text)).filter(|text| !text.is_empty());
                }
                if !reply.changes.is_empty() && !(entry.wants_changes && entry.allow_changes) {
                    let count = reply.changes.len();
                    reply.changes.clear();
                    reply.status = Some(if entry.wants_changes {
                        format!(
                            "The plugin wanted to make {count} change(s). Allow it under Plugins first."
                        )
                    } else {
                        format!(
                            "The plugin wanted to make {count} change(s) without asking for permission (permissions: [\"changes\"])."
                        )
                    });
                }
                reply
            }
        }
    }

    // The plugin list can grow in the same frame that adds a config, before the
    // host is reloaded. Indexing would panic while painting the plugin manager.
    pub fn status(&self, index: usize) -> &str {
        self.entries
            .get(index)
            .map_or("", |entry| entry.status.as_str())
    }

    pub fn output(&self, index: usize) -> &str {
        self.entries
            .get(index)
            .map_or("", |entry| entry.output.as_str())
    }

    /// The API version the plugin declared; 0 when it is not loaded.
    pub fn api(&self, index: usize) -> INT {
        self.entries.get(index).map_or(0, |entry| entry.api)
    }

    /// True when the plugin asks to change tags and playlists.
    pub fn wants_changes(&self, index: usize) -> bool {
        self.entries
            .get(index)
            .is_some_and(|entry| entry.wants_changes)
    }
}

fn read_change(value: Dynamic) -> Option<Change> {
    let map = value.try_cast::<Map>()?;
    let text = |key: &str| -> Option<String> { map.get(key)?.clone().into_string().ok() };
    let path = PathBuf::from(text("path")?);
    Some(match text("action")?.as_str() {
        "set_tag" => Change::SetTag {
            path,
            field: text("field")?,
            value: text("value").unwrap_or_default(),
        },
        "add_to_playlist" => Change::AddToPlaylist {
            playlist: text("playlist")?,
            path,
        },
        "remove_from_playlist" => Change::RemoveFromPlaylist {
            playlist: text("playlist")?,
            path,
        },
        _ => return None,
    })
}

/// Reads `plugin_info()`: API version, menu entries, commands, permissions.
fn read_info(engine: &Engine, entry: &mut Entry) {
    if !entry.has("plugin_info", 0) {
        return;
    }
    let Some(ast) = &entry.script else { return };
    let info = engine.call_fn_with_options::<Dynamic>(
        CallFnOptions::new().eval_ast(false),
        &mut Scope::new(),
        ast,
        "plugin_info",
        (),
    );
    let info = match info.map(|info| info.try_cast::<Map>()) {
        Ok(Some(info)) => info,
        Ok(None) => {
            entry.status = "plugin_info() must return a map such as #{ api: 2 }".into();
            entry.script = None;
            return;
        }
        Err(error) => {
            entry.status = format!("Plugin error: {error}");
            entry.script = None;
            return;
        }
    };
    let api = info
        .get("api")
        .and_then(|api| api.as_int().ok())
        .unwrap_or(1);
    if !(1..=API_VERSION).contains(&api) {
        entry.status = format!("Needs plugin API {api}; this Rust Player has API {API_VERSION}");
        entry.script = None;
        return;
    }
    entry.api = api;
    entry.menu = strings(info.get("menu"));
    entry.wants_changes = strings(info.get("permissions"))
        .iter()
        .any(|permission| permission == "changes");
    let mut problems = Vec::new();
    for command in info
        .get("commands")
        .and_then(|commands| commands.clone().try_cast::<Array>())
        .unwrap_or_default()
        .into_iter()
        .take(MAX_ITEMS)
    {
        let (name, key) = match command.clone().try_cast::<Map>() {
            Some(map) => (
                map.get("name")
                    .and_then(|name| name.clone().into_string().ok()),
                map.get("key")
                    .and_then(|key| key.clone().into_string().ok()),
            ),
            None => (command.into_string().ok(), None),
        };
        let Some(name) = name
            .map(|name| short(&name))
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let key = match key.filter(|key| !key.trim().is_empty()) {
            Some(text) => match parse_key(&text) {
                Some(key) => Some(key),
                None => {
                    problems.push(format!("unknown key “{text}”"));
                    None
                }
            },
            None => None,
        };
        entry.commands.push(Command { name, key });
    }
    if !problems.is_empty() {
        entry.status = format!("Ready, but: {}", problems.join(", "));
    }
}

/// Reads a script of at most 64 KB, saved as UTF-8.
pub(crate) fn read_source(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_SCRIPT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("Could not read script: {error}"))?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err("Script exceeds 64 KB".into());
    }
    let source =
        String::from_utf8(bytes).map_err(|_| "Script must be saved as UTF-8".to_owned())?;
    Ok(source.trim_start_matches('\u{feff}').to_owned())
}

fn compile(engine: &Engine, config: &PluginConfig) -> Result<AST, String> {
    let source = read_source(&config.path)?;
    let ast = engine.compile(&source).map_err(|error| error.to_string())?;
    if !ast.iter_functions().any(|function| {
        (function.name == ENTRY_POINT && function.params.len() == 3)
            || (function.name == "plugin_info" && function.params.is_empty())
    }) {
        return Err("Expected fn on_track(title, artist, album) or fn plugin_info()".into());
    }
    Ok(ast)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_plugin_host_reports_no_status_or_output() {
        let host = Host::load(&[]);
        assert_eq!(host.status(0), "");
        assert_eq!(host.output(0), "");
    }

    fn host(source: &str, allow_changes: bool) -> (tempfile::TempDir, Host) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("test.rhai");
        fs::write(&path, source).unwrap();
        let host = Host::load(&[PluginConfig {
            path,
            enabled: true,
            allow_changes,
        }]);
        (folder, host)
    }

    fn media(title: &str) -> Media {
        Media {
            title: title.into(),
            artist: "Air".into(),
            ..Media::default()
        }
    }

    const PICKER: &str = r#"
        fn plugin_info() {
            #{ api: 2, menu: ["Mark as picked"], permissions: ["changes"],
               commands: [#{ name: "Count", key: "Ctrl+Alt+5" }, "No key"] }
        }
        fn on_menu(item, tracks, playlist) {
            let changes = [];
            for track in tracks {
                changes.push(set_tag(track.path, "comment", "picked"));
                changes.push(add_to_playlist("Picked", track.path));
            }
            #{ status: item + " on " + tracks.len(), changes: changes }
        }
        fn on_command(name, tracks, playlist) {
            name + ": " + playlist.count + " in " + playlist.name
        }
        fn on_track_change(track) { track.title + " (" + track.rating + ")" }
        fn on_playback(state) { "now " + state }
    "#;

    fn tracks() -> Vec<Track> {
        vec![Track {
            path: PathBuf::from("Music/a.flac"),
            info: Some(TrackInfo {
                title: "A".into(),
                rating: Some(3),
                ..TrackInfo::default()
            }),
            stats: crate::search::Stats::default(),
        }]
    }

    #[test]
    fn version_one_plugins_keep_working() {
        let (_folder, mut host) = host(
            "fn on_track(title, artist, album) { artist + \" - \" + title }",
            false,
        );
        assert_eq!(host.api(0), 1);
        host.track_changed(&media("Moon"), None);
        assert_eq!(host.output(0), "Air - Moon");
        assert_eq!(host.menus().count(), 0);
    }

    #[test]
    fn version_two_hooks_see_tracks_playback_and_their_playlist() {
        let (_folder, mut host) = host(PICKER, true);
        assert_eq!(host.status(0), "Ready");
        assert_eq!(host.api(0), 2);
        assert!(host.wants_changes(0));
        let menus: Vec<_> = host.menus().collect();
        assert_eq!(menus, [(0, &["Mark as picked".to_owned()][..])]);
        let commands: Vec<_> = host
            .commands()
            .map(|(_, command)| command.clone())
            .collect();
        assert_eq!(commands[0].name, "Count");
        assert_eq!(commands[0].key, parse_key("ctrl+alt+5"));
        assert_eq!(commands[1].key, None);

        let tracks = tracks();
        host.track_changed(&media("Moon"), tracks.first());
        assert_eq!(host.output(0), "Moon (3)");
        host.playback_changed("paused");
        assert_eq!(host.output(0), "now paused");

        let list = Playlist {
            name: "Mix",
            tracks: &tracks,
        };
        let reply = host.run_command(0, "Count", &[], list);
        assert_eq!(reply.status.as_deref(), Some("Count: 1 in Mix"));
        assert!(reply.changes.is_empty());
    }

    #[test]
    fn changes_need_the_users_permission() {
        let tracks = tracks();
        let list = || Playlist {
            name: "Mix",
            tracks: &[],
        };
        let (_folder, mut allowed) = host(PICKER, true);
        let reply = allowed.run_menu(0, "Mark as picked", &tracks, list());
        assert_eq!(reply.status.as_deref(), Some("Mark as picked on 1"));
        assert_eq!(
            reply.changes,
            [
                Change::SetTag {
                    path: PathBuf::from("Music/a.flac"),
                    field: "comment".into(),
                    value: "picked".into(),
                },
                Change::AddToPlaylist {
                    playlist: "Picked".into(),
                    path: PathBuf::from("Music/a.flac"),
                },
            ]
        );
        let (_folder, mut refused) = host(PICKER, false);
        let reply = refused.run_menu(0, "Mark as picked", &tracks, list());
        assert!(reply.changes.is_empty());
        assert!(reply.status.unwrap().contains("Allow it under Plugins"));
        // Without asking for permission, changes are never applied.
        let sneaky = PICKER.replace(r#"permissions: ["changes"],"#, "");
        let (_folder, mut sneaky) = host(&sneaky, true);
        let reply = sneaky.run_menu(0, "Mark as picked", &tracks, list());
        assert!(reply.changes.is_empty());
    }

    #[test]
    fn the_example_plugin_runs() {
        let (_folder, mut host) = host(include_str!("../examples/pick-tracks.rhai"), true);
        assert_eq!(host.status(0), "Ready");
        let mut tracks = tracks();
        tracks[0].info.as_mut().unwrap().duration = Some(std::time::Duration::from_secs(150));
        host.track_changed(&media("Moon"), tracks.first());
        assert_eq!(host.output(0), "Air / Moon / 3 stars, played 0 times");
        let list = || Playlist {
            name: "Mix",
            tracks: &tracks,
        };
        let reply = host.run_menu(0, "Mark as picked", &tracks, list());
        assert_eq!(reply.status.as_deref(), Some("Picked 1 tracks"));
        assert_eq!(reply.changes.len(), 2);
        let reply = host.run_command(0, "Count tracks", &[], list());
        assert_eq!(reply.status.as_deref(), Some("Mix: 1 tracks, 2 minutes"));
    }

    #[test]
    fn a_plugin_can_change_many_tracks_at_once() {
        let many: Vec<Track> = (0..500)
            .map(|index| Track {
                path: PathBuf::from(format!("Music/{index}.flac")),
                ..Track::default()
            })
            .collect();
        let (_folder, mut host) = host(PICKER, true);
        let reply = host.run_menu(
            0,
            "Mark as picked",
            &many,
            Playlist {
                name: "Mix",
                tracks: &many,
            },
        );
        assert_eq!(reply.status.as_deref(), Some("Mark as picked on 500"));
        assert_eq!(reply.changes.len(), 1_000);
    }

    #[test]
    fn broken_or_too_new_plugins_report_why() {
        let (_folder, host_a) = host("fn plugin_info() { #{ api: 9 } }", false);
        assert!(host_a.status(0).contains("API 9"));
        let (_folder, host_b) = host("fn plugin_info() { 1 }", false);
        assert!(host_b.status(0).contains("must return a map"));
        let (_folder, host_c) = host("fn other() {}", false);
        assert!(host_c.status(0).contains("plugin_info"));
        let (_folder, mut endless) = host(
            "fn plugin_info() { #{ api: 2, menu: [\"Spin\"] } }
             fn on_menu(item, tracks, playlist) { loop {} }",
            false,
        );
        let reply = endless.run_menu(
            0,
            "Spin",
            &[],
            Playlist {
                name: "",
                tracks: &[],
            },
        );
        assert!(reply.status.unwrap().starts_with("Plugin error"));
        assert_eq!(parse_key("F7").map(|key| key.key), Some("F7".into()));
        assert_eq!(parse_key("Ctrl+Nope"), None);
        assert_eq!(
            tag_key("Album Artist"),
            Some(lofty::tag::ItemKey::AlbumArtist)
        );
        assert_eq!(tag_key("lyrics"), None);
    }

    #[test]
    fn disabled_plugins_keep_their_status_without_reading_the_script() {
        let configs = [PluginConfig {
            path: PathBuf::from("missing.rhai"),
            enabled: false,
            allow_changes: false,
        }];
        let host = Host::load(&configs);
        assert_eq!(host.status(0), "Disabled");
        assert_eq!(host.status(1), "");
        assert_eq!(host.output(0), "");
    }
}
