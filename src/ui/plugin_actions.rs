//! Plugin API v2 inside the player: tells plugins about tracks and playback,
//! runs their menu entries and commands, and applies the changes they ask
//! for when the user allowed it. A plugin may change only the tracks it was
//! shown, so it cannot reach other files through the player.

use crate::plugins::{self, Change, Reply};
use crate::*;
use std::{collections::HashMap, path::Path};

impl Player {
    fn plugin_track(&self, path: &Path, info: Option<library::TrackInfo>) -> plugins::Track {
        plugins::Track {
            path: path.to_path_buf(),
            info,
            stats: self.listening.stats(path),
        }
    }

    fn plugin_tracks(&self, list: usize, indices: &[usize]) -> Vec<plugins::Track> {
        self.selected_tracks(list, indices)
            .into_iter()
            .map(|(path, info)| self.plugin_track(&path, info))
            .collect()
    }

    fn plugin_playlist(&self, list: usize) -> Vec<plugins::Track> {
        let count = self.library.playlists[list]
            .tracks
            .len()
            .min(plugins::MAX_TRACKS);
        self.plugin_tracks(list, &(0..count).collect::<Vec<_>>())
    }

    /// Tells plugins about the playing track.
    pub(crate) fn notify_plugins_of_track(&mut self) {
        let Some(playing) = &self.playing else {
            return;
        };
        let track = self.library.locate(playing.id).and_then(|(list, index)| {
            let path = self.library.playlists[list].tracks.get(index)?;
            let info = self
                .views
                .get(&list)
                .and_then(|view| view.tracks.get(index))
                .cloned();
            Some(self.plugin_track(path, info))
        });
        self.plugins.track_changed(&playing.media, track.as_ref());
    }

    /// Tells plugins when playback starts, pauses or stops.
    pub(crate) fn poll_plugin_playback(&mut self) {
        let state = match &self.playing {
            None => "stopped",
            Some(playing) if playing.sink.is_paused() => "paused",
            Some(_) => "playing",
        };
        if self.plugin_playback != state {
            self.plugin_playback = state;
            self.plugins.playback_changed(state);
        }
    }

    /// A plugin's entry in the track context menu was chosen.
    pub(crate) fn run_plugin_menu(
        &mut self,
        plugin: usize,
        item: &str,
        list: usize,
        indices: &[usize],
        ctx: &egui::Context,
    ) {
        let tracks = self.plugin_tracks(list, indices);
        let all = self.plugin_playlist(list);
        let name = self.library.playlists[list].name.clone();
        let reply = self.plugins.run_menu(
            plugin,
            item,
            &tracks,
            plugins::Playlist {
                name: &name,
                tracks: &all,
            },
        );
        self.apply_plugin_reply(plugin, reply, &tracks, &all, ctx);
    }

    /// Runs plugin commands whose keys were pressed. Built-in keys come
    /// first and are already consumed by then.
    pub(crate) fn handle_plugin_keys(&mut self, ctx: &egui::Context) {
        if self.hotkey_recording.is_some()
            || self.shortcut_recording.is_some()
            || ctx.memory(|memory| memory.focused().is_some())
        {
            return;
        }
        let mut pressed = Vec::new();
        ctx.input_mut(|input| {
            for (plugin, command) in self.plugins.commands() {
                let Some(key) = &command.key else { continue };
                let Some(egui_key) = key.egui_key() else {
                    continue;
                };
                if input.consume_key(key.modifiers(), egui_key) {
                    pressed.push((plugin, command.name.clone()));
                }
            }
        });
        for (plugin, name) in pressed {
            self.run_plugin_command(plugin, &name, ctx);
        }
    }

    /// Runs a plugin command on the selected tracks of the open playlist,
    /// or on the playing track when nothing is selected.
    pub(crate) fn run_plugin_command(&mut self, plugin: usize, name: &str, ctx: &egui::Context) {
        let list = self.library.selected;
        let mut indices: Vec<usize> = self.track_selection.iter().copied().collect();
        indices.sort_unstable();
        if indices.is_empty()
            && let Some((playing_list, index)) = self
                .playing
                .as_ref()
                .and_then(|playing| self.library.locate(playing.id))
            && playing_list == list
        {
            indices.push(index);
        }
        let tracks = self.plugin_tracks(list, &indices);
        let all = self.plugin_playlist(list);
        let playlist_name = self.library.playlists[list].name.clone();
        let reply = self.plugins.run_command(
            plugin,
            name,
            &tracks,
            plugins::Playlist {
                name: &playlist_name,
                tracks: &all,
            },
        );
        self.apply_plugin_reply(plugin, reply, &tracks, &all, ctx);
    }

    fn apply_plugin_reply(
        &mut self,
        plugin: usize,
        reply: Reply,
        tracks: &[plugins::Track],
        all: &[plugins::Track],
        ctx: &egui::Context,
    ) {
        let name = self
            .library
            .plugins
            .get(plugin)
            .map(plugins::PluginConfig::name)
            .unwrap_or_default();
        let shown: HashSet<String> = tracks
            .iter()
            .chain(all)
            .map(|track| library::path_key(&track.path))
            .collect();
        let mut problems = Vec::new();
        let mut tags: HashMap<PathBuf, Vec<(lofty::tag::ItemKey, String)>> = HashMap::new();
        let mut additions: Vec<(String, PathBuf)> = Vec::new();
        let mut removals: Vec<(String, PathBuf)> = Vec::new();
        for change in reply.changes {
            let (Change::SetTag { path, .. }
            | Change::AddToPlaylist { path, .. }
            | Change::RemoveFromPlaylist { path, .. }) = &change;
            if !shown.contains(&library::path_key(path)) {
                problems.push(format!("{} was not given to the plugin", path.display()));
                continue;
            }
            match change {
                Change::SetTag { path, field, value } => match plugins::tag_key(&field) {
                    Some(key) if !crate::stream::is_stream(&path) => {
                        tags.entry(path).or_default().push((key, value));
                    }
                    Some(_) => problems.push("streams have no tags".into()),
                    None => problems.push(format!("unknown tag field “{field}”")),
                },
                Change::AddToPlaylist { playlist, path } => additions.push((playlist, path)),
                Change::RemoveFromPlaylist { playlist, path } => removals.push((playlist, path)),
            }
        }
        let mut done = Vec::new();
        for (playlist, path) in removals {
            let Some(list) = self
                .library
                .playlists
                .iter()
                .position(|list| list.name == playlist && list.smart_query.is_none())
            else {
                problems.push(format!("no playlist “{playlist}” to remove from"));
                continue;
            };
            let indices: Vec<usize> = self.library.playlists[list]
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, track)| library::same_path(track, &path))
                .map(|(index, _)| index)
                .collect();
            if !indices.is_empty() {
                self.remove_tracks(list, &indices);
                done.push(format!("removed a track from {playlist}"));
            }
        }
        let mut by_list: Vec<(usize, Vec<PathBuf>)> = Vec::new();
        for (playlist, path) in additions {
            let list = match self
                .library
                .playlists
                .iter()
                .position(|list| list.name == playlist)
            {
                Some(list) if self.library.playlists[list].smart_query.is_some() => {
                    problems.push(format!("“{playlist}” is a smart playlist"));
                    continue;
                }
                Some(list) => list,
                None if playlist.trim().is_empty() => {
                    problems.push("a playlist needs a name".into());
                    continue;
                }
                None => {
                    self.library.playlists.push(library::Playlist {
                        name: playlist.trim().to_owned(),
                        tracks: Vec::new(),
                        ids: Vec::new(),
                        pinned: false,
                        sidebar_position: None,
                        sort: Sort::Added,
                        descending: false,
                        sort_format: String::new(),
                        smart_query: None,
                        album_list: false,
                        watch_folder: None,
                        service: None,
                        cover: Default::default(),
                    });
                    self.library.rebuild_locations();
                    self.library.playlists.len() - 1
                }
            };
            let already = self.library.playlists[list]
                .tracks
                .iter()
                .any(|track| library::same_path(track, &path));
            if already {
                continue;
            }
            match by_list.iter_mut().find(|(known, _)| *known == list) {
                Some((_, paths)) => paths.push(path),
                None => by_list.push((list, vec![path])),
            }
        }
        for (list, paths) in by_list {
            done.push(format!(
                "added {} to {}",
                paths.len(),
                self.library.playlists[list].name
            ));
            self.import_into(list, paths, ctx);
        }
        if !tags.is_empty() {
            if self.tag_job.is_some() {
                problems.push("tags are being written already; try again".into());
            } else {
                let paths: Vec<PathBuf> = tags.keys().cloned().collect();
                self.start_file_job(
                    paths,
                    "The plugin wrote tags of",
                    move |path| tagging::write_fields(path, &tags[path]),
                    ctx,
                );
                // The tag job reports its own progress.
                if problems.is_empty() && reply.status.is_none() {
                    return;
                }
            }
        }
        let mut parts: Vec<String> = reply.status.into_iter().collect();
        parts.extend(done);
        if !problems.is_empty() {
            parts.push(format!("skipped: {}", problems.join("; ")));
        }
        if !parts.is_empty() {
            self.status = format!("{name}: {}", parts.join(" · "));
        }
    }
}
