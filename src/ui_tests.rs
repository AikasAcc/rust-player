//! Headless UI tests: the whole player runs inside `egui_kittest`, without a
//! window. Tests find controls by their visible name (through AccessKit),
//! click them and check what the player did. The listener's desktop, mouse,
//! library and Credential Manager are never touched: each player starts in
//! its own temporary folder, and Credential Manager is switched off.

use crate::*;
use egui_kittest::{Harness, kittest::Queryable};

pub(crate) struct TestPlayer {
    _folder: tempfile::TempDir,
    pub harness: Harness<'static, Option<Player>>,
}

impl TestPlayer {
    /// A fresh player with an empty library, past the first-run setup.
    pub fn new() -> Self {
        Self::with_library(|_| {})
    }

    /// A fresh player whose library is prepared by `prepare` first.
    pub fn with_library(prepare: impl FnOnce(&mut Library)) -> Self {
        Self::at_scale(1., prepare)
    }

    fn at_scale(scale: f32, prepare: impl FnOnce(&mut Library)) -> Self {
        Self::with_timing(scale, prepare, 0.25)
    }
    pub(crate) fn with_timing(
        scale: f32,
        prepare: impl FnOnce(&mut Library),
        step_dt: f32,
    ) -> Self {
        credentials::sandbox();
        let folder = tempfile::tempdir().expect("temporary folder");
        let mut library = Library::default();
        library.audio_setup_done = true;
        library.check_for_updates = false;
        prepare(&mut library);
        std::fs::write(
            folder.path().join("library.json"),
            serde_json::to_vec(&library).expect("library as JSON"),
        )
        .expect("write library");
        let mut harness = Harness::builder()
            .with_step_dt(step_dt)
            .with_pixels_per_point(scale)
            .with_size(egui::vec2(1120.0, 680.0))
            .build_ui_state(
                |root, player: &mut Option<Player>| {
                    if let Some(player) = player {
                        player.frame(root);
                    }
                },
                None,
            );
        // The same start-up as `main`, on the harness's own context, so
        // textures and repaints belong to it.
        let ctx = harness.ctx.clone();
        let player = Player::open(&ctx, folder.path(), None);
        apply_ui_chrome(&ctx, player.library.theme);
        ctx.set_fonts(fonts::defaults());
        *harness.state_mut() = Some(player);
        let mut test = Self {
            _folder: folder,
            harness,
        };
        test.settle();
        test
    }

    /// Runs frames until the player is idle. Spinners and timers may keep
    /// asking for repaints, so this stops after a fixed number of frames.
    pub fn settle(&mut self) {
        self.harness.run_steps(6);
    }

    pub fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    /// Opens the drop-down list next to the text `label`.
    pub fn open_combo(&mut self, label: &str) {
        self.harness
            .get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
            .click();
        self.settle();
    }

    /// Focuses the text field named `label` and types `text` into it.
    pub fn type_into(&mut self, label: &str, text: &str) {
        let role = egui::accesskit::Role::TextInput;
        self.harness.get_by_role_and_label(role, label).focus();
        self.harness.step();
        self.harness
            .get_by_role_and_label(role, label)
            .type_text(text);
        self.settle();
    }

    pub fn has(&self, label: &str) -> bool {
        self.harness.query_by_label(label).is_some()
    }

    pub fn has_text(&self, part: &str) -> bool {
        self.harness.query_by_label_contains(part).is_some()
    }

    /// Runs frames until `done` holds; background work gets real time.
    pub fn wait_for(&mut self, what: &str, mut done: impl FnMut(&mut Player) -> bool) {
        let start = Instant::now();
        // The status line clears itself after a while; keep what it said.
        let mut said = Vec::<String>::new();
        while !done(self.player()) {
            let status = &self.player().status;
            if !status.is_empty() && said.last() != Some(status) {
                said.push(status.clone());
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "timed out waiting for {what}; status messages: {said:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
            self.harness.step();
        }
        self.settle();
    }

    /// Imports `paths` into the open playlist and plays the first one.
    pub fn play(&mut self, paths: Vec<PathBuf>) {
        let ctx = self.harness.ctx.clone();
        let player = self.player();
        player.play_first_import = true;
        player.import(paths, &ctx);
        self.wait_for("playback to start", |player| player.playing.is_some());
    }

    /// Like eframe on an invisible window, run App::logic without App::ui.
    pub(crate) fn logic_only(&mut self, minimized: bool, occluded: bool) {
        let ctx = self.harness.ctx.clone();
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.minimized = Some(minimized);
        viewport.occluded = Some(occluded);
        let mut frame = eframe::Frame::_new_kittest();
        let _ = ctx.run_ui(input, |ui| {
            eframe::App::logic(self.player(), ui.ctx(), &mut frame)
        });
    }

    pub fn player(&mut self) -> &mut Player {
        self.harness.state_mut().as_mut().expect("player started")
    }
}

#[test]
fn history_shares_unchanged_rows_but_restores_exact_paths_and_tags() {
    let mut test = TestPlayer::new();
    let player = test.player();
    player.library.playlists[0].tracks = vec!["one.wav".into(), "two.wav".into(), "two.wav".into()];
    player.library.rebuild_locations();
    let ids = player.library.playlists[0].ids.clone();
    let tracks = ["A", "B", "C"].map(|s| TrackInfo {
        title: s.into(),
        ..Default::default()
    });
    player.views.insert(
        0,
        PlaylistView::build(tracks.into(), library::Sort::Added, false),
    );
    player.edit_track((0, 0), TrackEdit::Move(1));
    player.library.playlists[0].tracks[2] = "TWO.wav".into();
    player.views.get_mut(&0).unwrap().tracks[2].title = "updated".into();
    player.remove_tracks(0, &[2]);
    let (a, b) = (&player.undo[0], &player.undo[1]);
    assert!(std::sync::Arc::ptr_eq(&a.tracks[0], &b.tracks[1]));
    assert!(std::sync::Arc::ptr_eq(&a.metadata[0], &b.metadata[1]));
    assert!(!std::sync::Arc::ptr_eq(&a.metadata[2], &b.metadata[2]));
    player.undo_edit();
    assert_eq!(player.library.playlists[0].tracks[2].as_os_str(), "TWO.wav");
    assert_eq!(player.views[&0].tracks[2].title, "updated");
    player.undo_edit();
    assert_eq!(player.library.playlists[0].ids, ids);
    assert_eq!(player.library.playlists[0].tracks[2].as_os_str(), "two.wav");
    assert_eq!(player.views[&0].tracks[2].title, "C");
    player.redo_edit();
    player.redo_edit();
    assert_eq!(player.library.playlists[0].ids, [ids[1], ids[0]]);
}

#[test]
fn starts_without_a_window_and_shows_the_main_controls() {
    let test = TestPlayer::new();
    assert!(test.has("Settings"));
    assert!(test.has("Tools"));
}

#[cfg(target_os = "linux")]
#[test]
fn alsa_uses_shared_pcm_without_rewriting_portable_windows_settings() {
    for mode in [audio::OutputMode::Exclusive, audio::OutputMode::Asio] {
        let mut test = TestPlayer::with_library(|library| {
            library.audio_output.mode = mode;
            library.audio_output.dop = true;
            library.audio_output.software_gain = false;
        });
        test.click("Settings");
        test.click("Audio");
        assert!(test.has_text("Audio backend · ALSA"));
        assert!(!test.has_text("WASAPI"));
        assert!(!test.has_text("Apply bit-perfect preset"));
        assert!(!test.has_text("Send DSD as DoP"));
        assert!(test.player().software_volume_available());
        let request = test.player().output_request();
        assert_eq!(request.options.mode, audio::OutputMode::Shared);
        assert!(!request.options.dop_possible());
        assert_eq!(test.player().library.audio_output.mode, mode);
        test.open_combo("ReplayGain");
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn dop_setting_appears_only_for_exclusive_output_and_explains_when_it_pauses() {
    let mut test = TestPlayer::new();
    test.click("Settings");
    test.click("Audio");
    assert!(test.has_text("Output mode"));
    assert!(!test.has_text("Send DSD as DoP"));

    test.open_combo("Output mode");
    test.click("WASAPI Exclusive");
    assert_eq!(
        test.player().library.audio_output.mode,
        audio::OutputMode::Exclusive
    );
    assert!(test.has_text("Send DSD as DoP"));
    assert!(!test.player().library.audio_output.dop, "DoP starts off");

    test.click("Send DSD as DoP (for DACs that support it)");
    assert!(test.player().library.audio_output.dop);

    let fades = test.player().library.audio_output.transition_fades;
    let gain = test.player().library.audio_output.software_gain;
    assert_eq!(
        test.has_text("DoP is paused"),
        fades || gain,
        "the hint shows exactly when fades or software volume block DoP"
    );
    if fades {
        test.click("Fade out on pause, seek, and stop");
    }
    if gain {
        test.click("Enable software volume in Exclusive");
    }
    assert!(!test.has_text("DoP is paused"));
    test.click("Enable software volume in Exclusive");
    assert!(test.has_text("DoP is paused"));
}

/// Tests that play audio share the pretend output device.
static AUDIO: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Also forgets what the previous test played, so a test only sees its own
/// recording.
pub(crate) fn audio_lock() -> std::sync::MutexGuard<'static, ()> {
    let guard = AUDIO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *last_recording() = None;
    guard
}

fn last_recording()
-> std::sync::MutexGuard<'static, Option<std::sync::Arc<audio::capture::Recording>>> {
    audio::capture::DEVICE
        .last
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn recording() -> std::sync::Arc<audio::capture::Recording> {
    last_recording().clone().expect("something was played")
}

/// Waits until the test device has received `count` words. `playing` is set
/// before the decoder thread opens the device, so the device may not exist yet.
fn wait_for_words(test: &mut TestPlayer, count: usize) -> Vec<u32> {
    test.wait_for("audio at the test device", |_| {
        last_recording()
            .clone()
            .is_some_and(|recording| recording.words.lock().unwrap().len() >= count)
    });
    recording().words.lock().unwrap().clone()
}

#[test]
fn dsd_uses_the_supported_signal_path_for_a_dop_capable_device() {
    let _audio = audio_lock();
    audio::capture::DEVICE
        .bit_perfect
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("dop.dsf");
    // About three seconds, so it still plays while the test looks.
    audio::dsd::tests::write_dsf(&file, 260, None);
    let mut test = TestPlayer::with_library(|library| {
        library.audio_output.mode = audio::OutputMode::Exclusive;
        library.audio_output.dop = true;
        library.audio_output.software_gain = false;
        library.audio_output.transition_fades = false;
    });
    test.play(vec![file]);
    let words = wait_for_words(&mut test, 8);
    let format = recording().format.lock().unwrap().clone().unwrap();
    if cfg!(target_os = "linux") {
        assert_eq!(format.mode, audio::OutputMode::Shared);
        assert!(format.direct.is_none());
        assert!(words.iter().all(|word| f32::from_bits(*word).abs() <= 1.0));
        test.click("Settings");
        test.click("Audio");
        assert!(test.has_text("PCM playback through ALSA"));
        return;
    }
    assert_eq!(format.rate, 176_400);
    assert_eq!(format.direct, Some(audio::decoder::SampleKind::Integer(24)));
    assert_eq!(
        &words[..4],
        &[0x0596_9600, 0x0596_9600, 0xFA96_9600, 0xFA96_9600]
    );
    test.click("Settings");
    test.click("Audio");
    assert!(test.has_text("Native DSD as DoP"), "signal path names DoP");
}

#[test]
fn dsd_falls_back_to_pcm_when_the_device_is_not_bit_perfect() {
    let _audio = audio_lock();
    audio::capture::DEVICE
        .bit_perfect
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("pcm.dsf");
    audio::dsd::tests::write_dsf(&file, 2, None);
    let mut test = TestPlayer::with_library(|library| {
        library.audio_output.mode = audio::OutputMode::Exclusive;
        library.audio_output.dop = true;
        library.audio_output.software_gain = false;
        library.audio_output.transition_fades = false;
    });
    test.play(vec![file]);
    let words = wait_for_words(&mut test, 8);
    let format = recording().format.lock().unwrap().clone().unwrap();
    assert_eq!(format.direct, None, "PCM, not DoP");
    assert!(
        words.iter().all(|&word| f32::from_bits(word).abs() <= 1.0),
        "the words are PCM floats, never DoP markers"
    );
    if cfg!(target_os = "linux") {
        // Linux decodes to PCM from the start, without a failed DoP attempt.
        assert_eq!(format.mode, audio::OutputMode::Shared);
        return;
    }
    assert!(
        test.player().status.contains("converted to PCM"),
        "the listener is told why: {:?}",
        test.player().status
    );
}

#[test]
fn media_servers_window_finds_browses_and_plays_a_server() {
    let _audio = audio_lock();
    let location = test_servers::media_server(
        "Test NAS",
        vec![
            ("First Song", test_servers::wav(3.0)),
            ("Second Song", test_servers::wav(3.0)),
        ],
    );
    *upnp::TEST_LOCATIONS.lock().unwrap() = vec![location];
    let mut test = TestPlayer::new();
    test.click("Add…");
    test.click("Media servers…");
    test.click("Local network");
    // A single server opens at its top folder by itself.
    test.wait_for("the server's top folder", |player| {
        player
            .media_servers
            .as_ref()
            .is_some_and(|window| window.listing_ready())
    });
    assert!(test.has("Test NAS"));
    test.click("▸ Albums  (2)");
    test.wait_for("the album folder", |player| {
        player
            .media_servers
            .as_ref()
            .is_some_and(|window| window.listing_ready())
    });
    assert!(test.has_text("First Song — Test Band"));
    assert!(test.has_text("Second Song — Test Band"));
    test.click("Play 2 tracks");
    test.wait_for("playback from the server", |player| {
        player.playing.is_some()
    });
    let words = wait_for_words(&mut test, 1_000);
    assert!(words.iter().any(|&word| f32::from_bits(word) != 0.0));
    let library = &test.player().library;
    assert_eq!(
        library.playlists[library.selected].tracks.len(),
        2,
        "both tracks are in the playlist"
    );
}

#[test]
fn a_radio_stream_added_by_address_plays_and_shows_its_song() {
    let _audio = audio_lock();
    let address = stream::tests::icy_server(4096);
    let address = address.split_once('#').unwrap().0.to_owned();
    let mut test = TestPlayer::new();
    test.click("Add…");
    test.click("Stream or radio address");
    test.type_into(
        "Address of an internet radio station or audio stream",
        &address,
    );
    test.click("Add and play");
    test.wait_for("the stream to play", |player| player.playing.is_some());
    let words = wait_for_words(&mut test, 1_000);
    assert!(words.iter().any(|&word| f32::from_bits(word) != 0.0));
    test.wait_for("the song title", |player| {
        player
            .stream_title
            .as_deref()
            .is_some_and(|title| title.contains("Some Song"))
    });
    assert!(test.has_text("Some Song"), "the song is shown");
}

#[test]
fn rips_a_cd_with_musicbrainz_names_and_accuraterip_checks() {
    use cd::{Toc, TocTrack};
    let toc = Toc {
        tracks: vec![
            TocTrack {
                number: 1,
                start: 0,
                audio: true,
            },
            TocTrack {
                number: 2,
                start: 300,
                audio: true,
            },
        ],
        leadout: 600,
    };
    // What a correct rip of the pretend disc checks out to.
    let crcs: Vec<u32> = [1u8, 2]
        .iter()
        .map(|&number| {
            let mut drive = cd::test_drive::Drive(toc.clone());
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let ripped = cd::rip_track(
                &mut drive,
                &toc,
                number,
                0,
                number == 1,
                number == 2,
                &mut std::io::sink(),
                &cancel,
                |_| {},
            )
            .unwrap();
            ripped.crc.v1
        })
        .collect();
    let mut answer = vec![2u8];
    answer.extend_from_slice(&[0; 12]);
    for crc in &crcs {
        answer.push(7);
        answer.extend_from_slice(&crc.to_le_bytes());
        answer.extend_from_slice(&[0; 4]);
    }
    test_servers::answer_web(&toc.accuraterip_url(), answer);
    test_servers::answer_web(
        "https://musicbrainz.org/ws/2/discid/",
        format!(
            r#"{{"releases": [{{
                "id": "rel-1", "title": "Pretend Album", "date": "2001",
                "artist-credit": [{{"name": "Pretend Band", "joinphrase": ""}}],
                "media": [{{"position": 1, "discs": [{{"id": "{}"}}], "tracks": [
                    {{"id": "t1", "position": 1, "title": "Opening", "recording": {{"id": "r1"}}}},
                    {{"id": "t2", "position": 2, "title": "Closing", "recording": {{"id": "r2"}}}}
                ]}}]
            }}]}}"#,
            toc.musicbrainz_id()
        ),
    );
    *cd::test_drive::DISC.lock().unwrap() = Some(toc);
    let music = tempfile::tempdir().unwrap();
    let destination = music.path().to_path_buf();
    let mut test = TestPlayer::with_library(|library| {
        library.converter.preset = "wav".into();
        library.converter.destination = Some(destination);
    });
    test.click("Tools");
    test.click("Rip audio CD…");
    test.wait_for("the MusicBrainz names", |player| {
        player
            .rip
            .as_ref()
            .is_some_and(|dialog| dialog.test_view().1 == "Pretend Album")
    });
    let titles: Vec<_> = test.player().rip.as_ref().unwrap().test_view().0;
    assert_eq!(titles[0].0, "Opening");
    assert_eq!(titles[1].0, "Closing");
    test.click("Rip 2 tracks");
    test.wait_for("the rip to finish", |player| {
        player
            .rip
            .as_ref()
            .is_some_and(|dialog| dialog.test_view().2.is_some())
    });
    let (rows, _, finished) = test.player().rip.as_ref().unwrap().test_view();
    for (title, result) in &rows {
        assert_eq!(
            result.as_deref(),
            Some("Accurate (confidence 7)"),
            "{title}; finished: {finished:?}"
        );
    }
    let saved: Vec<_> = walkdir::WalkDir::new(music.path())
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "wav"))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(saved.len(), 2, "two WAV files: {saved:?}");
    assert!(saved.iter().any(|name| name.contains("Opening")));
}

#[test]
fn looks_up_tags_on_discogs_and_writes_them_into_the_files() {
    test_servers::answer_web(
        "https://api.discogs.com/database/search",
        r#"{"results": [{"id": 77, "title": "Pretend Band - Shelf Life", "year": "2004",
            "country": "DE", "format": ["CD"], "label": ["Test Label"], "catno": "TL 1"}, {"id": 78, "title": "Pretend Band - Other edition"}]}"#,
    );
    test_servers::answer_web(
        "https://api.discogs.com/releases/77",
        r#"{"id": 77, "title": "Shelf Life", "year": 2004, "released": "2004-05-01",
            "artists": [{"name": "Pretend Band", "anv": "", "join": ""}],
            "genres": ["Rock"], "styles": [], "labels": [{"name": "Test Label", "catno": "TL 1"}],
            "tracklist": [
                {"position": "1", "type_": "track", "title": "Dust"},
                {"position": "2", "type_": "track", "title": "Rain"}
            ]}"#,
    );
    let folder = tempfile::tempdir().unwrap();
    // Untitled files that know only their track number, as many rips do.
    let files: Vec<PathBuf> = ["01 one.wav", "02 two.wav"]
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let path = folder.path().join(name);
            std::fs::write(&path, test_servers::wav(1.0)).unwrap();
            tagging::write_fields(
                &path,
                &[(lofty::tag::ItemKey::TrackNumber, (index + 1).to_string())],
            )
            .unwrap();
            path
        })
        .collect();
    let mut test = TestPlayer::new();
    let ctx = test.harness.ctx.clone();
    test.player().import(files.clone(), &ctx);
    // Import queues a second job that can insert album headers and move
    // both click targets. Wait for the final rows before selecting a range.
    test.wait_for("both indexed Discogs fixture tracks", |player| {
        player.tag_keys.poll();
        let list = player.library.selected;
        player.imports.is_empty()
            && player.tag_keys.loaded()
            && !player.indexing.contains_key(&list)
            && player
                .views
                .get(&list)
                .is_some_and(|view| view.tracks.len() == 2)
    });
    test.player().tag_keys.discogs = "test-token".into();
    test.harness.get_by_label_contains("01 one").click();
    test.settle();
    test.harness
        .get_by_label_contains("02 two")
        .click_modifiers(egui::Modifiers::SHIFT);
    test.settle();
    assert_eq!(test.player().track_selection.len(), 2);
    test.harness
        .get_by_label_contains("02 two")
        .click_secondary();
    test.settle();
    test.harness
        .get_by_label_contains("Look up tags online…")
        .click();
    test.settle();
    test.click("Discogs");
    test.wait_for("the Discogs search", |player| {
        player
            .musicbrainz
            .as_ref()
            .is_some_and(|dialog| dialog.test_hits() == Some(2))
    });
    assert!(
        !test
            .player()
            .musicbrainz
            .as_ref()
            .unwrap()
            .test_release_loaded()
    );
    test.harness.get_by_label_contains("Shelf Life").click();
    test.settle();
    test.wait_for("the Discogs release", |player| {
        player
            .musicbrainz
            .as_ref()
            .is_some_and(|dialog| dialog.test_release_loaded())
    });
    // The button appears once the release's tracks are matched to the files,
    // which may take a few more frames on a busy machine.
    let start = Instant::now();
    while test
        .harness
        .query_by_label("Write tags to 2 files")
        .is_none()
    {
        if start.elapsed() > Duration::from_secs(20) {
            use egui_kittest::kittest::NodeT;
            let buttons: Vec<String> = test
                .harness
                .query_all_by_role(egui::accesskit::Role::Button)
                .filter_map(|node| node.accesskit_node().label())
                .collect();
            let status = test.player().status.clone();
            panic!(
                "timed out waiting for the write button; buttons: {buttons:?}; status: {status:?}"
            );
        }
        std::thread::sleep(Duration::from_millis(10));
        test.harness.step();
    }
    test.click("Write tags to 2 files");
    test.wait_for("the tags to be written", |player| {
        player.musicbrainz.is_none() && player.tag_job.is_none()
    });
    let first = library::TrackInfo::read(&files[0]);
    let second = library::TrackInfo::read(&files[1]);
    assert_eq!(first.title, "Dust");
    assert_eq!(second.title, "Rain");
    assert_eq!(first.album, "Shelf Life");
    assert_eq!(first.artist, "Pretend Band");
}

#[test]
fn transport_buttons_and_search_work_on_a_playlist() {
    let _audio = audio_lock();
    let folder = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["alpha.wav", "beta.wav", "gamma.wav"]
        .iter()
        .map(|name| {
            let path = folder.path().join(name);
            std::fs::write(&path, test_servers::wav(3.0)).unwrap();
            path
        })
        .collect();
    let mut test = TestPlayer::new();
    let ctx = test.harness.ctx.clone();
    test.player().import(files, &ctx);
    test.wait_for("the import", |player| player.imports.is_empty());
    let playing_name = |player: &mut Player| {
        player.playing.as_ref().and_then(|playing| {
            player
                .library
                .track_path(playing.id)
                .and_then(|path| path.file_stem())
                .map(|stem| stem.to_string_lossy().into_owned())
        })
    };

    test.click("Play (Space)");
    test.wait_for("the first track", |player| {
        playing_name(player).as_deref() == Some("alpha")
    });
    wait_for_words(&mut test, 1_000);

    test.click("Pause (Space)");
    assert!(test.player().playing.as_ref().unwrap().sink.is_paused());
    test.click("Play (Space)");
    assert!(!test.player().playing.as_ref().unwrap().sink.is_paused());

    test.click("Next track (N)");
    test.wait_for("the second track", |player| {
        playing_name(player).as_deref() == Some("beta")
    });

    test.click("Stop (S)");
    test.wait_for("playback to stop", |player| player.playing.is_none());

    // Ctrl+F jumps to the search box; typing narrows the playlist.
    test.harness
        .key_press_modifiers(egui::Modifiers::CTRL, egui::Key::F);
    test.settle();
    test.harness.event(egui::Event::Text("gamma".into()));
    test.settle();
    assert_eq!(test.player().track_search, "gamma");
    // The search runs shortly after the last key press.
    test.wait_for("the search", |player| {
        player
            .search_results
            .as_ref()
            .is_some_and(|results| results.count == 1)
    });
    assert!(
        test.harness.query_by_label("gamma").is_some(),
        "the match stays"
    );
    assert!(
        test.harness.query_by_label("alpha").is_none(),
        "others are hidden"
    );
}

/// Tagged test songs: (file, title, artist, year), 1 s each.
fn tagged_songs(folder: &std::path::Path, songs: &[(&str, &str, &str, &str)]) -> Vec<PathBuf> {
    use lofty::tag::ItemKey;
    songs
        .iter()
        .map(|(file, title, artist, year)| {
            let path = folder.join(file);
            std::fs::write(&path, test_servers::wav(1.0)).unwrap();
            tagging::write_fields(
                &path,
                &[
                    (ItemKey::TrackTitle, (*title).into()),
                    (ItemKey::TrackArtist, (*artist).into()),
                    (ItemKey::RecordingDate, (*year).into()),
                ],
            )
            .unwrap();
            path
        })
        .collect()
}

#[test]
fn query_language_filters_and_sorts_search_and_smart_playlists() {
    let folder = tempfile::tempdir().unwrap();
    let files = tagged_songs(
        folder.path(),
        &[
            ("a.wav", "Help", "The Beatles", "1965"),
            ("b.wav", "Abbey Road Medley", "The Beatles", "1969"),
            ("c.wav", "Waterloo", "ABBA", "1974"),
            ("d.wav", "Twist and Shout", "The Beatles", "1963"),
        ],
    );
    let mut test = TestPlayer::new();
    let ctx = test.harness.ctx.clone();
    test.player().import(files.clone(), &ctx);
    test.wait_for("the import and its tags", |player| {
        let list = player.library.selected;
        player.imports.is_empty()
            && player
                .views
                .get(&list)
                .is_some_and(|view| view.tracks.len() == 4)
    });

    // A condition with brackets and SORT BY in the normal search box.
    test.harness
        .key_press_modifiers(egui::Modifiers::CTRL, egui::Key::F);
    test.settle();
    test.harness.event(egui::Event::Text(
        "artist HAS beatles AND (date AFTER 1964 OR title IS twist and shout) \
         SORT DESCENDING BY date"
            .into(),
    ));
    test.settle();
    test.wait_for("the search", |player| {
        player
            .search_results
            .as_ref()
            .is_some_and(|results| results.count == 3)
    });
    let titles = |player: &mut Player| -> Vec<String> {
        let results = player.search_results.as_ref().unwrap();
        let view = &player.views[&results.list];
        results
            .rows
            .iter()
            .filter_map(|row| match row {
                PlaylistRow::Track(index) => Some(view.tracks[*index].title.clone()),
                PlaylistRow::Album(_) => None,
            })
            .collect()
    };
    assert_eq!(
        titles(test.player()),
        ["Abbey Road Medley", "Help", "Twist and Shout"]
    );
    assert!(test.has_text("3 matching tracks"));
    assert!(!test.has_text("Waterloo"), "ABBA is filtered out");
    // The simple search still works as before.
    test.player().track_search = "waterloo".into();
    test.wait_for("the simple search", |player| {
        player
            .search_results
            .as_ref()
            .is_some_and(|results| results.count == 1 && results.query == "waterloo")
    });
    test.player().track_search.clear();
    test.settle();

    // A smart playlist from the sidebar, filled in the background.
    test.click("Smart");
    test.type_into("Playlist name", "Early Beatles");
    test.type_into(
        "Query",
        "artist IS the beatles AND date BEFORE 1966 SORT BY date",
    );
    test.click("Save");
    let smart = test.player().library.playlists.len() - 1;
    test.wait_for("the smart playlist", |player| {
        player.library.playlists[smart].tracks.len() == 2
    });
    let playlist = &test.player().library.playlists[smart];
    assert_eq!(playlist.name, "Early Beatles");
    assert_eq!(playlist.sort, Sort::Added, "SORT BY decides the order");
    let names: Vec<_> = playlist
        .tracks
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["d.wav", "a.wav"]);

    // It updates itself when the library changes.
    let more = tagged_songs(
        folder.path(),
        &[("e.wav", "Love Me Do", "The Beatles", "1962")],
    );
    let source = test
        .player()
        .library
        .playlists
        .iter()
        .position(|playlist| playlist.smart_query.is_none())
        .unwrap();
    test.player().library.selected = source;
    test.player().import(more, &ctx);
    test.wait_for("the smart playlist to update", |player| {
        player.library.playlists[smart].tracks.len() == 3
    });
    let first = &test.player().library.playlists[smart].tracks[0];
    assert!(first.ends_with("e.wav"), "1962 comes first");

    // Play statistics: a counted play moves a track into "played recently".
    test.player().library.selected = smart;
    test.player().dialogs.playlist_dialog = Some(PlaylistDialog::Smart {
        target: Some(smart),
        name: "Played lately".into(),
        query: "last_played DURING LAST 2 WEEKS".into(),
    });
    test.settle();
    test.click("Save");
    test.wait_for("the empty played-lately list", |player| {
        player.smart_refresh.job.is_none() && player.library.playlists[smart].tracks.is_empty()
    });
    std::sync::Arc::make_mut(&mut test.player().listening).record(
        files[2].clone(),
        "Waterloo",
        "ABBA",
    );
    test.player().smart_refresh.again = true;
    test.wait_for("the played track", |player| {
        player.library.playlists[smart].tracks == [files[2].clone()]
    });
}

#[test]
fn ratings_from_the_context_menu_reach_queries_and_optionally_the_tags() {
    let folder = tempfile::tempdir().unwrap();
    let files = tagged_songs(
        folder.path(),
        &[
            ("a.wav", "Yesterday", "The Beatles", "1965"),
            ("b.wav", "Waterloo", "ABBA", "1974"),
            ("c.wav", "Imagine", "John Lennon", "1971"),
        ],
    );
    let mut test = TestPlayer::new();
    let ctx = test.harness.ctx.clone();
    test.player().import(files.clone(), &ctx);
    test.wait_for("the import and its tags", |player| {
        let list = player.library.selected;
        player.imports.is_empty()
            && player
                .views
                .get(&list)
                .is_some_and(|view| view.tracks.len() == 3)
    });
    // The import notes the date added.
    assert!(test.player().listening.stats(&files[0]).added > 0);

    let rate = |test: &mut TestPlayer, title: &str, stars: &str| {
        test.harness.get_by_label_contains(title).click();
        test.settle();
        test.harness.get_by_label_contains(title).click_secondary();
        test.settle();
        // A submenu button's name ends with its arrow.
        test.harness.get_by_label_contains("Rating").click();
        test.settle();
        test.click(stars);
    };
    rate(&mut test, "Yesterday", "★★★★☆");
    assert_eq!(test.player().listening.stats(&files[0]).rating, Some(4));
    // Ratings stay out of the files unless that is switched on.
    assert_eq!(library::TrackInfo::read(&files[0]).rating, None);

    test.player().library.rating_tags = true;
    rate(&mut test, "Imagine", "★★☆☆☆");
    test.wait_for("the rating in the tag", |player| player.tag_job.is_none());
    assert_eq!(test.player().listening.stats(&files[2]).rating, Some(2));
    assert_eq!(library::TrackInfo::read(&files[2]).rating, Some(2));

    // Only the four-star track has more than three stars.
    test.harness
        .key_press_modifiers(egui::Modifiers::CTRL, egui::Key::F);
    test.settle();
    test.harness
        .event(egui::Event::Text("rating GREATER 3".into()));
    test.settle();
    test.wait_for("the rating search", |player| {
        player
            .search_results
            .as_ref()
            .is_some_and(|results| results.count == 1)
    });
}

#[test]
fn plugin_menu_entries_and_keys_change_tags_and_playlists_when_allowed() {
    let folder = tempfile::tempdir().unwrap();
    let files = tagged_songs(
        folder.path(),
        &[
            ("a.wav", "Yesterday", "The Beatles", "1965"),
            ("b.wav", "Waterloo", "ABBA", "1974"),
        ],
    );
    let script = folder.path().join("picker.rhai");
    std::fs::write(
        &script,
        r#"
        fn plugin_info() {
            #{ api: 2, menu: ["Mark as picked"], permissions: ["changes"],
               commands: [#{ name: "Count", key: "Ctrl+Alt+5" }] }
        }
        fn on_menu(item, tracks, playlist) {
            let changes = [];
            for track in tracks {
                changes.push(set_tag(track.path, "genre", "Picked"));
                changes.push(add_to_playlist("Picked", track.path));
            }
            #{ changes: changes }
        }
        fn on_command(name, tracks, playlist) {
            name + ": " + playlist.count + " tracks, " + tracks.len() + " selected"
        }
        "#,
    )
    .unwrap();
    let mut test = TestPlayer::with_library(|library| {
        library.plugins.push(plugins::PluginConfig {
            path: script.clone(),
            enabled: true,
            allow_changes: true,
        });
    });
    let ctx = test.harness.ctx.clone();
    test.player().import(files.clone(), &ctx);
    test.wait_for("the import and its tags", |player| {
        let list = player.library.selected;
        player.imports.is_empty()
            && player
                .views
                .get(&list)
                .is_some_and(|view| view.tracks.len() == 2)
    });

    test.harness.get_by_label_contains("Waterloo").click();
    test.settle();
    test.harness
        .get_by_label_contains("Waterloo")
        .click_secondary();
    test.settle();
    test.harness.get_by_label_contains("Plugins").click();
    test.settle();
    test.click("Mark as picked");
    test.wait_for("the plugin's changes", |player| {
        player.tag_job.is_none()
            && player.imports.is_empty()
            && player
                .library
                .playlists
                .iter()
                .any(|list| list.name == "Picked" && list.tracks.len() == 1)
    });
    assert_eq!(library::TrackInfo::read(&files[1]).genre, "Picked");
    assert_eq!(library::TrackInfo::read(&files[0]).genre, "");

    // The command's key works inside the window, on the selected track.
    // On Windows, Ctrl also sets egui's "command" modifier.
    let ctrl_alt = egui::Modifiers {
        alt: true,
        ctrl: true,
        command: true,
        ..egui::Modifiers::NONE
    };
    test.harness.key_press_modifiers(ctrl_alt, egui::Key::Num5);
    test.settle();
    assert_eq!(test.player().status, "picker: Count: 2 tracks, 1 selected");
}

#[test]
fn a_script_panel_draws_the_playing_track_and_its_clicks_control_playback() {
    use crate::dock::{Kind, Tab};
    let _audio = audio_lock();
    let folder = tempfile::tempdir().unwrap();
    let song = folder.path().join("song.wav");
    std::fs::write(&song, test_servers::wav(30.0)).unwrap();
    tagging::write_fields(
        &song,
        &[
            (lofty::tag::ItemKey::TrackTitle, "Waterloo".into()),
            (lofty::tag::ItemKey::TrackArtist, "ABBA".into()),
        ],
    )
    .unwrap();
    let script = folder.path().join("panel.rhai");
    std::fs::write(
        &script,
        r#"
        fn on_paint(width, height, now) {
            if now.track == () { return [text(8, 8, "Silence", #{ color: "weak" })]; }
            [
                cover(0, 0, 64, 64),
                text(72, 8, now.track.artist + " - " + now.track.title),
                text(72, 30, now.state + ", clicked " + if this.clicks == () { 0 } else { this.clicks }),
                rect(0, height - 4, width * now.position / now.length, 4, "accent"),
            ]
        }
        fn on_click(x, y, now) {
            this.clicks = if this.clicks == () { 1 } else { this.clicks + 1 };
            "play_pause"
        }
        "#,
    )
    .unwrap();
    let panel = script.clone();
    let mut test = TestPlayer::with_library(move |library| {
        let mut state = egui_dock::DockState::new(vec![Tab {
            script: Some(panel),
            ..Tab::new(Kind::Script, 0)
        }]);
        state.main_surface_mut().split_right(
            egui_dock::NodeIndex::root(),
            0.5,
            vec![Tab::new(Kind::Playlist, 0), Tab::new(Kind::Script, 1)],
        );
        library.dock = Some(state);
    });
    test.wait_for("the script to be read", |player| {
        !player.script_panels.loading(0)
    });
    assert!(test.has_text("Silence"));
    test.play(vec![song]);
    // Playback starts before the background metadata reader has delivered tags.
    test.wait_for("the script panel's artist and title", |player| {
        player
            .playing
            .as_ref()
            .is_some_and(|p| p.media.artist == "ABBA" && p.media.title == "Waterloo")
    });
    assert!(
        test.has_text("ABBA - Waterloo"),
        "the panel draws the track"
    );
    assert!(test.has_text("playing, clicked 0"));
    test.harness
        .get_by_label_contains("ABBA - Waterloo")
        .click();
    test.settle();
    assert!(
        test.player()
            .playing
            .as_ref()
            .is_some_and(|playing| playing.sink.is_paused()),
        "a click ran the script's play_pause"
    );
    assert!(test.has_text("paused, clicked 1"));
    // A new script panel asks for its script first.
    let tab = test
        .player()
        .library
        .dock
        .as_mut()
        .unwrap()
        .find_tab_from(|tab| tab.kind == Kind::Script && tab.id == 1)
        .unwrap();
    test.player()
        .library
        .dock
        .as_mut()
        .unwrap()
        .set_active_tab(tab)
        .unwrap();
    test.settle();
    assert!(test.has("Choose script…"));
}

/// Sends one HTTP request to the remote control and runs frames until the
/// answer is there, so the player can answer it.
fn remote_call(
    test: &mut TestPlayer,
    address: std::net::SocketAddr,
    request: String,
) -> (u16, String) {
    use std::io::{Read, Write};
    let client = std::thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    });
    let start = Instant::now();
    while !client.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(20), "no answer");
        test.harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = client.join().unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_owned())
}

#[test]
fn remote_control_plays_pauses_and_lists_tracks_over_http() {
    let _audio = audio_lock();
    let folder = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["one.wav", "two.wav"]
        .iter()
        .map(|name| {
            let path = folder.path().join(name);
            std::fs::write(&path, test_servers::wav(20.0)).unwrap();
            path
        })
        .collect();
    let mut test = TestPlayer::with_library(|library| {
        library.remote = remote::Settings {
            enabled: true,
            port: 0,
            local_network: false,
        };
    });
    test.wait_for("the remote control", |player| {
        matches!(
            player.remote.as_ref().map(remote::Server::status),
            Some(remote::Status::Running { .. })
        )
    });
    let Some(remote::Status::Running {
        address,
        token,
        unsaved,
        ..
    }) = test.player().remote.as_ref().map(remote::Server::status)
    else {
        unreachable!()
    };
    assert!(unsaved.is_some(), "Credential Manager is off in tests");
    test.play(files);
    let list = test.player().library.selected;
    let get = |path: &str| format!("GET {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n");
    let post = |path: &str, body: &str| {
        format!(
            "POST {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };

    let (status, body) = remote_call(&mut test, address, get("/api/state"));
    assert_eq!(status, 200, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["state"], "playing");
    assert_eq!(state["title"], "one");
    assert_eq!(state["playlist"], list);
    assert_eq!(state["index"], 0);

    let (status, _) = remote_call(&mut test, address, post("/api/toggle", ""));
    assert_eq!(status, 200);
    assert!(test.player().playing.as_ref().unwrap().sink.is_paused());

    let (status, _) = remote_call(
        &mut test,
        address,
        post("/api/volume", r#"{"volume": 0.25}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(test.player().library.volume, 0.25);

    let (status, body) = remote_call(
        &mut test,
        address,
        get(&format!("/api/playlists/{list}/tracks")),
    );
    assert_eq!(status, 200);
    let page: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(page["total"], 2);
    assert_eq!(page["tracks"][1]["title"], "two");

    let (status, _) = remote_call(
        &mut test,
        address,
        post(&format!("/api/playlists/{list}/tracks/1/play"), ""),
    );
    assert_eq!(status, 200);
    let second = test.player().library.track_id((list, 1)).unwrap();
    test.wait_for("the second track", |player| {
        player
            .playing
            .as_ref()
            .is_some_and(|playing| playing.id == second)
    });

    let (status, _) = remote_call(&mut test, address, post("/api/stop", ""));
    assert_eq!(status, 200);
    assert!(test.player().playing.is_none());

    let (status, _) = remote_call(&mut test, address, "GET /api/state HTTP/1.1\r\n\r\n".into());
    assert_eq!(status, 401);
}

#[test]
fn remote_control_is_off_until_turned_on() {
    let mut test = TestPlayer::new();
    assert!(!test.player().library.remote.enabled);
    test.click("Settings");
    test.click("Integrations");
    assert!(test.has_text("Allow remote control over HTTP"));
    assert!(test.player().remote.is_none());
}

/// Runs `work` on another thread while the player runs frames, so it can
/// answer what `work` asks it over the network.
fn while_running<T: Send + 'static>(
    test: &mut TestPlayer,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    let worker = std::thread::spawn(work);
    let start = Instant::now();
    while !worker.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(30), "no answer");
        test.harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    worker.join().unwrap()
}

#[test]
fn upnp_renderer_plays_what_another_device_sends_and_the_server_lists_it() {
    let _audio = audio_lock();
    let folder = tempfile::tempdir().unwrap();
    let local = folder.path().join("local song.wav");
    std::fs::write(&local, test_servers::wav(1.0)).unwrap();
    let wav = test_servers::wav(20.0);
    let sender = test_servers::serve(move |request, _| {
        if matches!(request.path.as_str(), "/sent.wav" | "/second.wav") {
            test_servers::Answer::File(wav.clone(), "audio/wav")
        } else {
            test_servers::Answer::Missing
        }
    });
    let mut test = TestPlayer::with_library(|library| {
        library.dlna = dlna::Settings {
            server: true,
            renderer: true,
            port: 0,
            ..dlna::Settings::default()
        };
    });
    let ctx = test.harness.ctx.clone();
    test.player().import(vec![local], &ctx);
    test.wait_for("the import and the devices", |player| {
        player.imports.is_empty()
            && matches!(
                player.dlna.as_ref().map(dlna::Server::status),
                Some(dlna::Status::Running { .. })
            )
    });
    assert!(
        !test.player().library.dlna.server_uuid.is_empty(),
        "made once and saved"
    );
    let Some(dlna::Status::Running { address, .. }) =
        test.player().dlna.as_ref().map(dlna::Server::status)
    else {
        unreachable!()
    };
    let base = format!("http://{address}");

    let avt = "urn:schemas-upnp-org:service:AVTransport:1";
    let (url, control) = (format!("{sender}/sent.wav"), base.clone());
    let metadata = "&lt;DIDL-Lite xmlns=&quot;urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/&quot; \
        xmlns:dc=&quot;http://purl.org/dc/elements/1.1/&quot;&gt;&lt;item id=&quot;1&quot;&gt;\
        &lt;dc:title&gt;Sent Song&lt;/dc:title&gt;&lt;/item&gt;&lt;/DIDL-Lite&gt;";
    while_running(&mut test, move || {
        dlna::tests::soap(
            &control,
            "/renderer/avt/control",
            avt,
            "SetAVTransportURI",
            &format!(
                "<InstanceID>0</InstanceID><CurrentURI>{url}</CurrentURI>\
                 <CurrentURIMetaData>{metadata}</CurrentURIMetaData>"
            ),
        );
        dlna::tests::soap(
            &control,
            "/renderer/avt/control",
            avt,
            "Play",
            "<InstanceID>0</InstanceID><Speed>1</Speed>",
        )
    });
    test.wait_for("the sent track", |player| player.playing.is_some());
    let list = test
        .player()
        .library
        .playlists
        .iter()
        .position(|playlist| playlist.name == dlna::RENDERER_PLAYLIST)
        .expect("the renderer's playlist");
    assert_eq!(test.player().library.playlists[list].tracks.len(), 1);
    assert_eq!(
        test.player().playing.as_ref().unwrap().media.title,
        "Sent Song"
    );

    let control = base.clone();
    let answer = while_running(&mut test, move || {
        dlna::tests::soap(
            &control,
            "/renderer/avt/control",
            avt,
            "GetTransportInfo",
            "<InstanceID>0</InstanceID>",
        )
    });
    assert!(answer.contains(">PLAYING<"), "{answer}");
    let control = base.clone();
    while_running(&mut test, move || {
        dlna::tests::soap(
            &control,
            "/renderer/rcs/control",
            "urn:schemas-upnp-org:service:RenderingControl:1",
            "SetVolume",
            "<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>30</DesiredVolume>",
        )
    });
    assert_eq!(test.player().library.volume, 0.3);

    // The media server offers local files, not the track another device sent.
    let location = format!("{base}/server/description.xml");
    let (top, tracks) = while_running(&mut test, move || {
        let server = upnp::servers_at(&[location]).remove(0);
        let top = upnp::browse(&server, "0").unwrap();
        let tracks = upnp::browse(&server, "pl-0").unwrap();
        (top, tracks)
    });
    assert!(top.len() >= 2, "{top:?}");
    assert!(
        matches!(&top[list], upnp::Entry::Folder { title, children: Some(0), .. } if title == dlna::RENDERER_PLAYLIST),
        "{top:?}"
    );
    assert!(
        matches!(&tracks[..], [upnp::Entry::Track { track, .. }] if track.title == "local song"),
        "{tracks:?}"
    );

    // The sender keeps the order: a sent track stops at its end instead of
    // moving on to the next entry of the renderer's playlist.
    let send = |test: &mut TestPlayer, path: &str, action: &'static str| {
        let (control, url) = (base.clone(), format!("{sender}{path}"));
        // The same address and details find the entry that is already there.
        let metadata = if path == "/sent.wav" { metadata } else { "" };
        while_running(test, move || {
            let arguments = match action {
                "SetAVTransportURI" => format!(
                    "<InstanceID>0</InstanceID><CurrentURI>{url}</CurrentURI>\
                     <CurrentURIMetaData>{metadata}</CurrentURIMetaData>"
                ),
                "Seek" => "<InstanceID>0</InstanceID><Unit>REL_TIME</Unit>\
                           <Target>0:00:19.700</Target>"
                    .into(),
                _ => "<InstanceID>0</InstanceID><Speed>1</Speed>".into(),
            };
            dlna::tests::soap(&control, "/renderer/avt/control", avt, action, &arguments)
        })
    };
    send(&mut test, "/second.wav", "SetAVTransportURI");
    test.wait_for("the second sent track", |player| {
        player.library.playlists[list].tracks.len() == 2
            && player.playing.is_some()
            && !player.opening()
    });
    // Start the entry the playlist's order puts first, so another follows.
    test.player().library.selected = list;
    test.player().request_index(list, &ctx);
    test.wait_for("the renderer's playlist view", |player| {
        player
            .views
            .get(&list)
            .is_some_and(|view| view.tracks.len() == 2)
    });
    // The renderer's playlist keeps the order the tracks came in.
    let first = {
        let player = test.player();
        assert_eq!(player.views[&list].order, [0, 1]);
        player.library.playlists[list].ids[0]
    };
    send(&mut test, "/sent.wav", "SetAVTransportURI");
    test.wait_for("the first entry with another after it", |player| {
        player
            .playing
            .as_ref()
            .is_some_and(|playing| playing.id == first)
            && !player.opening()
            && player.next_cursor().is_some()
    });
    send(&mut test, "", "Seek");
    test.wait_for("the end of the sent track", |player| {
        assert!(
            player
                .playing
                .as_ref()
                .is_none_or(|playing| playing.id == first)
                && !player.opening(),
            "moved on to another entry"
        );
        player.playing.is_none()
    });
    let answer = send(&mut test, "", "GetTransportInfo");
    assert!(answer.contains(">STOPPED<"), "{answer}");
}

#[test]
fn the_openhome_queue_is_the_renderer_playlist_on_both_sides() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let _audio = audio_lock();
    let wav = test_servers::wav(20.0);
    let sender = test_servers::serve(move |request, _| {
        if request.path.starts_with("/song") {
            test_servers::Answer::File(wav.clone(), "audio/wav")
        } else {
            test_servers::Answer::Missing
        }
    });
    let mut test = TestPlayer::with_library(|library| {
        library.dlna = dlna::Settings {
            renderer: true,
            openhome: true,
            port: 0,
            ..dlna::Settings::default()
        };
    });
    test.wait_for("the renderer", |player| {
        matches!(
            player.dlna.as_ref().map(dlna::Server::status),
            Some(dlna::Status::Running { .. })
        )
    });
    let Some(dlna::Status::Running { address, .. }) =
        test.player().dlna.as_ref().map(dlna::Server::status)
    else {
        unreachable!()
    };
    let base = format!("http://{address}");
    let call = |test: &mut TestPlayer, action: &'static str, arguments: String| {
        let control = base.clone();
        while_running(test, move || {
            dlna::tests::soap(
                &control,
                "/renderer/playlist/control",
                "urn:av-openhome-org:service:Playlist:1",
                action,
                &arguments,
            )
        })
    };
    let value = |answer: &str, name: &str| -> String {
        let start = answer.find(&format!("<{name}>")).expect(answer) + name.len() + 2;
        let end = answer[start..].find(&format!("</{name}>")).expect(answer);
        answer[start..start + end].to_owned()
    };
    let ids = |test: &mut TestPlayer| -> Vec<u32> {
        let answer = call(test, "IdArray", String::new());
        STANDARD
            .decode(value(&answer, "Array"))
            .unwrap()
            .chunks(4)
            .map(|bytes| u32::from_be_bytes(bytes.try_into().unwrap()))
            .collect()
    };

    let control = base.clone();
    let description = while_running(&mut test, move || {
        ureq::get(&format!("{control}/renderer/description.xml"))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap()
    });
    assert!(
        description.contains("<serviceId>urn:av-openhome-org:serviceId:Playlist</serviceId>")
            && description.contains("urn:av-openhome-org:service:Product:1"),
        "{description}"
    );

    // The phone adds tracks; the PC shows them in the same order.
    let insert = |test: &mut TestPlayer, after: u32, song: &str, title: &str| -> u32 {
        let metadata = dlna::escape(&format!(
            "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
             xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
             xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\"><item id=\"x\">\
             <dc:title>{title}</dc:title><upnp:albumArtURI>http://cover/{title}.jpg</upnp:albumArtURI>\
             </item></DIDL-Lite>"
        ));
        let answer = call(
            test,
            "Insert",
            format!(
                "<AfterId>{after}</AfterId><Uri>{sender}/{song}.wav</Uri><Metadata>{metadata}</Metadata>"
            ),
        );
        value(&answer, "NewId").parse().expect(&answer)
    };
    let first = insert(&mut test, 0, "song1", "First");
    let second = insert(&mut test, first, "song2", "Second");
    let zeroth = insert(&mut test, 0, "song0", "Zeroth");
    assert_eq!(ids(&mut test), [zeroth, first, second]);
    let list = test
        .player()
        .library
        .playlists
        .iter()
        .position(|playlist| playlist.name == dlna::RENDERER_PLAYLIST)
        .expect("the renderer's playlist");
    let titles = |player: &mut Player| -> Vec<String> {
        player.library.playlists[list]
            .tracks
            .iter()
            .map(|path| stream::media(path).unwrap().title)
            .collect()
    };
    assert_eq!(titles(test.player()), ["Zeroth", "First", "Second"]);
    // What the phone sent comes back, cover art included.
    let read = call(
        &mut test,
        "ReadList",
        format!("<IdList>{first} {second}</IdList>"),
    );
    assert!(
        read.contains("http://cover/First.jpg") && read.contains("http://cover/Second.jpg"),
        "{read}"
    );

    // Playing an entry, then the queue moves on by itself.
    call(&mut test, "SeekId", format!("<Value>{first}</Value>"));
    let entry = |player: &Player, index: usize| player.library.playlists[list].ids[index];
    test.wait_for("the first entry", |player| {
        player
            .playing
            .as_ref()
            .is_some_and(|playing| playing.id == entry(player, 1))
            && !player.opening()
    });
    let state = call(&mut test, "TransportState", String::new());
    assert!(state.contains("<Value>Playing</Value>"), "{state}");
    let id = call(&mut test, "Id", String::new());
    assert_eq!(value(&id, "Value"), first.to_string());
    call(&mut test, "SeekSecondAbsolute", "<Value>19</Value>".into());
    test.wait_for("the next entry", |player| {
        player
            .playing
            .as_ref()
            .is_some_and(|playing| playing.id == entry(player, 2))
            && !player.opening()
    });

    // Deleting the playing entry stops it.
    call(&mut test, "DeleteId", format!("<Value>{second}</Value>"));
    test.wait_for("the stop", |player| player.playing.is_none());
    assert_eq!(ids(&mut test), [zeroth, first]);

    // A change on the PC reaches the phone.
    let token = value(&call(&mut test, "IdArray", String::new()), "Token");
    test.player().remove_tracks(list, &[0]);
    let changed = call(
        &mut test,
        "IdArrayChanged",
        format!("<Token>{token}</Token>"),
    );
    assert!(changed.contains("<Value>true</Value>"), "{changed}");
    assert_eq!(ids(&mut test), [first]);

    call(&mut test, "DeleteAll", String::new());
    assert!(test.player().library.playlists[list].tracks.is_empty());
    assert!(ids(&mut test).is_empty());
}

#[test]
fn sleep_countdown_can_be_cancelled_without_changing_volume() {
    let mut test = TestPlayer::new();
    let volume = test.player().library.volume;
    test.click("Tools");
    test.click("Sleep timer…");
    test.click("15 min");
    test.click("Start timer");
    assert!(test.has_text("Sleep timer"));
    test.click("Cancel");
    assert_eq!(volume, test.player().library.volume);
    assert!(!test.has_text("Sleep timer"));
}

#[test]
fn duplicate_scan_on_empty_playlist_is_read_only() {
    let mut test = TestPlayer::new();
    let size = test.player().library.playlists.len();
    test.click("Tools");
    test.click("Find duplicates…");
    test.click("Scan");
    for _ in 0..50 {
        if test.has_text("0 groups") {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        test.settle();
    }
    assert!(test.has_text("0 groups"));
    assert_eq!(size, test.player().library.playlists.len());
}

#[test]
fn neutral_and_transparent_covers_keep_the_theme_accent() {
    for pixel in [[255, 255, 255, 255], [0, 0, 0, 255], [255, 0, 0, 0]] {
        assert_eq!(
            theme::sample_accent(&image::RgbaImage::from_pixel(32, 32, image::Rgba(pixel))),
            None
        );
    }
    assert_eq!(
        theme::sample_accent(&image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([32, 164, 76, 255])
        )),
        Some([32, 164, 76])
    );
}

#[test]
fn generate_cover_builds_a_persistent_grid_on_the_clicked_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let mut tracks = Vec::new();
    for i in 0..18u8 {
        let folder = dir.path().join(i.to_string());
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("track.wav");
        std::fs::write(&path, test_servers::wav(0.1)).unwrap();
        image::RgbImage::from_pixel(24, 16, image::Rgb([i * 10, 100, 80]))
            .save(folder.join("cover.png"))
            .unwrap();
        tracks.push(path);
    }
    let mut t = TestPlayer::with_library(|l| {
        let mut p = l.playlists[0].clone();
        p.name = "Grid mix".into();
        p.tracks = tracks;
        l.playlists.push(p);
        l.rebuild_locations();
    });
    let mut previous = None;
    for _ in 0..2 {
        t.harness.get_by_label("Grid mix").click_secondary();
        t.settle();
        t.click("Generate cover");
        t.wait_for("generated mosaic",|p| matches!(&p.library.playlists[1].cover,playlist_art::Choice::File(path) if Some(path)!=previous.as_ref()));
        assert_ne!(t.player().status, "Generating playlist cover…");
        let l = &t.player().library;
        assert_eq!(l.selected, 0);
        assert_eq!(l.playlists[0].cover, playlist_art::Choice::Auto);
        let playlist_art::Choice::File(path) = &l.playlists[1].cover else {
            panic!()
        };
        let grid = image::open(path).unwrap().to_rgb8();
        assert_eq!(grid.dimensions(), (512, 512));
        let colors: std::collections::HashSet<_> = (0..4)
            .map(|i| grid[(i % 2 * 256, i / 2 * 256)][0])
            .collect();
        assert_eq!(colors.len(), 4);
        previous = Some(path.clone());
    }
    t.harness.get_by_label("Grid mix").click_secondary();
    t.settle();
    t.click("Remove cover");
    assert_eq!(
        t.player().library.playlists[1].cover,
        playlist_art::Choice::Placeholder
    );
}

#[test]
fn playlist_cover_menu_targets_the_clicked_playlist() {
    let mut t = TestPlayer::with_library(|l| {
        let mut p = l.playlists[0].clone();
        p.name = "Other mix".into();
        l.playlists.push(p);
    });
    for (action, choice) in [
        ("Remove cover", playlist_art::Choice::Placeholder),
        ("Generate cover", playlist_art::Choice::Placeholder),
    ] {
        t.harness.get_by_label("Other mix").click_secondary();
        t.settle();
        t.click(action);
        let l = &t.player().library;
        assert_eq!(l.selected, 0);
        assert_eq!(l.playlists[0].cover, playlist_art::Choice::Auto);
        assert_eq!(l.playlists[1].cover, choice);
    }
}

#[test]
fn theme_scale_matrix() {
    for scale in [1., 1.25, 1.5, 2.] {
        let mut test = TestPlayer::at_scale(scale, |_| {});
        let mut themes = theme::Theme::PRESETS.to_vec();
        themes.push((
            "Large light",
            theme::Theme {
                font_scale_percent: 125,
                background: [248, 248, 248],
                surface: [235, 235, 235],
                text: [20, 20, 20],
                accent: [24, 68, 124],
                ..Default::default()
            },
        ));
        themes.push((
            "Large dark",
            theme::Theme {
                font_scale_percent: 125,
                accent: [170, 180, 244],
                ..Default::default()
            },
        ));
        for (name, theme) in themes {
            test.player().library.theme = theme;
            apply_ui_chrome(&test.harness.ctx, theme);
            for size in [[680., 420.], [1120., 680.], [1500., 900.]] {
                test.harness.set_size(size.into());
                test.settle();
                assert_eq!(test.harness.ctx.pixels_per_point(), scale);
                let mut last = 0.;
                let axis = test.harness.get_by_label("Play (Space)").rect().center().y;
                for label in [
                    "Stop (S)",
                    "Previous track (P)",
                    "Play (Space)",
                    "Next track (N)",
                    "Shuffle (Ctrl+S)",
                    "Show lyrics",
                    "Floating mini player",
                ] {
                    let r = test.harness.get_by_label(label).rect();
                    if !matches!(label, "Show lyrics" | "Floating mini player") {
                        assert!(
                            (r.center().y - axis).abs() <= 0.51,
                            "{name} {scale} {size:?} {label} {r:?} expected y={axis}"
                        );
                    }
                    assert!(
                        r.is_positive()
                            && r.left() >= last - 0.1
                            && r.right() <= size[0] * scale + 1.
                            && r.bottom() <= size[1] * scale + 1.,
                        "{name} {scale} {size:?} {label} {r:?} after {last}"
                    );
                    last = r.right();
                }
                assert!(test.has("Settings") || test.has("Menu"), "{name} {scale}");
                assert!(test.has("Tracks") && test.has("Albums"));
            }
        }
    }
}

#[test]
fn spectrum_visibility_tracks_layout_and_minimization() {
    let mut test = TestPlayer::new();
    assert_eq!(test.player().spectrum_pass, u64::MAX);
    test.player().library.spectrum = true;
    test.settle();
    let pass = test.player().spectrum_pass;
    assert_ne!(pass, u64::MAX);
    test.player().spectrum_at = Some(Instant::now());
    test.player().spectrum.levels.fill(1.);
    test.player().spectrum.window.fill(0.1);
    test.harness
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(true);
    test.settle();
    assert_eq!(pass, test.player().spectrum_pass);
    assert!(test.player().spectrum.is_silent());
    assert_eq!(test.player().spectrum.window[0], 0.);
    test.harness
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(false);
    test.settle();
    assert!(test.player().spectrum_pass > pass);
    test.harness.set_size(egui::vec2(680., 420.));
    test.settle();
    let narrow = test.player().spectrum_pass;
    test.settle();
    assert_eq!(test.player().spectrum_pass, narrow);
}

#[test]
fn appearance_sections_keep_preview_until_cancel() {
    let mut test = TestPlayer::new();
    let before = test.player().library.theme;
    test.click("Settings");
    test.click("Appearance");
    test.click("Midnight");
    test.click("Wallpaper");
    assert!(test.has_text("Use a playlist background"));
    test.click("Adjust cover transitions in Player");
    for label in ["Accent fade", "Background fade"] {
        test.harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, label);
        test.harness
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, label);
    }
    test.click("Colors & type");
    assert!(test.has_text("Typography"));
    assert!(test.player().theme_draft.as_ref().unwrap().theme != before);
    test.click("Cancel");
    assert!(test.player().library.theme == before);
    test.click("Layout");
    #[cfg(windows)]
    assert!(test.has_text("Window corners"));
    assert!(test.has_text("Free layout"));
    test.click("Player");
    assert!(test.has_text("Reduce motion"));
}

#[test]
fn filter_rows_are_virtualized_and_toggle_the_search() {
    let mut test = TestPlayer::new();
    let player = test.player();
    player.facets = Some(FacetCache {
        list: player.library.selected,
        values: (0..2000)
            .map(|i| search::Facet {
                kind: search::FacetKind::Artist,
                value: format!("Singer {i}"),
                count: 1,
            })
            .collect(),
        preview: vec![],
    });
    test.settle();
    test.click("All filters");
    assert!(!test.has("Artist: Singer 1999"));
    test.click("Artist: Singer 0");
    assert!(search::query_has_clause(
        &test.player().track_search,
        "artist",
        "Singer 0"
    ));
    test.click("Artist: Singer 0");
    assert!(test.player().track_search.is_empty());
    test.click("Hide all filters");
    assert!(!test.has("Artist: Singer 0"));
}

fn side_button(test: &mut TestPlayer, button: egui::PointerButton) {
    for pressed in [true, false] {
        test.harness.event(egui::Event::PointerButton {
            pos: egui::pos2(350., 10.),
            button,
            pressed,
            modifiers: Default::default(),
        });
        test.harness.step();
    }
    test.settle();
}

#[test]
fn mouse_buttons_retrace_library_and_clear_forward_branch() {
    use egui::PointerButton::{Extra1, Extra2};
    let mut test = TestPlayer::new();
    test.click("Tracks");
    test.click("Album list");
    assert!(test.player().album_list.open);
    side_button(&mut test, Extra1);
    assert!(!test.player().album_list.open);
    side_button(&mut test, Extra2);
    assert!(test.player().album_list.open);
    side_button(&mut test, Extra1);
    test.click("Favorites");
    let favorites = test.player().library.selected;
    side_button(&mut test, Extra2);
    assert_eq!(test.player().library.selected, favorites);
    assert!(!test.player().album_list.open);
    side_button(&mut test, Extra1);
    assert_eq!(test.player().library.selected, 0);
    side_button(&mut test, Extra2);
    assert_eq!(test.player().library.selected, favorites);
    assert!(test.player().playing.is_none());
}

#[test]
fn mouse_buttons_restore_the_album_and_artist() {
    use egui::PointerButton::{Extra1, Extra2};
    let mut test = TestPlayer::with_library(|l| {
        l.playlists[0].tracks = vec![PathBuf::from("example.wav")];
        l.playlists[0].sort = Sort::Album;
    });
    test.wait_for("album index", |p| p.views.contains_key(&0));
    let p = test.player();
    p.views.insert(
        0,
        PlaylistView::for_list(
            vec![TrackInfo {
                album: "Night drive".into(),
                album_artist: "North Arcade".into(),
                ..Default::default()
            }],
            &p.library,
            &p.listening,
            0,
        ),
    );
    p.album_grid.enabled = true;
    p.invalidate_search();
    test.settle();
    test.click("Night drive");
    assert!(test.has("Play album"));
    test.click("North Arcade");
    assert!(test.has("Play discography"));
    side_button(&mut test, Extra1);
    assert!(test.has("Play album"));
    side_button(&mut test, Extra1);
    assert!(!test.has("Play album") && !test.has("Play discography"));
    side_button(&mut test, Extra2);
    assert!(test.has("Play album"));
    side_button(&mut test, Extra2);
    assert!(test.has("Play discography"));
}

#[test]
fn settings_resize_only_responds_to_primary_not_navigation_buttons() {
    use egui::{Event, PointerButton};
    let mut test = TestPlayer::new();
    test.click("Album list");
    test.click("Settings");
    let bounds = |test: &TestPlayer| {
        test.harness
            .ctx
            .memory(|m| m.area_rect(egui::Id::new("Settings")).unwrap())
    };
    let original = bounds(&test);
    let start = original.center_top() + egui::vec2(0., 1.);
    let end = start + egui::vec2(0., 55.);
    for button in [
        PointerButton::Extra1,
        PointerButton::Extra2,
        PointerButton::Primary,
    ] {
        test.harness.event(Event::PointerMoved(start));
        test.harness.step();
        for (pressed, pos) in [(true, start), (false, end)] {
            test.harness.event(Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Default::default(),
            });
            test.harness.step();
            if pressed {
                test.harness.event(Event::PointerMoved(end));
                test.harness.step();
            }
        }
        test.settle();
        if button == PointerButton::Primary {
            assert!(bounds(&test).height() < original.height() - 10.);
        } else {
            assert_eq!(bounds(&test), original);
            assert!(test.player().album_list.open);
        }
    }
}

#[test]
fn restored_player_uploads_current_cover_after_hidden_track_changes() {
    let _guard = audio_lock();
    let dir = tempfile::tempdir().unwrap();
    let files = [40, 190].map(|red| {
        let folder = dir.path().join(red.to_string());
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("track.wav");
        std::fs::write(&file, test_servers::wav(12.)).unwrap();
        image::RgbImage::from_pixel(32, 32, image::Rgb([red, 80, 120]))
            .save(folder.join("cover.png"))
            .unwrap();
        file
    });
    let mut test = TestPlayer::with_library(|l| {
        l.volume = 0.;
        l.shuffle = false;
        l.crossfade_seconds = 0;
        l.playlists[0].sort = crate::library::Sort::Added;
        l.playlists[0].tracks.extend(files);
        l.rebuild_locations();
    });
    let ctx = test.harness.ctx.clone();
    let mut previous = None;
    for (index, red) in [40, 190].into_iter().enumerate() {
        let id = test.player().library.track_id((0, index)).unwrap();
        test.player().start(id, &ctx);
        let start = Instant::now();
        loop {
            // Hidden frames discard their texture updates in the native renderer.
            test.logic_only(index == 0, index == 1);
            if test
                .player()
                .playing
                .as_ref()
                .is_some_and(|p| p.id == id && p.cover().is_some())
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "waiting for hidden cover"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        test.harness.step();
        let texture = {
            let cover = test.player().playing.as_ref().unwrap().cover().unwrap();
            assert_eq!(cover.pixels()[(0, 0)][0], red);
            cover.uploaded_texture().expect("visible cover").id()
        };
        let uploaded =
            |out: &egui::FullOutput| out.textures_delta.set.iter().any(|(id, _)| *id == texture);
        assert!(
            uploaded(test.harness.output()),
            "current cover missing from first visible frame"
        );
        if let Some(old) = previous.replace(texture) {
            assert!(
                test.harness.output().textures_delta.free.contains(&old),
                "previous GPU texture was not released on restore"
            );
        }
        test.logic_only(true, false);
        test.harness.step();
        assert_eq!(
            test.player()
                .playing
                .as_ref()
                .unwrap()
                .cover()
                .unwrap()
                .uploaded_texture()
                .unwrap()
                .id(),
            texture
        );
        assert!(
            !uploaded(test.harness.output()),
            "unchanged cover uploaded twice"
        );
    }
}

#[test]
fn minimized_local_playback_finishes_open_and_advances_without_ui() {
    let _guard = audio_lock();
    let dir = tempfile::tempdir().unwrap();
    let files = ["first.wav", "second.wav"].map(|name| {
        let file = dir.path().join(name);
        std::fs::write(&file, test_servers::wav(2.)).unwrap();
        file
    });
    let mut test = TestPlayer::with_library(|l| {
        l.shuffle = false;
        l.gapless = false;
        l.crossfade_seconds = 0;
        l.playlists[0].sort = crate::library::Sort::Added;
        l.playlists[0].tracks.extend(files);
        l.rebuild_locations();
    });
    let ctx = test.harness.ctx.clone();
    let p = test.player();
    let first = p.library.track_id((0, 0)).unwrap();
    let second = p.library.track_id((0, 1)).unwrap();
    p.start(first, &ctx);
    let start = Instant::now();
    for target in [first, second] {
        loop {
            test.logic_only(true, false);
            if test
                .player()
                .playing
                .as_ref()
                .is_some_and(|p| p.id == target && !p.sink.get_pos().is_zero())
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no minimized progress for {target:?}"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

#[test]
fn single_click_plays_each_queue_section_and_preserves_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<_> = ["First", "Second", "Third", "Fourth"]
        .iter()
        .map(|name| {
            let path = dir.path().join(format!("{name}.wav"));
            std::fs::write(&path, test_servers::wav(12.0)).unwrap();
            path
        })
        .collect();
    let mut test = TestPlayer::with_library(|lib| {
        lib.shuffle = false;
        lib.volume = 0.0;
    });
    test.play(files);
    test.wait_for("queue indexing", |p| {
        p.indexing.is_empty() && p.order.len() == 4
    });
    let player = test.player();
    player.inspector_tab = InspectorTab::Queue;
    let order = player.order.clone();
    let list = player.order_list.unwrap();
    let title = |id| {
        player
            .library
            .track_path(id)
            .unwrap()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_string()
    };
    let third = title(order[2]);
    let first = title(order[0]);
    let first_index = player.library.locate(order[0]).unwrap().1;
    test.settle();
    test.click(&format!("Play from queue: {third}"));
    test.wait_for("clicked playlist song", |p| {
        p.playing.as_ref().is_some_and(|t| t.id == order[2])
    });
    assert_eq!(test.player().cursor, 2);
    assert_eq!(test.player().order, order);
    let player = test.player();
    player.library.queue_artwork = true;
    player.enqueue_tracks(list, &[first_index, first_index]);
    let before = player.play_queue.next();
    test.settle();
    let labels = format!("Play from queue: {first}");
    test.harness
        .query_all_by_label(&labels)
        .nth(1)
        .unwrap()
        .click();
    test.wait_for("clicked explicit entry", |p| {
        p.playing.as_ref().is_some_and(|t| t.id == order[0])
    });
    assert_eq!(test.player().play_queue.len(), 1);
    assert_eq!(test.player().play_queue.next(), before);
    assert_eq!(test.player().cursor, 2);
    assert_eq!(test.player().order, order);
}

#[test]
fn queue_covers_are_independent_and_saved() {
    let mut test = TestPlayer::new();
    test.click("Settings");
    test.click("Appearance");
    test.click("Player");
    test.click("Show album covers in the queue");
    let lib = &test.player().library;
    let loaded: Library = serde_json::from_slice(&serde_json::to_vec(lib).unwrap()).unwrap();
    assert!(loaded.queue_artwork && !loaded.track_artwork);
    assert!(!serde_json::from_str::<Library>("{}").unwrap().queue_artwork);
}

#[test]
fn rapid_selection_finishes_on_last_requested_song() {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<_> = ["First", "Second", "Third", "Fourth"]
        .iter()
        .map(|name| {
            let path = dir.path().join(format!("{name}.wav"));
            std::fs::write(&path, test_servers::wav(12.0)).unwrap();
            path
        })
        .collect();
    let mut test = TestPlayer::with_library(|lib| {
        lib.shuffle = false;
        lib.volume = 0.0;
    });
    test.play(files);
    test.wait_for("queue indexing", |p| {
        p.indexing.is_empty() && p.order.len() == 4
    });

    let ctx = test.harness.ctx.clone();
    let player = test.player();
    let order = player.order.clone();
    for i in 0..24 {
        let pos = i % order.len();
        let mut req = track_open::Request::new(track_open::Exhausted::Report);
        player.add_candidate(&mut req, order[pos], track_open::Then::Cursor(pos), "Test");
        player.request_open(req, &ctx);
    }
    test.wait_for("final selection", |p| {
        p.playing.as_ref().is_some_and(|t| t.id == order[3])
    });
    test.settle();
    assert_eq!(test.player().playing.as_ref().unwrap().id, order[3]);
}
#[test]
fn appearance_player_tab_across_presets() {
    let mut test = TestPlayer::new();
    test.click("Settings");
    test.click("Appearance");
    test.click("Player");
    for &(name, theme) in theme::Theme::PRESETS.iter() {
        test.player().library.theme = theme;
        apply_ui_chrome(&test.harness.ctx, theme);
        test.settle();
        assert!(test.has("Show album covers in the queue"), "{name}");
    }
}

#[test]
fn transport_favorite_tracks_local_copies() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("heart.wav");
    std::fs::write(&file, test_servers::wav(12.)).unwrap();
    let mut t = TestPlayer::with_library(|l| {
        l.volume = 0.;
        l.playlists.push(l.playlists[0].clone());
        l.selected = 1;
    });
    t.play(vec![file.clone()]);
    let p = t.player();
    let id = p.transport_id().unwrap();
    p.library.playlists[0].tracks.push(file);
    p.library.rebuild_locations();
    p.toggle_favorite();
    assert!(p.current_is_favorite());
    assert!(p.library.is_favorite_id(id));
    assert!(p.library.is_favorite_id(p.library.playlists[0].ids[0]));
    t.settle();
    assert!(!t.has_text("Added to Favorites"));
    t.player().toggle_favorite();
    assert!(!t.player().current_is_favorite());
    t.settle();
    assert!(!t.has_text("Removed from Favorites"));
}

#[test]
fn status_overlay_keeps_transport_in_place() {
    let mut t = TestPlayer::new();
    t.settle();
    let before = t.harness.get_by_label("Play (Space)").rect();
    t.player().show_notice("Playlist saved");
    t.settle();
    assert!(t.has("Playlist saved"));
    assert_eq!(before, t.harness.get_by_label("Play (Space)").rect());
}

#[test]
fn header_customization_preserves_text_origin() {
    let mut t = TestPlayer::new();
    let before = t.harness.get_by_label("Rust Player").rect().min;
    t.click("Rust Player");
    assert!(t.has_text("Top-left text"));
    t.type_into("Top-left text", "Aika Music");
    t.click("Player");
    assert_eq!(before, t.harness.get_by_label("Aika Music").rect().min);
}

#[test]
fn alt_tab_uses_current_stream_and_resets_after_stop() {
    let mut t = TestPlayer::new();
    let p = t.player();
    p.library.header_name = "My header".into();
    let ctx = egui::Context::default();
    let host = &mut p.dialogs.services.embedded;
    host.row = Some(crate::TrackId(123));
    host.tags = Some(crate::library::Media {
        title: "Paris".into(),
        artist: "Test artist".into(),
        ..Default::default()
    });
    p.update_window_title(&ctx);
    assert_eq!(p.window_title, "Paris — Test artist");
    p.dialogs.services.embedded.close();
    p.update_window_title(&ctx);
    assert_eq!(p.window_title, "Rust Player");
}

#[test]
fn design_compact_panels_preserve_layout() {
    let mut t = TestPlayer::with_library(|l| l.compact_panels = 2);
    let initial = t.player().library.layout;
    assert!(!t.has("Album list"));
    t.click("Library");
    assert!(t.has("Album list"));
    t.click("Queue");
    assert!(!t.has("Album list"));
    assert_eq!(t.player().dialogs.compact_panel, 2);
    assert_eq!(t.player().library.layout, initial);
}

#[test]
fn design_settings_search_opens_layout() {
    let mut t = TestPlayer::new();
    t.player().dialogs.settings_page = Some(settings::Page::General);
    t.player().dialogs.settings_query = "COMPACT".into();
    t.settle();
    t.click("Appearance · Layout & compact mode");
    assert!(t.has("Compact mode"));
    assert!(t.player().dialogs.settings_query.is_empty());
}

#[test]
fn independent_cover_fades_round_trip_and_default_for_older_profiles() {
    let mut t = TestPlayer::new();
    let mut data = serde_json::to_value(&t.player().library).unwrap();
    for field in ["accent_fade_ms", "background_fade_ms"] {
        data.as_object_mut().unwrap().remove(field);
    }
    let mut library: crate::library::Library = serde_json::from_value(data).unwrap();
    assert_eq!(
        (library.accent_fade_ms.0, library.background_fade_ms.0),
        (850, 850)
    );
    library.accent_fade_ms.0 = 0;
    library.background_fade_ms.0 = 2350;
    let saved: crate::library::Library =
        serde_json::from_slice(&serde_json::to_vec(&library).unwrap()).unwrap();
    assert_eq!(
        (saved.accent_fade_ms.0, saved.background_fade_ms.0),
        (0, 2350)
    );
}

#[test]
fn design_finish_switches_tabs_and_respects_accessibility() {
    let mut t = TestPlayer::new();
    t.click("Track");
    assert!(t.player().inspector_tab == InspectorTab::Track);
    t.click("Queue");
    assert!(t.player().inspector_tab == InspectorTab::Queue);
    t.click("Settings");
    t.click("Appearance");
    t.click("Player");
    assert!(t.has_text("Cover transitions"));
    t.click("Subtle gloss and accent lighting");
    assert!(t.player().library.flat_surfaces);
    t.click("Subtle gloss and accent lighting");
    assert!(!t.player().library.flat_surfaces);
    t.player().library.reduce_motion = true;
    t.settle();
    assert_eq!(t.harness.ctx.global_style().animation_time, 0.);
    assert!(!t.player().library.cover_fades_enabled());
    assert_eq!(t.player().background.fade_duration.0, 0);
    t.click("Allow cover transitions with reduced motion");
    assert!(t.player().library.cover_fades_enabled());
    assert_eq!(t.player().background.fade_duration.0, 850);
    assert_eq!(t.harness.ctx.global_style().animation_time, 0.);
    t.click("Allow cover transitions with reduced motion");
    assert_eq!(t.player().background.fade_duration.0, 0);
}

#[test]
fn design_header_drag_regions_do_not_add_height() {
    let mut t = TestPlayer::new();
    for size in [[680., 420.], [1120., 680.]] {
        t.harness.set_size(size.into());
        t.settle();
        // Home is now the first library row.
        let top = t.harness.get_by_label("Home").rect().top();
        assert!(top < 100., "Library starts too low: {top}");
    }
}

#[test]
fn design_playlist_control_resumes_the_same_entry() {
    let _audio = audio_lock();
    let dir = tempfile::tempdir().unwrap();
    let mut silent = test_servers::wav(10.);
    silent[44..].fill(0);
    let paths = ["one.wav", "two.wav"].map(|file| {
        let path = dir.path().join(file);
        std::fs::write(&path, &silent).unwrap();
        path
    });
    let mut t = TestPlayer::with_library(|l| {
        l.shuffle = false;
        l.volume = 0.;
    });
    let ctx = t.harness.ctx.clone();
    t.player().import(paths.to_vec(), &ctx);
    t.wait_for("playlist ready", |p| {
        p.imports.is_empty() && p.indexing.is_empty()
    });
    t.click("Play playlist");
    t.wait_for("playlist start", |p| p.playing.is_some());
    let first = t.player().transport_id().unwrap();
    t.click("Next track (N)");
    t.wait_for("second track", |p| {
        p.transport_id().is_some_and(|id| id != first)
    });
    let second = t.player().transport_id().unwrap();
    t.click("Pause playlist");
    assert!(t.player().playing.as_ref().unwrap().sink.is_paused());
    t.click("Resume playlist");
    assert!(!t.player().playing.as_ref().unwrap().sink.is_paused());
    assert_eq!(t.player().transport_id(), Some(second));
    t.click("Stop (S)");
}

#[test]
fn design_home_opens_playlist_and_returns_to_tracks() {
    let mut t = TestPlayer::with_library(|l| {
        l.playlists[0].name = "Home test".into();
        let mut second = l.playlists[0].clone();
        second.name = "Alternate".into();
        l.playlists.push(second);
    });
    t.click("Home");
    assert!(t.player().home_open);
    t.click("Open playlist Alternate");
    assert!(!t.player().home_open);
    assert_eq!(t.player().library.selected, 1);
    t.click("Home");
    t.click("Tracks");
    assert!(!t.player().home_open);
}

#[test]
fn design_rotation_changes_queue_target_and_keeps_home_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = TestPlayer::new();
    let ctx = t.harness.ctx.clone();
    let paths = ["North.wav", "South.wav"].map(|name| {
        let p = dir.path().join(name);
        std::fs::write(&p, test_servers::wav(0.1)).unwrap();
        p
    });
    t.player().import(paths.to_vec(), &ctx);
    t.wait_for("library ready", |p| {
        p.imports.is_empty() && p.indexing.is_empty()
    });
    for n in [0, 1, 1] {
        t.player()
            .record_activity(paths[n].clone(), "Example", "Artist");
    }
    t.click("Home");
    t.click("Queue featured track");
    assert_eq!(t.player().queue_count(), 1);
    assert!(t.has("Play from queue: South"));
    t.click("Next pick");
    t.click("Queue featured track");
    assert!(t.player().home_open);
    assert_eq!(t.player().queue_count(), 2);
    assert!(t.has("Play from queue: North"));
}
