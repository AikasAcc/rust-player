//! Local snapshots use the same playlist view and index as file playlists.
use super::{Link, Reply, Service};
use crate::{Player, PlaylistAction, library::Playlist};
use eframe::egui;
use std::collections::HashSet;

const SERVICES: [Service; 3] = [Service::Spotify, Service::SoundCloud, Service::YouTube];

fn group(list: &Playlist) -> Option<Service> {
    if let Some(link) = &list.service {
        return Some(link.service);
    }
    // Older imports stored the service only in the playlist name.
    let (prefix, _) = list.name.split_once(" · ")?;
    SERVICES.into_iter().find(|s| s.details().0 == prefix)
}

impl Player {
    pub(crate) fn service_groups(
        &mut self,
        ui: &mut egui::Ui,
        indices: &[usize],
        selected: &mut usize,
        play: &mut Option<usize>,
        action: &mut Option<(usize, PlaylistAction)>,
    ) {
        let mut changed = false;
        for service in SERVICES {
            #[cfg(windows)]
            let mut bulk = false;
            let i = service as usize;
            let name = service.details().0;
            let mut toggle = None;
            let mut toggle_remote = None;

            let hidden_ids = &self.library.hidden_service_lists[i];
            let mut online = None;
            let mut manage = false;
            let account = &self.dialogs.services.accounts[i];
            if service != Service::YouTube
                && !(cfg!(windows) && service == Service::Spotify)
                && account.web_lists.is_empty()
                && account.lists.lists.is_empty()
                && account.token.is_empty()
                && account.job.is_none()
                && account.message.is_empty()
                && !indices
                    .iter()
                    .any(|&index| group(&self.library.playlists[index]) == Some(service))
            {
                continue;
            }
            let collapsed = &mut self.library.service_collapsed[i];
            ui.push_id(("service-group", i), |ui| {
                ui.add_space(5.);
                ui.horizontal(|ui| {
                    let arrow = if *collapsed { "▸" } else { "▾" };
                    let label = egui::RichText::new(format!("{arrow}   {name}")).strong();
                    if ui
                        .add(egui::Button::new(label).frame(false))
                        .on_hover_text("Show or hide playlists")
                        .clicked()
                    {
                        *collapsed = !*collapsed;
                        changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("...")
                            .on_hover_text("Sign in, import or manage playlists")
                            .clicked()
                        {
                            manage = true;
                        }
                    });
                });
                if *collapsed {
                    return;
                }
                let mut known = HashSet::new();
                let mut hidden = vec![];
                let mut other_copies = Vec::new();
                let mut any = false;
                ui.indent("lists", |ui| {
                    for &index in indices {
                        let list = &self.library.playlists[index];
                        if group(list) != Some(service) {
                            continue;
                        }
                        if let Some(link) = &list.service {
                            if !link.id.is_empty() {
                                known.insert(link.id.as_str());
                            }
                            if account.lists.non_music.contains(&link.id) {
                                other_copies.push(index);
                                continue;
                            }
                            if link.hidden {
                                hidden.push(index);
                                continue;
                            }
                        }
                        any = true;
                        let title = list
                            .name
                            .split_once(" · ")
                            .filter(|(p, _)| *p == name)
                            .map_or(list.name.as_str(), |(_, s)| s);
                        let active = !self.dialogs.services.web_open
                            && !self.album_list.open
                            && *selected == index;
                        let row = ui
                            .push_id(index, |ui| {
                                ui.add(egui::Button::selectable(active, title).truncate())
                            })
                            .inner;
                        let row = row.on_hover_text(&list.name);
                        if row.clicked() || row.double_clicked() {
                            *selected = index;
                            if matches!(service, Service::Spotify | Service::YouTube)
                                && !account.token.is_empty()
                                && account.job.is_none()
                                && let Some(link) = &list.service
                                && !link.id.is_empty()
                                && (service == Service::YouTube
                                    || !account.spotify.fetched.contains(&link.id))
                            {
                                online = if link.id == "spotify:liked" {
                                    Some(super::List {
                                        name: "Liked Songs".into(),
                                        ..Default::default()
                                    })
                                } else {
                                    account
                                        .lists
                                        .lists
                                        .iter()
                                        .find(|r| r.id == link.id)
                                        .cloned()
                                };
                            }
                            self.album_list.open = false;
                            self.album_grid.enabled = false;
                            self.dialogs.services.web_open = false;
                            if row.double_clicked() {
                                *play = Some(index);
                            }
                        }
                        row.context_menu(|ui| {
                            if let Some(link) = &list.service
                                && let Some(url) = link.spotify_url()
                            {
                                ui.hyperlink_to("View on Spotify", url);
                            }
                            #[cfg(windows)]
                            if service == Service::Spotify
                                && let Some(link) = &list.service
                                && let Some(web) =
                                    account.web_lists.iter().find(|l| l.id == link.id)
                                && ui.button("Refresh from Spotify").clicked()
                            {
                                online = Some(web.clone());
                                ui.close();
                            }
                            if ui.button("Hide playlist").clicked() {
                                toggle = Some(index);
                                ui.close();
                            }
                            for (label, cmd) in [
                                ("Rename", PlaylistAction::Rename),
                                ("Duplicate", PlaylistAction::Copy),
                                ("Export", PlaylistAction::ExportAbsolute),
                                ("Delete local copy", PlaylistAction::Delete),
                            ] {
                                if ui.button(label).clicked() {
                                    *action = Some((index, cmd));
                                    ui.close();
                                }
                            }
                        });
                    }
                    let liked = super::List {
                        name: "Liked Songs".into(),
                        ..Default::default()
                    };
                    let mut hidden_remote = vec![];
                    let include_liked = service == Service::Spotify && !account.token.is_empty();
                    for list in include_liked
                        .then_some(&liked)
                        .into_iter()
                        .chain(&account.web_lists)
                        .chain(
                            account
                                .lists
                                .lists
                                .iter()
                                .filter(|l| !account.web_lists.iter().any(|w| w.id == l.id)),
                        )
                    {
                        let list_id = if service == Service::Spotify && list.id.is_empty() {
                            "spotify:liked"
                        } else {
                            list.id.as_str()
                        };
                        if known.contains(list_id) {
                            continue;
                        }
                        if hidden_ids.contains(list_id) {
                            hidden_remote.push((list, list_id));
                            continue;
                        }
                        any = true;
                        let label = if list.name.is_empty() {
                            "Untitled playlist"
                        } else {
                            list.name.as_str()
                        };
                        let remote = ui
                            .push_id(&list.id, |ui| {
                                ui.add_enabled(
                                    account.job.is_none(),
                                    egui::Button::new(label).frame(false).truncate(),
                                )
                                .on_hover_text("Load songs and keep a local copy")
                            })
                            .inner;
                        remote.context_menu(|ui| {
                            if ui.button("Hide playlist").clicked() {
                                toggle_remote = Some(list_id.to_owned());
                                ui.close();
                            }
                        });
                        if remote.clicked() {
                            online = Some(list.clone());
                        }
                    }
                    if !other_copies.is_empty() {
                        any = true;
                        ui.menu_button("Other local copies", |ui| {
                            for index in other_copies {
                                if ui.button(&self.library.playlists[index].name).clicked() {
                                    *selected = index;
                                    self.album_list.open = false;
                                    self.album_grid.enabled = false;
                                    self.dialogs.services.web_open = false;
                                    ui.close();
                                }
                            }
                        });
                    }
                    #[cfg(windows)]
                    if service == Service::Spotify
                        && account.web_lists.is_empty()
                        && account.token.is_empty()
                        && account.job.is_none()
                        && !self.dialogs.services.spotify_player.scanning()
                        && ui
                            .small_button("Connect Spotify")
                            .on_hover_text("Sign in to load playlists directly from Spotify")
                            .clicked()
                    {
                        self.dialogs.services.spotify_player.connect_library();
                    }
                    if !hidden.is_empty() || !hidden_remote.is_empty() {
                        ui.menu_button(
                            format!("Hidden ({})", hidden.len() + hidden_remote.len()),
                            |ui| {
                                for (list, list_id) in hidden_remote {
                                    if ui.button(&list.name).clicked() {
                                        toggle_remote = Some(list_id.to_owned());
                                        ui.close();
                                    }
                                }
                                for index in hidden {
                                    if ui.button(&self.library.playlists[index].name).clicked() {
                                        toggle = Some(index);
                                        ui.close();
                                    }
                                }
                            },
                        );
                    } else if !any && account.job.is_none() {
                        #[cfg(windows)]
                        if service == Service::Spotify {
                            bulk = ui
                                .small_button("Import playlists…")
                                .on_hover_text("Spotify Account Data ZIP, Playlist JSON or CSV")
                                .clicked();
                        } else {
                            manage |= ui
                                .small_button(if service == Service::YouTube {
                                    "Connect YouTube Music"
                                } else {
                                    "Connect or import"
                                })
                                .clicked();
                        }
                        #[cfg(not(windows))]
                        {
                            manage |= ui
                                .small_button(if service == Service::YouTube {
                                    "Connect YouTube Music"
                                } else {
                                    "Connect or import"
                                })
                                .clicked();
                        }
                    }
                    #[cfg(windows)]
                    if service == Service::Spotify && !account.web_lists.is_empty() {
                        self.dialogs.services.spotify_player.refresh_button(ui);
                    }
                    #[cfg(windows)]
                    if service == Service::Spotify
                        && self.dialogs.services.spotify_player.scanning()
                    {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            let count = self.dialogs.services.spotify_player.scan_count();
                            if count > 0 {
                                ui.weak(format!("{count} found"));
                            }
                        });
                    }
                    if account.job.is_some() {
                        ui.spinner();
                    }
                    if !account.message.is_empty()
                        && !self.dialogs.services.open
                        && ui
                            .small_button("Details...")
                            .on_hover_text(&account.message)
                            .clicked()
                    {
                        manage = true;
                    }
                });
            });
            if let Some(id) = toggle_remote {
                let ids = &mut self.library.hidden_service_lists[i];
                if !ids.remove(&id) {
                    ids.insert(id);
                }
                changed = true;
            }
            if let Some(index) = toggle {
                let link = self.library.playlists[index]
                    .service
                    .get_or_insert_with(|| Link {
                        service,
                        id: String::new(),
                        hidden: false,
                        cover: None,
                        fingerprint: None,
                        youtube_fallbacks: Default::default(),
                    });
                link.hidden = !link.hidden;
                changed = true;
            }
            let services = &mut self.dialogs.services;
            #[cfg(windows)]
            if bulk {
                services.accounts[i].pick_playlists(service, ui.ctx());
            }
            if manage {
                services.tab = service;
                services.open = true;
            }
            if let Some(list) = online {
                let account = &mut services.accounts[i];
                #[cfg(windows)]
                if service == Service::Spotify && account.web_lists.iter().any(|w| w.id == list.id)
                {
                    services.spotify_player.load_playlist(list);
                    continue;
                }
                let api = account.api(service);
                account.run(ui.ctx(), move || {
                    api.snapshot(list).map(|p| Reply::Snapshots(vec![p]))
                });
            }
        }
        if changed {
            self.save_view();
        }
    }
}
pub(crate) fn grouped(list: &Playlist) -> bool {
    group(list).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_groups_and_hidden_links_survive_rename_and_reload() {
        let mut lib = crate::library::Library::default();
        let list = &mut lib.playlists[0];
        list.name = "Spotify · Mix".into();
        assert_eq!(group(list), Some(Service::Spotify));
        list.name = "Weekend".into();
        assert!(!grouped(list));
        list.service = Some(Link {
            service: Service::YouTube,
            id: "abc".into(),
            hidden: true,
            cover: None,
            fingerprint: None,
            youtube_fallbacks: Default::default(),
        });
        lib.service_collapsed[1] = true;
        let copy: crate::library::Library =
            serde_json::from_slice(&serde_json::to_vec(&lib).unwrap()).unwrap();
        assert_eq!(group(&copy.playlists[0]), Some(Service::YouTube));
        assert!(copy.playlists[0].service.as_ref().unwrap().hidden);
        assert!(copy.service_collapsed[1]);
    }

    #[test]
    fn sidebar_collapses_hides_and_restores_service_lists() {
        use egui_kittest::kittest::Queryable;
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            let mut list = l.playlists[0].clone();
            list.name = "Spotify · My test mix".into();
            l.playlists.push(list);
        });
        t.settle();
        assert!(!t.has("Show Spotify"));
        assert!(!t.has("Sign in with Spotify"));
        t.click("▾   Spotify");
        assert!(!t.has("My test mix"));
        t.click("▸   Spotify");
        t.harness.get_by_label("My test mix").click_secondary();
        t.settle();
        t.click("Hide playlist");
        assert!(
            t.player().library.playlists[1]
                .service
                .as_ref()
                .unwrap()
                .hidden
        );
        t.click("Hidden (1)");
        t.click("Spotify · My test mix");
        t.click("My test mix");
        assert_eq!(t.player().library.selected, 1);
        assert!(!t.player().dialogs.services.web_open);
    }

    #[test]
    fn spotify_web_lists_show_without_an_import_or_api_token() {
        let mut t = crate::ui_tests::TestPlayer::new();
        let a = &mut t.player().dialogs.services.accounts[0];
        a.web_lists.push(super::super::List {
            id: "a".repeat(22),
            name: "Web mix".into(),
            ..Default::default()
        });
        a.reveal = true;
        t.settle();
        assert!(t.has("Web mix"));
        assert!(!t.player().dialogs.services.open);
    }

    #[test]
    fn spotify_login_reveals_likes_and_catalog_without_browser_panel() {
        let mut t = crate::ui_tests::TestPlayer::new();
        let a = &mut t.player().dialogs.services.accounts[0];
        a.token = "fixture".into();
        a.lists.lists.push(super::super::List {
            id: "id".into(),
            name: "Fresh Mix".into(),
            ..Default::default()
        });
        t.settle();
        assert!(t.has("Liked Songs"));
        assert!(t.has("Fresh Mix"));
        assert!(!t.player().dialogs.services.web_open);
    }

    #[test]
    fn connect_opens_native_dialog_without_key_fields() {
        let mut t = crate::ui_tests::TestPlayer::new();
        t.settle();
        assert_eq!(t.has("▾   Spotify") || t.has("▸   Spotify"), cfg!(windows));
        assert!(!t.has("▾   SoundCloud"));
        assert!(t.has("▾   YouTube Music") || t.has("▸   YouTube Music"));
        t.player().dialogs.services.open = true;
        t.settle();
        assert!(t.has("Sign in with Spotify"));
        assert!(!t.has("Client ID"));
        assert!(!t.player().dialogs.services.web_open);
    }
}
