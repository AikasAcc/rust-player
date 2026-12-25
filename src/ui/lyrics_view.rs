use crate::*;

impl Player {
    pub(crate) fn expanded_lyrics(&mut self, root: &mut egui::Ui, ctx: &egui::Context) {
        let mut seek = None;
        let mut search = false;
        egui::CentralPanel::default().show_inside(root, |ui| {
            crate::ui::navigation::transition(ui, "lyrics");
            let tint = ui
                .visuals()
                .panel_fill
                .lerp_to_gamma(ui.visuals().selection.stroke.color, 0.085);
            ui.painter().rect_filled(ui.max_rect(), 10., tint);
            ui.add_space(6.);
            ui.horizontal(|ui| {
                ui.add_space(10.);
                if ui.button("Back to library").clicked() {
                    self.lyrics_expanded = false;
                }
                ui.separator();
                ui.label(
                    RichText::new("LYRICS")
                        .small()
                        .strong()
                        .color(ui.visuals().selection.stroke.color),
                );
                if let Some(p) = &self.playing {
                    ui.add(
                        egui::Label::new(format!("{}   /   {}", p.media.title, p.media.artist))
                            .truncate(),
                    );
                }
            });
            if self.dialogs.services.embedded.row.is_some() {
                if let Some(track) = self
                    .dialogs
                    .services
                    .embedded
                    .row
                    .and_then(|id| self.video_path(id))
                    .and_then(crate::stream::media)
                {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(10.);
                        ui.strong(track.title);
                        ui.weak(track.artist);
                        if ui.small_button("Search lyrics").clicked() {
                            self.request_video_lyrics(ctx);
                        }
                    });
                }
                self.expanded_video_lyrics(ui);
                return;
            }
            let Some(playing) = &self.playing else {
                ui.label("Play a track to see its lyrics.");
                return;
            };
            ui.add_space(10.);
            let line_width = (ui.available_width() * 0.79).min(840.0);
            let gutter = (ui.available_width() - line_width) * 0.5;
            egui::ScrollArea::vertical()
                .id_salt(("expanded-lyrics", playing.id))
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.add_space(gutter);
                        ui.vertical(|ui| {
                            ui.set_width(line_width.min(ui.available_width()).max(1.0));
                            ui.add_space(if playing.timed_lyrics.is_empty() {
                                28.
                            } else {
                                (ui.available_height() * 0.29).clamp(26., 220.)
                            });
                            if !playing.lyrics_status.is_empty() {
                                ui.weak(&playing.lyrics_status);
                            }
                            if playing.timed_lyrics.is_empty() && playing.media.lyrics.is_empty() {
                                search = ui
                                    .add_enabled(
                                        playing.lyrics_lookup.is_none(),
                                        egui::Button::new("Search online"),
                                    )
                                    .clicked();
                            }
                            seek = lines(ui, playing, true);
                            ui.add_space(135.);
                        });
                    });
                });
        });
        if let Some(position) = seek {
            self.seek(position, ctx);
        }
        if search {
            self.lookup_lyrics(ctx);
        }
    }
}

fn active_line(timed: &[(Duration, String)], position: Duration) -> Option<usize> {
    timed
        .partition_point(|(stamp, _)| *stamp <= position)
        .checked_sub(1)
}

pub(super) fn lines(ui: &mut egui::Ui, playing: &Playing, expanded: bool) -> Option<Duration> {
    // The side panel preview grows with the panel but stays a reading size,
    // not the small list font.
    let (font_size, spacing) = if expanded {
        ((ui.available_width() * 0.055).clamp(26.0, 44.0), 17.0)
    } else {
        ((ui.available_width() * 0.06).clamp(16.0, 20.0), 9.0)
    };
    ui.spacing_mut().item_spacing.y = spacing;
    if playing.timed_lyrics.is_empty() {
        if !playing.media.lyrics.is_empty() {
            ui.label(
                RichText::new(&playing.media.lyrics)
                    .size(font_size)
                    .line_height(Some(font_size * 1.45)),
            );
        } else if playing.lyrics_status.is_empty() {
            ui.weak("No local lyrics found. Use Search to look online.");
        }
        return None;
    }

    let current = active_line(&playing.timed_lyrics, playing.sink.get_pos());
    let id = ui.id().with(("follow-line", playing.id));
    let changed = ui.data_mut(|data| {
        let previous = data.get_temp::<usize>(id);
        if previous != current {
            if let Some(index) = current {
                data.insert_temp(id, index);
            } else {
                data.remove::<usize>(id);
            }
        }
        previous != current
    });
    let mut seek = None;
    for (index, (stamp, line)) in playing.timed_lyrics.iter().enumerate() {
        let active = Some(index) == current;
        let mut text = RichText::new(line)
            .size(font_size)
            .line_height(Some(font_size * 1.25));
        if !active {
            let past = current.is_some_and(|at| index < at);
            text = text.color(if expanded && !past {
                ui.visuals()
                    .text_color()
                    .lerp_to_gamma(ui.visuals().panel_fill, 0.20)
            } else {
                ui.visuals().weak_text_color()
            });
        }
        if active {
            text = text.strong().color(ui.visuals().selection.stroke.color);
        }
        let row = ui.add(egui::Label::new(text).wrap().sense(egui::Sense::click()));
        if changed && (active || (index == 0 && current.is_none())) {
            row.scroll_to_me(Some(egui::Align::Center));
        }
        if expanded && (active || row.hovered() || row.has_focus()) {
            let marker = egui::Rect::from_center_size(
                row.rect.left_center() - egui::vec2(14., 0.),
                egui::vec2(4., font_size * 0.85),
            );
            ui.painter()
                .rect_filled(marker, 2., ui.visuals().selection.stroke.color);
        }
        if row.clicked() {
            seek = Some(*stamp);
        }
        row.on_hover_ui(|ui| {
            ui.label(format!("Jump to {}", time(*stamp)));
        });
    }
    seek
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_tracks_seeks_and_exact_boundaries() {
        let timed = library::timed_lyrics("[00:05]First\n[00:12]Second");
        for (seconds, expected) in [
            (0, None),
            (5, Some(0)),
            (12, Some(1)),
            (8, Some(0)),
            (2, None),
        ] {
            assert_eq!(active_line(&timed, Duration::from_secs(seconds)), expected);
        }
    }
}
