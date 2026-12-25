use crate::*;
impl Player {
    pub(crate) fn show_notice(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_timer.arm(&self.status);
    }

    pub(crate) fn status_overlay(&self, root: &mut egui::Ui, ctx: &egui::Context) {
        if self.status.is_empty() {
            return;
        }
        // Use the space left after the header and transport, on either layout.
        let bounds = root.available_rect_before_wrap().shrink(12.0);
        let fade = self.status_timer.alpha_at(Instant::now());
        egui::Area::new(egui::Id::new("player-status"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(bounds.center_bottom())
            .show(ctx, |ui| {
                ui.set_opacity(fade);
                ui.set_max_width(bounds.width().clamp(100.0, 480.0));
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(&self.status).wrap().selectable(false));
                    });
            });
    }

    /// foobar-style window keys, freely bindable in Settings. Skipped while a
    /// widget has keyboard focus so typing in the search box or a settings
    /// field never changes playback.
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.hotkey_recording.is_some()
            || self.shortcut_recording.is_some()
            || ctx.memory(|memory| memory.focused().is_some())
        {
            return;
        }
        let defaults;
        let bindings = match &self.library.window_shortcuts {
            Some(bindings) => bindings,
            None => {
                defaults = shortcuts::defaults();
                &defaults
            }
        };
        let mut commands = Vec::new();
        ctx.input_mut(|input| {
            for binding in shortcuts::match_order(bindings) {
                let Some(key) = binding.key.egui_key() else {
                    continue;
                };
                if input.consume_key(binding.key.modifiers(), key)
                    && !commands.contains(&binding.command)
                {
                    commands.push(binding.command);
                }
            }
        });
        for command in commands {
            use hotkeys::Action;
            use shortcuts::Command;
            let action = match command {
                Command::Undo => {
                    self.undo_edit();
                    continue;
                }
                Command::Redo => {
                    self.redo_edit();
                    continue;
                }
                Command::PlayPause => Action::PlayPause,
                Command::Next => Action::Next,
                Command::Previous => Action::Previous,
                Command::Stop => Action::Stop,
                Command::Mute => Action::Mute,
                Command::Favorite => Action::Favorite,
                Command::Shuffle => Action::Shuffle,
                Command::SeekForward => Action::SeekForward,
                Command::SeekBack => Action::SeekBack,
                Command::VolumeUp => Action::VolumeUp,
                Command::VolumeDown => Action::VolumeDown,
            };
            self.run_hotkey_action(action, ctx);
        }
    }

    pub(crate) fn taskbar_buttons(&self) -> taskbar::Buttons {
        #[cfg(windows)]
        if self.dialogs.services.spotify_player.owns_transport() {
            let state = &self.dialogs.services.spotify_player.status;
            if let Some(id) = self.spotify_queue_row() {
                return taskbar::Buttons {
                    previous: self.adjacent_embed_track(id, -1).is_some(),
                    next: self.adjacent_embed_track(id, 1).is_some(),
                    can_play: self.dialogs.services.spotify_player.can_toggle(),
                    playing: self.dialogs.services.spotify_player.transport_playing(),
                    shuffle: self.library.shuffle,
                };
            }
            return taskbar::Buttons {
                previous: state.prev,
                next: state.next,
                can_play: state.toggle,
                playing: state.playing,
                shuffle: state.shuffle,
            };
        }
        if let Some(id) = self.dialogs.services.embedded.row {
            return taskbar::Buttons {
                previous: self.adjacent_embed_track(id, -1).is_some(),
                next: self.adjacent_embed_track(id, 1).is_some(),
                can_play: true,
                playing: self.dialogs.services.embedded.playing,
                shuffle: self.library.shuffle,
            };
        }
        let loaded = self.playing.is_some();
        taskbar::Buttons {
            previous: (loaded
                && (self.adjacent_cursor(-1).is_some()
                    || self.order_id().is_some_and(|anchor| {
                        self.playing.as_ref().is_some_and(|p| p.id != anchor)
                    })))
                || self.previous_restarts_track(),
            can_play: loaded
                || !self.play_queue.is_empty()
                || !self.library.playlists[self.library.selected]
                    .tracks
                    .is_empty(),
            playing: self.playing.as_ref().is_some_and(|p| !p.sink.is_paused()),
            next: !self.play_queue.is_empty() || (loaded && self.next_cursor().is_some()),
            shuffle: self.library.shuffle,
        }
    }

    pub(crate) fn sync_presence(&self) {
        let app_id = self.library.discord_id.trim();
        let enabled = self.library.discord_enabled
            && !app_id.is_empty()
            && app_id.bytes().all(|byte| byte.is_ascii_digit());
        // A local file first has only a filename. Wait for its tags instead
        // of publishing that transient snapshot, even if artwork is disabled.
        if enabled
            && self.media_job.is_some()
            && self.playing.as_ref().is_some_and(|p| !p.sink.is_paused())
        {
            return;
        }
        // Coalesce fast cover results into the initial activity. Never hold
        // pause/stop or a manual image, and bound the wait for slow searches.
        if enabled
            && self.playing.as_ref().is_some_and(|p| {
                !p.sink.is_paused()
                    && p.artwork_wait.is_some()
                    && p.lookup.is_some()
                    && !self
                        .library
                        .track_path(p.id)
                        .and_then(|path| self.library.artwork_urls.get(path))
                        .is_some_and(|url| presence::public_artwork_url(url))
            })
        {
            return;
        }
        let activity = self
            .playing
            .as_ref()
            .filter(|p| !p.sink.is_paused())
            .and_then(|playing| {
                let path = self.library.track_path(playing.id)?;
                let artwork = self
                    .library
                    .artwork_urls
                    .get(path)
                    .map(String::as_str)
                    .filter(|url| presence::public_artwork_url(url))
                    .or(playing.online_url.as_deref())
                    .unwrap_or_default();
                let (title, artist, album) = self.presence_credits()?;
                Some(presence::Activity {
                    title: title.into(),
                    artist: artist.into(),
                    album: album.into(),
                    artwork: artwork.into(),
                    fallback_artwork: if playing.lookup.is_some() && artwork.is_empty() {
                        String::new()
                    } else {
                        presence::fallback(&self.library.fallback_asset).into()
                    },
                    elapsed: playing.sink.get_pos(),
                    duration: playing.duration,
                })
            });
        let activity = activity.or_else(|| self.video_activity());
        self.rpc
            .update(enabled.then(|| app_id.to_owned()), activity);
    }

    /// The OS title is independent of the custom header label.
    pub(crate) fn update_window_title(&mut self, ctx: &egui::Context) {
        let format = self.library.window_title_format.trim();
        let title = self
            .playing
            .as_ref()
            .filter(|_| !format.is_empty())
            .and_then(|playing| {
                let path = self.library.track_path(playing.id)?;
                let info = self
                    .library
                    .locate(playing.id)
                    .and_then(|(list, index)| self.views.get(&list)?.tracks.get(index));
                let favorite = self.library.is_favorite_id(playing.id);
                let fields =
                    title_format::Track::new(info, path).with_context(&self.listening, favorite);
                Some(self.formats.get(format).format(&fields))
            })
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| {
                let host = &self.dialogs.services.embedded;
                #[cfg(windows)]
                if host.spotify {
                    let web = &self.dialogs.services.spotify_player;
                    if web.status.ad {
                        return "Advertisement".into();
                    }
                    if let Some(s) = web.now() {
                        return branding::song_title(&s.title, &s.artist);
                    }
                }
                host.tags
                    .as_ref()
                    .filter(|_| host.row.is_some())
                    .or_else(|| self.playing.as_ref().map(|p| &p.media))
                    .map(|m| branding::song_title(&m.title, &m.artist))
                    .unwrap_or_else(|| "Rust Player".into())
            });
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }
}
