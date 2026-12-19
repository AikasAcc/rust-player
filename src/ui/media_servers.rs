//! Add → Media servers: find UPnP/DLNA servers, browse them and add
//! their tracks to the playlist. Nothing goes out to the network until the
//! user starts a search.

use crate::upnp::{self, Entry, Server};
use crate::*;

type Listing = Result<Vec<Entry>, String>;

#[derive(Default)]
pub(crate) struct MediaServers {
    local: bool,
    servers: Option<Result<Vec<Server>, String>>,
    search_rx: Option<mpsc::Receiver<Result<Vec<Server>, String>>>,
    server: Option<usize>,
    /// The open folders from the top: (id, title).
    path: Vec<(String, String)>,
    entries: Option<Listing>,
    browse_rx: Option<mpsc::Receiver<Listing>>,
}

impl MediaServers {
    /// True when the open folder has been listed (or failed to list).
    #[cfg(test)]
    pub fn listing_ready(&self) -> bool {
        self.browse_rx.is_none() && self.entries.is_some()
    }

    fn search(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(upnp::discover(std::time::Duration::from_secs(3)));
            repaint.request_repaint();
        });
        *self = Self {
            local: true,
            search_rx: Some(rx),
            ..Self::default()
        };
    }

    fn open(&mut self, id: String, title: String, ctx: &egui::Context) {
        let Some(Ok(servers)) = &self.servers else {
            return;
        };
        let Some(server) = self.server.and_then(|index| servers.get(index)).cloned() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let wanted = id.clone();
        std::thread::spawn(move || {
            let _ = tx.send(upnp::browse(&server, &wanted));
            repaint.request_repaint();
        });
        if let Some(at) = self.path.iter().position(|(open, _)| *open == id) {
            self.path.truncate(at + 1);
        } else {
            self.path.push((id, title));
        }
        self.entries = None;
        self.browse_rx = Some(rx);
    }
}

fn length(track: &stream::MediaTrack) -> String {
    track.duration.map_or_else(String::new, |duration| {
        let seconds = duration.as_secs();
        format!("{}:{:02}", seconds / 60, seconds % 60)
    })
}

impl Player {
    pub(crate) fn open_media_servers(&mut self, _ctx: &egui::Context) {
        self.media_servers
            .get_or_insert_with(MediaServers::default)
            .local = false;
        self.dialogs.jellyfin.show();
    }

    pub(crate) fn media_servers_window(&mut self, ctx: &egui::Context) {
        let Some(window) = &mut self.media_servers else {
            return;
        };
        if let Some(rx) = &window.search_rx
            && let Ok(result) = rx.try_recv()
        {
            window.search_rx = None;
            let single = matches!(&result, Ok(servers) if servers.len() == 1);
            window.servers = Some(result);
            if single {
                window.server = Some(0);
                window.open("0".into(), "Top".into(), ctx);
            }
        }
        if let Some(rx) = &window.browse_rx
            && let Ok(result) = rx.try_recv()
        {
            window.browse_rx = None;
            window.entries = Some(result);
        }
        let mut open = true;
        let mut toggle_sidebar = false;
        let mut add: Option<(Vec<PathBuf>, bool)> = None;
        egui::Window::new("Media servers")
            .open(&mut open)
            .collapsible(false)
            .default_width(620.0)
            .default_height(520.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut window.local, false, "Jellyfin");
                    if ui
                        .selectable_value(&mut window.local, true, "Local network")
                        .clicked()
                        && window.search_rx.is_none()
                        && window.servers.is_none()
                    {
                        window.search(ctx);
                    }
                });
                ui.separator();
                if !window.local {
                    let exists = self.library.jellyfin.is_some();
                    let visible = exists && !self.library.jellyfin_hidden;
                    if exists || self.dialogs.jellyfin.connected() {
                        ui.horizontal(|ui| {
                            let label = if visible {
                                "Hide from sidebar"
                            } else {
                                "Show in sidebar"
                            };
                            toggle_sidebar = ui.button(label).clicked();
                            if !visible {
                                ui.weak("Jellyfin is not shown in Library.");
                            }
                        });
                        ui.separator();
                    }
                    add = self.dialogs.jellyfin.panel(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            window.search_rx.is_none(),
                            egui::Button::new("Search again"),
                        )
                        .on_hover_text(
                            "Asks devices on your local network for UPnP/DLNA media servers. \
                             Rust Player opens no port for this.",
                        )
                        .clicked()
                    {
                        window.search(ctx);
                    }
                    if window.search_rx.is_some() {
                        ui.spinner();
                        ui.weak("Searching the local network…");
                    }
                });
                let mut choose = None;
                match &window.servers {
                    None => {}
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    Some(Ok(servers)) if servers.is_empty() => {
                        ui.weak(
                            "No media server answered. Check that it is on and in the same \
                             network, and that the Windows firewall lets Rust Player receive \
                             its answer.",
                        );
                    }
                    Some(Ok(servers)) => {
                        ui.horizontal_wrapped(|ui| {
                            for (index, server) in servers.iter().enumerate() {
                                if ui
                                    .selectable_label(window.server == Some(index), &server.name)
                                    .clicked()
                                {
                                    choose = Some(index);
                                }
                            }
                        });
                    }
                }
                if let Some(index) = choose {
                    window.server = Some(index);
                    window.path.clear();
                    window.open("0".into(), "Top".into(), ctx);
                }
                if window.server.is_none() {
                    return;
                }
                ui.separator();
                let mut go = None;
                ui.horizontal_wrapped(|ui| {
                    let last = window.path.len().saturating_sub(1);
                    for (index, (id, title)) in window.path.iter().enumerate() {
                        if index > 0 {
                            ui.weak("›");
                        }
                        if index < last {
                            if ui.link(title).clicked() {
                                go = Some((id.clone(), title.clone()));
                            }
                        } else {
                            ui.strong(title);
                        }
                    }
                });
                match &window.entries {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.weak("Loading…");
                        });
                    }
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    Some(Ok(entries)) => {
                        let tracks: Vec<PathBuf> = entries
                            .iter()
                            .filter_map(|entry| match entry {
                                Entry::Track {
                                    url,
                                    track,
                                    variants,
                                } => Some(crate::quality::entry(url, track, variants)),
                                Entry::Folder { .. } => None,
                            })
                            .collect();
                        let height = (ui.available_height() - 40.0).max(120.0);
                        egui::ScrollArea::vertical()
                            .id_salt("media server entries")
                            .max_height(height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if entries.is_empty() {
                                    ui.weak("This folder is empty.");
                                }
                                for entry in entries {
                                    match entry {
                                        Entry::Folder {
                                            id,
                                            title,
                                            children,
                                        } => {
                                            let label = match children {
                                                Some(count) => format!("▸ {title}  ({count})"),
                                                None => format!("▸ {title}"),
                                            };
                                            if ui.selectable_label(false, label).clicked() {
                                                go = Some((id.clone(), title.clone()));
                                            }
                                        }
                                        Entry::Track {
                                            url,
                                            track,
                                            variants,
                                        } => {
                                            let mut text = String::new();
                                            if let Some(number) = track.number {
                                                text.push_str(&format!("{number:02}  "));
                                            }
                                            text.push_str(&track.title);
                                            if !track.artist.is_empty() {
                                                text.push_str(&format!(" — {}", track.artist));
                                            }
                                            let duration = length(track);
                                            if !duration.is_empty() {
                                                text.push_str(&format!("  ·  {duration}"));
                                            }
                                            let response = ui
                                                .selectable_label(false, text)
                                                .on_hover_text("Double-click to play");
                                            if response.double_clicked() {
                                                add = Some((
                                                    vec![crate::quality::entry(
                                                        url, track, variants,
                                                    )],
                                                    true,
                                                ));
                                            }
                                        }
                                    }
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            let enabled = !tracks.is_empty();
                            if ui
                                .add_enabled(
                                    enabled,
                                    egui::Button::new(format!("Play {} tracks", tracks.len())),
                                )
                                .clicked()
                            {
                                add = Some((tracks.clone(), true));
                            }
                            if ui
                                .add_enabled(enabled, egui::Button::new("Add to playlist"))
                                .clicked()
                            {
                                add = Some((tracks, false));
                            }
                        });
                    }
                }
                if let Some((id, title)) = go {
                    window.open(id, title, ctx);
                }
            });
        if toggle_sidebar {
            if self.library.jellyfin.is_some() && !self.library.jellyfin_hidden {
                self.hide_jellyfin();
            } else {
                self.restore_jellyfin(ctx);
                open = false;
            }
        }
        if let Some((paths, play)) = add {
            if play
                && self.library.jellyfin == Some(self.library.selected)
                && let Some(path) = paths.first()
                && let Some(id) = self.library.playlists[self.library.selected]
                    .tracks
                    .iter()
                    .position(|p| stream::url(p) == stream::url(path))
                    .and_then(|i| self.library.track_id((self.library.selected, i)))
            {
                self.start(id, ctx);
                return;
            }
            self.play_first_import |= play;
            self.import(paths, ctx);
        }
        if !open {
            self.dialogs.jellyfin.close();
            self.media_servers = None;
        }
    }
}
