use crate::{Library, Player, library};
use eframe::egui;
use std::{collections::HashSet, path::PathBuf};

pub(super) fn choose(ui: &mut egui::Ui, lib: &Library, source: Option<usize>) -> Option<usize> {
    super::navigation::menu(ui);
    let mut choice = None;
    egui::ScrollArea::vertical()
        .max_height(280.)
        .show(ui, |ui| {
            let mut any = false;
            for (i, p) in lib.playlists.iter().enumerate() {
                if Some(i) == source
                    || Some(i) == lib.favorites
                    || Some(i) == lib.jellyfin
                    || p.album_list
                    || p.smart_query.is_some()
                    || p.service.is_some()
                    || p.watch_folder.is_some()
                {
                    continue;
                }
                any = true;
                if ui.button(format!("Add to {}", p.name)).clicked() {
                    choice = Some(i);
                    ui.close();
                }
            }
            if !any {
                ui.weak("Create a regular playlist first.");
            }
        });
    choice
}

impl Player {
    pub(super) fn add_selected_songs(
        &mut self,
        dest: usize,
        mut paths: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        let Some(list) = self.library.playlists.get(dest) else {
            return;
        };
        let name = list.name.clone();
        let mut seen: HashSet<_> = list
            .tracks
            .iter()
            .map(|p| library::song_identity(p))
            .collect();
        paths.retain(|p| seen.insert(library::song_identity(p)));
        let count = paths.len();
        if count == 0 {
            self.show_notice(format!("Already in {name}"));
            return;
        }
        self.append_to_playlist(dest, paths, ctx);
        self.show_notice(if count == 1 {
            format!("Added to {name}")
        } else {
            format!("Added {count} tracks to {name}")
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::stream;
    use egui_kittest::kittest::Queryable;
    #[test]
    fn transport_menu_preserves_service_metadata() {
        let mut t =
            crate::ui_tests::TestPlayer::with_library(|l| l.playlists[0].name = "Keepers".into());
        for (i, key) in [
            "spotify/web/0VjIjW4GlUZAMYd2vXMi3b",
            "catalog/video/abcdefghijk",
            "soundcloud/track/123",
        ]
        .iter()
        .enumerate()
        {
            let title = format!("Preview {i}");
            let path = stream::media_entry(
                &format!("https://music-service.invalid/{key}"),
                &stream::MediaTrack {
                    title: title.clone(),
                    artist: "Test artist".into(),
                    ..Default::default()
                },
            );
            let host = &mut t.player().dialogs.services.embedded;
            host.spotify = true;
            host.row = Some(crate::TrackId(rand::random()));
            host.detached_path = Some(path.clone());
            t.settle();
            t.harness.get_by_label(&title).click_secondary();
            t.settle();
            t.click("Add to Keepers");
            assert_eq!(t.player().library.playlists[0].tracks[i], path);
        }
    }
    #[test]
    fn favorites_context_menu_copies_the_original_song() {
        let path = stream::media_entry(
            "https://music-service.invalid/catalog/video/abcdefghijk",
            &stream::MediaTrack {
                title: "UniqueSong".into(),
                artist: "Sample".into(),
                ..Default::default()
            },
        );
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.playlists[0].name = "Keepers".into();
            l.add_favorite(&path);
            l.selected = l.favorites.unwrap();
            l.rebuild_locations();
        });
        t.wait_for("favorite song", |p| {
            p.views
                .get(&p.library.selected)
                .is_some_and(|v| !v.tracks.is_empty())
        });
        t.settle();
        t.harness
            .get_by_label_contains("UniqueSong")
            .click_secondary();
        t.settle();
        t.harness.get_by_label_contains("Add to playlist").click();
        t.settle();
        t.click("Add to Keepers");
        assert_eq!(t.player().library.playlists[0].tracks[0], path);
        assert!(t.player().library.is_favorite(&path));
    }
    #[test]
    fn playlist_copy_skips_duplicates() {
        let mut t = crate::ui_tests::TestPlayer::new();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.add_selected_songs(0, vec!["song.flac".into(), "song.flac".into()], &ctx);
        p.add_selected_songs(0, vec!["song.flac".into()], &ctx);
        assert_eq!(p.library.playlists[0].tracks.len(), 1);
    }
}
