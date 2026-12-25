use crate::*;
impl Player {
    pub(crate) fn inspector(&mut self, root: &mut egui::Ui, ctx: &egui::Context) {
        let Some(side) = self.library.layout.inspector.side() else {
            return;
        };
        side.panel("now_playing")
            .default_size(235.0)
            .min_size(185.0)
            .frame(desk_surface(ctx))
            .show_inside(root, |ui| {
                ui.add_space(4.0);
                if super::polish::enabled(ui) {
                    let count = self.queue_count();
                    let caption = if count == 0 {
                        "Queue".into()
                    } else {
                        format!("Queue {count}")
                    };
                    if let Some(track) = super::polish::switch(
                        ui,
                        [&caption, "Track"],
                        self.inspector_tab == InspectorTab::Track,
                    ) {
                        self.inspector_tab = if track {
                            InspectorTab::Track
                        } else {
                            InspectorTab::Queue
                        };
                    }
                } else {
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
                        let count = self.queue_count();
                        for (tab, label) in [
                            (InspectorTab::Queue, "Queue"),
                            (InspectorTab::Track, "Track"),
                        ] {
                            let caption = if tab == InspectorTab::Queue && count > 0 {
                                format!("Queue {count}")
                            } else {
                                label.to_owned()
                            };
                            let selected = self.inspector_tab == tab;
                            let ink = if selected {
                                ui.visuals().text_color()
                            } else {
                                ui.visuals().weak_text_color()
                            };
                            let height = ui
                                .spacing()
                                .interact_size
                                .y
                                .max(ui.text_style_height(&egui::TextStyle::Button) + 10.);
                            let response = ui
                                .add_sized(
                                    [width, height],
                                    egui::Button::selectable(
                                        selected,
                                        RichText::new(&caption).color(ink),
                                    )
                                    .frame(false)
                                    .truncate(),
                                )
                                .on_hover_text(&caption);
                            if selected || response.hovered() {
                                let rect = response.rect;
                                ui.painter().hline(
                                    rect.left() + 4.0..=rect.right() - 4.0,
                                    rect.bottom() - 1.,
                                    egui::Stroke::new(
                                        if selected { 2.0_f32 } else { 1.0_f32 },
                                        if selected {
                                            ui.visuals().selection.stroke.color
                                        } else {
                                            ink
                                        },
                                    ),
                                );
                            }
                            if response.clicked() {
                                self.inspector_tab = tab;
                            }
                        }
                    });
                }
                ui.add_space(5.);
                if self.inspector_tab == InspectorTab::Queue {
                    if super::polish::enabled(ui) && ui.available_height() > 300. {
                        self.queue_current(ui);
                    }
                    self.queue_panel(ui);
                    return;
                }
                // With lyrics, the cover gives up height so more than a
                // couple of lines stay readable below it.
                let share = if self.has_lyrics() { 0.26 } else { 0.48 };
                self.track_card(ui, share);
                self.lyrics_section(ui);
            });
    }

    fn queue_current(&mut self, ui: &mut egui::Ui) {
        let Some(song) = self.playing.as_ref() else {
            return;
        };
        if self.dialogs.services.embedded.row.is_some() {
            return;
        }
        let Some(art) = song.cover() else { return };
        let size = ui
            .available_width()
            .min(204.)
            .min(ui.available_height() * 0.32);
        if size < 95. {
            return;
        }
        let (r, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), size + 38.),
            egui::Sense::click(),
        );
        let res = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("View track and lyrics");
        res.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "View track and lyrics")
        });
        let t = super::navigation::hover(ui, &res);
        let ring = egui::Rect::from_center_size(
            r.center_top() + egui::vec2(0., size / 2. + 2.),
            egui::Vec2::splat(size - 4. + t * 4.),
        );
        let scale = ring.size() / art.texture.size_vec2();
        let cover = egui::Rect::from_center_size(
            ring.center(),
            art.texture.size_vec2() * scale.x.min(scale.y),
        );
        egui::Image::new(&art.texture)
            .corner_radius(8.)
            .paint_at(ui, cover);
        super::polish::rim(ui, cover, 8., 32);
        let p = ui.painter_at(r);
        for (text, style, offset, color) in [
            (
                &song.media.title,
                egui::TextStyle::Body,
                12.,
                ui.visuals().text_color(),
            ),
            (
                &song.media.artist,
                egui::TextStyle::Small,
                28.,
                ui.visuals().weak_text_color(),
            ),
        ] {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.clone(),
                style.resolve(ui.style()),
                color,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
            let g = p.layout_job(job);
            p.galley(
                r.center_top() + egui::vec2(-g.size().x / 2., size + offset - g.size().y / 2.),
                g,
                color,
            );
        }
        if res.clicked() {
            self.inspector_tab = InspectorTab::Track;
        }
    }

    fn has_lyrics(&self) -> bool {
        self.playing.as_ref().is_some_and(|playing| {
            !playing.timed_lyrics.is_empty() || !playing.media.lyrics.trim().is_empty()
        })
    }

    /// Cover, title, artist and album of the playing track. `share` is the
    /// most of the height the cover may take.
    pub(crate) fn track_card(&mut self, ui: &mut egui::Ui, share: f32) {
        let mut cover_open = None;
        if let Some(playing) = &self.playing {
            let cover_edge = ui
                .available_width()
                .min(ui.available_height() * share)
                .clamp(1.0, 300.0);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(0, 8))
                .show(ui, |ui| {
                    let cover_edge = cover_edge.min(ui.available_width());
                    if let Some(artwork) = playing.cover() {
                        let size = artwork.texture.size_vec2();
                        let response = ui.add(
                            egui::Image::new((
                                artwork.texture.id(),
                                size * (cover_edge / size.x.max(size.y)),
                            ))
                            .corner_radius(6)
                            .sense(egui::Sense::click()),
                        );
                        if response.double_clicked() {
                            cover_open = Some((
                                artwork.pixels(),
                                playing.media.title.clone(),
                                playing.media.artist.clone(),
                                self.library
                                    .track_path(playing.id)
                                    .map(|path| path.to_path_buf()),
                            ));
                        }
                        response.on_hover_text("Double-click to open artwork");
                    } else {
                        ui.allocate_ui_with_layout(
                            egui::vec2(cover_edge, cover_edge),
                            egui::Layout::top_down(egui::Align::Center).with_main_justify(true),
                            |ui| ui.weak("No cover artwork"),
                        );
                    }
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(RichText::new(&playing.media.title).strong().size(17.0))
                            .truncate(),
                    )
                    .on_hover_text(&playing.media.title);
                    if !playing.media.artist.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(&playing.media.artist).size(14.))
                                .truncate(),
                        )
                        .on_hover_text(&playing.media.artist);
                    }
                    if !playing.media.album.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(&playing.media.album).weak()).truncate(),
                        )
                        .on_hover_text(&playing.media.album);
                    }
                });
        }
        if let Some((pixels, title, artist, source)) = cover_open {
            self.open_cover_viewer(&ui.ctx().clone(), pixels, title, artist, source);
        }
    }

    /// Lyrics of the playing track with search and save.
    pub(crate) fn lyrics_section(&mut self, ui: &mut egui::Ui) {
        let mut lyric_seek = None;
        let mut search = false;
        let mut save = false;
        if let Some(playing) = &self.playing {
            ui.separator();
            // One row of controls; the space goes to the lyrics.
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new("Lyrics  ↗").heading()).frame(false))
                    .on_hover_text("Open large lyrics")
                    .clicked()
                {
                    self.lyrics_expanded = true;
                }
                search = ui
                    .add_enabled(
                        playing.lyrics_lookup.is_none(),
                        egui::Button::new("Search").small(),
                    )
                    .on_hover_text(format!(
                        "Send this track’s title and artist to {}.",
                        lyrics::SERVICES
                    ))
                    .clicked();
                if playing.lyrics_online {
                    save = ui
                        .add(egui::Button::new("Save").small())
                        .on_hover_text("Save these lyrics next to the audio file")
                        .clicked();
                }
            });
        }
        if !self.has_lyrics() && self.playing.is_some() {
            // Also in Settings; only shown here while it can help.
            self.online_lyrics_setting(ui);
        }
        if let Some(playing) = &self.playing {
            if !playing.lyrics_status.is_empty() {
                ui.weak(&playing.lyrics_status);
            }
            egui::ScrollArea::vertical()
                .id_salt(("lyrics", playing.id))
                .show(ui, |ui| {
                    lyric_seek = super::lyrics_view::lines(ui, playing, false);
                    if (0..self.library.plugins.len())
                        .any(|index| !self.plugins.output(index).is_empty())
                    {
                        egui::CollapsingHeader::new("Plugin details").show(ui, |ui| {
                            for (index, plugin) in self.library.plugins.iter().enumerate() {
                                let output = self.plugins.output(index);
                                if !output.is_empty() {
                                    ui.label(output).on_hover_text(plugin.name());
                                }
                            }
                        });
                    }
                });
        } else {
            ui.weak("Nothing playing");
        }
        if search {
            self.lookup_lyrics(&ui.ctx().clone());
        }
        if save {
            self.save_lyrics();
        }
        if let Some(timestamp) = lyric_seek {
            self.seek(timestamp, &ui.ctx().clone());
        }
    }

    /// The playing track's artwork, as large as the area allows.
    pub(crate) fn cover_view(&mut self, ui: &mut egui::Ui) {
        let Some(playing) = &self.playing else {
            ui.weak("Nothing playing");
            return;
        };
        let Some(artwork) = playing.cover() else {
            ui.weak("No cover artwork");
            return;
        };
        let size = artwork.texture.size_vec2();
        let available = ui.available_size();
        let scale = (available.x / size.x).min(available.y / size.y).max(0.01);
        let response = ui
            .centered_and_justified(|ui| {
                ui.add(
                    egui::Image::new((artwork.texture.id(), size * scale))
                        .sense(egui::Sense::click()),
                )
            })
            .inner;
        if response.double_clicked() {
            let pixels = artwork.pixels();
            let title = playing.media.title.clone();
            let artist = playing.media.artist.clone();
            let source = self
                .library
                .track_path(playing.id)
                .map(|path| path.to_path_buf());
            self.open_cover_viewer(&ui.ctx().clone(), pixels, title, artist, source);
        } else {
            response.on_hover_text("Double-click to open artwork");
        }
    }
}
