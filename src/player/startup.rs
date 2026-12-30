use crate::*;
impl Player {
    #[cfg(test)]
    pub(crate) fn open(
        ctx: &egui::Context,
        folder: &std::path::Path,
        problem: Option<String>,
    ) -> Self {
        let files = load_startup(&folder.join("library.json"));
        Self::from_files(ctx, folder, problem, files)
    }

    pub(crate) fn from_files(
        ctx: &egui::Context,
        folder: &std::path::Path,
        problem: Option<String>,
        ((loaded_library, loaded_listening), paths): (LibraryFiles, metadata_cache::StartupPaths),
    ) -> Self {
        ctx.add_plugin(mouse_navigation::SideButtons::default());
        let library_path = folder.join("library.json");
        let (library, library_needs_backup, mut status) = match loaded_library {
            Ok(library) => (library, false, problem.unwrap_or_default()),
            Err(error) => (
                Library::default(),
                true,
                format!("Could not load playlists: {error}"),
            ),
        };
        analysis::share(&library.dynamic_range);
        let (listening, listening_needs_backup) = match loaded_listening {
            Ok(data) => (data, false),
            Err(error) => {
                let message = format!("Could not load listening activity: {error}");
                if status.is_empty() {
                    status = message;
                } else {
                    // Both files can be corrupt; do not hide the more
                    // important playlist error behind the listening one.
                    status = format!("{status} · {message}");
                }
                (listening::Listening::default(), true)
            }
        };
        let queue_path = library_path.with_file_name("queue.json");
        let (play_queue, queue_needs_backup) = match play_queue::PlayQueue::load(&queue_path) {
            Ok(mut queue) => {
                queue.retain(|id| library.locations.contains_key(&id));
                (queue, false)
            }
            Err(play_queue::LoadError::Missing) => (play_queue::PlayQueue::default(), false),
            Err(play_queue::LoadError::Invalid(error)) => {
                let message = format!("Could not load queue: {error}");
                if status.is_empty() {
                    status = message;
                } else {
                    status = format!("{status} · {message}");
                }
                (play_queue::PlayQueue::default(), true)
            }
        };
        archive::set_enabled(library.archives);
        audio::ffmpeg::apply(library.ffmpeg_decoding, &library.converter);
        let plugins = plugins::Host::load(&library.plugins);
        let lastfm = lastfm::Client::new(ctx, &library_path, &library);
        let setup = audio_setup::Setup::new(!library_path.exists() && !library.audio_setup_done);
        let waveform_folder = library_path.with_file_name("waveforms");
        let mut updater = update::State::default();
        if library.check_for_updates && !credentials::sandboxed() {
            updater.check(ctx, env!("CARGO_PKG_VERSION"));
        }
        let mut backup = save_worker::BackupTracker::default();
        if library_needs_backup {
            backup.need(library_path.clone());
        }
        if listening_needs_backup {
            backup.need(library_path.with_file_name("listening.json"));
        }
        if queue_needs_backup {
            backup.need(queue_path);
        }
        let mut frame_log = std::env::var_os("RUST_PLAYER_FRAME_LOG").and_then(|path| {
            std::fs::File::create(path)
                .ok()
                .map(|file| std::io::BufWriter::with_capacity(64 * 1024, file))
        });
        if let Some(log) = &mut frame_log {
            let _ = writeln!(log, "frame,micros");
        }
        let mut player = Self {
            relink: None,
            missing_check: None,
            window_focused: true,
            gain_jobs: HashMap::new(),
            media_job: None,
            media_generation: 0,
            hidden_cover: None,
            property_jobs: HashMap::new(),
            tag_job: None,
            cached_favorite: None,
            search_deadline: None,
            smart_refresh: SmartRefresh::default(),
            facets: None,
            navigation: Default::default(),
            album_grid: Default::default(),
            facets_expanded: false,
            background: background::Preview::default(),
            indexer: metadata_cache::Indexer::new(
                library_path.with_file_name("metadata-cache.json"),
            ),
            save_worker: save_worker::SaveWorker::new(),
            dialogs: Default::default(),
            setup,
            audio_devices: None,
            asio_drivers: Default::default(),
            clap_picker: Default::default(),
            dsp_preset_name: String::new(),
            audio_retry_after: None,
            gapless_generation: 0,
            search_results: None,
            order_list: None,
            queue_order_edited: false,
            play_queue,
            inspector_tab: InspectorTab::Queue,
            #[cfg(windows)]
            frame_clock: Default::default(),
            sidebar_hidden: false,
            home_recent: None,
            home_open: false,
            lyrics_expanded: false,
            sleep: Default::default(),
            finder: Default::default(),
            mini_player_open: false,
            audio_release: None,
            open_job: None,
            preload: Default::default(),
            playing: None,
            library,
            library_path,
            backup,
            restore_track: true,
            volume_changed: false,
            volume_save_at: None,
            status,
            status_timer: StatusTimer::new(),
            updater,
            update_controls: Default::default(),
            thumbs: thumbnails::Cache::new(ctx),
            playlist_art: Default::default(),
            formats: title_format::Cache::default(),
            header_sort: None,
            window_title: "Rust Player".into(),

            listening: std::sync::Arc::new(listening),
            overview: Default::default(),
            listening_ranks: None,

            theme_draft: None,
            plugins,
            plugin_playback: "stopped",

            taskbar: None,
            window_chrome: None,
            media_keys: Err("Windows media session not initialized".into()),
            #[cfg(windows)]
            media_keys_pending: true,
            #[cfg(windows)]
            devices_pending: true,
            remote: None,
            remote_renew_token: false,
            dlna: None,
            dlna_name_draft: None,
            dlna_sent: None,
            dlna_last: None,
            global_hotkeys: None,
            hotkeys_applied: None,
            hotkey_recording: None,
            shortcut_recording: None,
            hotkeys_retry_at: None,

            artwork_url: String::new(),
            track_search: String::new(),
            track_selection: HashSet::new(),
            track_anchor: None,
            selection_list: None,
            undo: Vec::new(),
            redo: Vec::new(),
            rpc: presence::Presence::new(),
            lastfm,
            order: Vec::new(),
            cursor: usize::MAX,
            imports: Vec::new(),
            startup_files: Vec::new(),
            play_first_import: false,
            stream_title: None,
            file_assoc_status: String::new(),
            playlist_imports: Vec::new(),
            playlist_exports: Vec::new(),
            views: HashMap::new(),
            album_list: album_tree::State::default(),
            album_lists: HashMap::new(),
            script_panels: script_panel::Panels::new(),
            album_format_override: None,
            dock: Default::default(),
            folder_watch: folder_watch::FolderWatch::default(),
            rename_dialog: None,
            rename_job: None,
            convert_dialog: None,
            tool_dialog: None,
            abx: None,
            musicbrainz: None,
            rip: None,
            media_servers: None,
            tag_keys: tag_sources::Keys::load(ctx),
            spectrum: Default::default(),
            spectrum_at: None,
            spectrum_pass: u64::MAX,
            waveforms: visualize::Waveforms::new(waveform_folder),
            encoders: Default::default(),
            last_rename: None,
            library_generation: 0,
            indexing: HashMap::new(),
            frame_log,
            frame_log_count: 0,
            startup_trace: None,
        };
        if let Some(rx) = player.indexer.startup(paths, ctx) {
            player.indexing.insert(player.library.selected, rx);
        }
        player.refresh_smart_playlists(ctx);
        player.last_rename = ui::rename_dialog::load_journal(&player.library_path);
        player
    }
}
