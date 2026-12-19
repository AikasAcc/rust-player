//! Experimental Windows companion for the official browser player.
//! Spotify owns login, protected playback and queue. No page or cookie access.
use eframe::egui;
use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};
use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Result,
};

#[derive(Clone, Default, PartialEq, Debug)]
struct Song {
    title: String,
    artist: String,
    album: String,
}
#[derive(Clone, PartialEq)]
struct State {
    song: Song,
    playing: bool,
}
enum Action {
    Select(u64, usize),
    Prev,
    Toggle,
    Next,
}
enum Event {
    Choices(u64, Vec<String>),
    Now(State),
    Error(&'static str),
}
struct Worker {
    tx: SyncSender<Action>,
    rx: Receiver<Event>,
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: constructed once on the same thread after successful initialization.
        unsafe { RoUninitialize() }
    }
}
fn manager() -> Result<(Apartment, Manager)> {
    // SAFETY: dedicated worker with no other apartment initialization.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let apartment = Apartment;
    Ok((apartment, Manager::RequestAsync()?.get()?))
}
fn read(s: &Session) -> Result<State> {
    let p = s.TryGetMediaPropertiesAsync()?.get()?;
    Ok(State {
        song: Song {
            title: p.Title()?.to_string(),
            artist: p.Artist()?.to_string(),
            album: p.AlbumTitle()?.to_string(),
        },
        playing: s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing,
    })
}

fn discover(manager: &Manager, playing_only: bool) -> Result<Vec<(Session, String)>> {
    let sessions = manager.GetSessions()?;
    let mut choices = vec![];
    for i in 0..sessions.Size()?.min(32) {
        let Ok(s) = sessions.GetAt(i) else { continue };
        let Ok(source) = s.SourceAppUserModelId() else {
            continue;
        };
        let source = source.to_string();
        if source.to_lowercase().contains("rust-player") {
            continue;
        }
        if playing_only
            && !s
                .GetPlaybackInfo()
                .and_then(|p| p.PlaybackStatus())
                .is_ok_and(|status| status == Status::Playing)
        {
            continue;
        }
        let Ok(state) = read(&s) else { continue };
        if state.song.title.is_empty() {
            continue;
        }
        let label = if ad(&state.song) {
            "Advertisement".to_owned()
        } else if state.song.artist.is_empty() {
            state.song.title
        } else {
            format!("{} · {}", state.song.title, state.song.artist)
        };
        choices.push((s, format!("{label}  ({source})")));
    }
    Ok(choices)
}
fn run(rx: Receiver<Action>, send: impl Fn(Event) -> bool, watch: bool) -> Result<()> {
    let (_apartment, manager) = manager()?;
    let started = std::time::Instant::now();
    let mut generation = 0u64;
    let mut previous = Vec::new();
    let s = loop {
        if watch && started.elapsed() > Duration::from_secs(180) {
            send(Event::Error(
                "No song selected. Start a song in Spotify and click Find playback.",
            ));
            return Ok(());
        }
        let found = discover(&manager, watch)?;
        let names = found
            .iter()
            .map(|(_, label)| label.clone())
            .collect::<Vec<_>>();
        if !watch || names != previous {
            generation += 1;
            previous = names;
            if !send(Event::Choices(generation, previous.clone()))
                || (!watch && previous.is_empty())
            {
                return Ok(());
            }
        }
        let action = if watch {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(action) => action,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        } else {
            let Ok(a) = rx.recv() else { return Ok(()) };
            a
        };
        if let Action::Select(version, i) = action {
            if version != generation {
                continue;
            }
            if let Some((s, _)) = found.into_iter().nth(i) {
                break s;
            }
        }
    };
    let mut last = None;
    loop {
        let now = read(&s)?;
        if last.as_ref() != Some(&now) {
            if !send(Event::Now(now.clone())) {
                return Ok(());
            }
            last = Some(now);
        }
        let action = match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(a) => a,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(_) => {
                let all = manager.GetSessions()?;
                if !(0..all.Size()?).any(|n| all.GetAt(n).is_ok_and(|v| v == s)) {
                    break;
                }
                continue;
            }
        };
        let request = match action {
            Action::Prev => s.TrySkipPreviousAsync(),
            Action::Next => s.TrySkipNextAsync(),
            Action::Toggle => s.TryTogglePlayPauseAsync(),
            Action::Select(..) => continue,
        };
        if !request.and_then(|r| r.get()).unwrap_or(false) {
            send(Event::Error(
                "Playback command unavailable in this session.",
            ));
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Web {
    pub open_requested: bool,
    pub save_recent: bool,

    worker: Option<Worker>,
    choices: Vec<String>,
    generation: u64,
    watching: bool,
    current: Option<State>,
    history: VecDeque<Song>,
    message: String,
}
fn ad(song: &Song) -> bool {
    let label = |s: &str| {
        matches!(
            s.trim().to_lowercase().as_str(),
            "advertisement"
                | "werbung"
                | "spotify ad"
                | "spotify advertisement"
                | "werbeanzeige"
                | "youtube ad"
                | "soundcloud ad"
                | "audio ad"
                | "commercial break"
                | "publicité"
        )
    };
    label(&song.title) || label(&song.artist)
}
impl Web {
    fn scan(&mut self, ctx: &egui::Context, watch: bool) {
        self.disconnect();
        self.watching = watch;
        self.message = if watch {
            "Start a song. Leave the tab open and select your song here."
        } else {
            "Looking for Windows media sessions..."
        }
        .into();
        let (tx, rx) = mpsc::sync_channel(2);
        let (out, events) = mpsc::sync_channel(4);
        self.worker = Some(Worker { tx, rx: events });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let post = |e| {
                let ok = out.send(e).is_ok();
                if ok {
                    ctx.request_repaint();
                }
                ok
            };
            if run(rx, post, watch).is_err() {
                post(Event::Error(
                    "Windows media session unavailable. Start a track and try again.",
                ));
            }
            ctx.request_repaint();
        });
    }
    fn disconnect(&mut self) {
        self.watching = false;
        self.worker = None;
        self.choices.clear();
        self.current = None;
        self.message.clear();
    }
    fn send(&mut self, a: Action) {
        if let Some(worker) = &self.worker
            && worker.tx.try_send(a).is_ok()
        {
            self.message.clear();
        }
    }
    fn update(&mut self, mut state: State) {
        if ad(&state.song) {
            state.song = Song {
                title: "Advertisement".into(),
                ..Default::default()
            };
            self.current = Some(state);
            return;
        }
        if state.playing
            && !state.song.title.is_empty()
            && self.history.front() != Some(&state.song)
        {
            self.history.push_front(state.song.clone());
            self.history.truncate(200);
        }
        self.current = Some(state);
    }
    pub(super) fn poll(&mut self) {
        while let Some(w) = &self.worker {
            match w.rx.try_recv() {
                Ok(Event::Choices(version, v)) => {
                    self.generation = version;
                    self.choices = v;
                    self.message = if self.choices.is_empty() && self.watching {
                        "Waiting for playback. Start a song and leave the browser tab open."
                    } else if self.choices.is_empty() {
                        "No media found. Start a song, then retry."
                    } else {
                        "Choose the song playing in your browser."
                    }
                    .into();
                }
                Ok(Event::Now(state)) => {
                    self.watching = false;
                    self.choices.clear();
                    self.update(state);
                }
                Ok(Event::Error(msg)) => self.message = msg.into(),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.watching = false;
                    self.worker = None;
                    self.current = None;
                    self.choices.clear();
                    if self.message.is_empty() {
                        self.message = "Session ended. Find playback to reconnect.".into();
                    }
                }
            }
        }
    }
    pub(crate) fn track(&self) -> Option<(&str, &str, bool)> {
        self.current
            .as_ref()
            .map(|s| (s.song.title.as_str(), s.song.artist.as_str(), s.playing))
    }
    pub(crate) fn transport(&mut self, direction: i8) {
        self.send(match direction {
            -1 => Action::Prev,
            1 => Action::Next,
            _ => Action::Toggle,
        })
    }
    pub(super) fn recent(&self) -> super::native::Snapshot {
        super::native::Snapshot {
            source_id: String::new(),
            source_ids: vec![],
            name: "Recently played".into(),
            songs: self
                .history
                .iter()
                .map(|song| crate::stream::MediaTrack {
                    title: song.title.clone(),
                    artist: song.artist.clone(),
                    album: song.album.clone(),
                    number: None,
                    duration: None,
                })
                .collect(),
        }
    }
    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (name, cmd) in [
                ("Previous", Action::Prev),
                (
                    if self.current.as_ref().is_some_and(|s| s.playing) {
                        "Pause"
                    } else {
                        "Play"
                    },
                    Action::Toggle,
                ),
                ("Next", Action::Next),
            ] {
                if ui.button(name).clicked() {
                    self.send(cmd)
                }
            }
            if ui
                .button("Disconnect")
                .on_hover_text("Release controls. Chrome continues playing.")
                .clicked()
            {
                self.disconnect();
            }
        });
    }
    pub(super) fn panel(&mut self, ui: &mut egui::Ui, service: super::Service) -> bool {
        let mut import = false;
        ui.add_space(10.);
        let (name, _, url) = service.details();
        ui.heading(name);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Open Web Player").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_owned()));
            }
            if ui
                .button("Find playback")
                .on_hover_text("List active Windows media sessions so you can select the right tab")
                .clicked()
            {
                self.scan(ui.ctx(), false);
            }
            if self.worker.is_some() && self.current.is_none() && ui.button("Cancel").clicked() {
                self.disconnect();
            }
            import = ui.button("Import playlists...").clicked();
        });
        if self.worker.is_none() {
            ui.weak("Sign in using your default browser. Start a song, minimize the browser and select Find playback.");
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        let mut select = None;
        egui::ScrollArea::vertical()
            .id_salt("web_choices")
            .max_height(122.)
            .show(ui, |ui| {
                for (i, name) in self.choices.iter().enumerate() {
                    if ui
                        .add(egui::Button::new(name).truncate())
                        .on_hover_text(name)
                        .clicked()
                    {
                        select = Some(i)
                    }
                }
            });
        if let Some(i) = select {
            self.send(Action::Select(self.generation, i));
            self.choices.clear();
        }
        if let Some(now) = &self.current {
            ui.separator();
            ui.strong(&now.song.title);
            ui.weak(&now.song.artist);
            self.controls(ui);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Recently played");
            if !self.history.is_empty()
                && ui
                    .small_button("Save as playlist")
                    .on_hover_text("Match recent songs against local and Jellyfin copies")
                    .clicked()
            {
                self.save_recent = true;
            }
            if ui.small_button("Clear").clicked() {
                self.history.clear();
            }
        });
        ui.weak("This session only. Import a playlist export for full playlists.");
        let row = ui.text_style_height(&egui::TextStyle::Body).max(22.);
        egui::ScrollArea::vertical().show_rows(ui, row, self.history.len(), |ui, range| {
            let w = (ui.available_width() - ui.spacing().item_spacing.x * 2.).max(0.);
            for i in range {
                let song = &self.history[i];
                ui.horizontal(|ui| {
                    for (field, width) in [
                        (&song.title, 0.44),
                        (&song.artist, 0.3),
                        (&song.album, 0.26),
                    ] {
                        ui.add_sized([w * width, row], egui::Label::new(field).truncate())
                            .on_hover_text(field);
                    }
                });
            }
        });
        import
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn web_playback_requires_confirmation() {
        let mut web = Web::default();
        let (tx, commands) = mpsc::sync_channel(2);
        let (post, rx) = mpsc::sync_channel(4);
        web.worker = Some(Worker { tx, rx });
        post.send(Event::Choices(4, vec!["Song".into()])).unwrap();
        web.poll();
        assert!(web.current.is_none());
        assert!(commands.try_recv().is_err());
        web.send(Action::Select(web.generation, 0));
        assert!(matches!(commands.recv().unwrap(), Action::Select(4, 0)));
        post.send(Event::Now(State {
            playing: true,
            song: Song::default(),
        }))
        .unwrap();
        web.poll();
        assert!(web.current.is_some());
        web.disconnect();
        assert!(web.current.is_none());
    }

    #[test]
    fn ad_labels_are_normalized_and_never_saved() {
        let mut web = Web::default();
        for title in ["Werbung", "Spotify Ad", "ADVERTISEMENT"] {
            web.update(State {
                song: Song {
                    title: title.into(),
                    ..Default::default()
                },
                playing: true,
            });
            assert_eq!(web.track().unwrap().0, "Advertisement");
        }
        assert!(web.history.is_empty());
        assert!(!ad(&Song {
            title: "No Advertisement Here".into(),
            ..Default::default()
        }));
    }
    #[test]
    fn history_only_records_playing_changes_and_is_bounded() {
        let mut web = Web::default();
        for n in 0..230 {
            let mut state = State {
                song: Song {
                    title: n.to_string(),
                    ..Default::default()
                },
                playing: true,
            };
            web.update(state.clone());
            state.playing = false;
            web.update(state.clone());
            state.playing = true;
            web.update(state);
        }
        assert_eq!(web.history.len(), 200);
        assert_eq!(web.recent().songs[0].title, "229");
        assert_eq!(web.history.back().unwrap().title, "30");
        web.disconnect();
        assert!(web.current.is_none());
    }
    #[test]
    #[ignore = "requires an interactive Windows session"]
    fn windows_session_smoke() {
        let (_guard, manager) = manager().unwrap();
        manager.GetSessions().unwrap().Size().unwrap();
    }
}
