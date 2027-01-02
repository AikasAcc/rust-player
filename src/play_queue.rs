use crate::{Player, Track, TrackId, track_open};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    id: u64,
    track: TrackId,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<PathBuf>,
}

#[derive(Debug)]
pub(super) enum LoadError {
    /// No queue has been saved yet. This is a normal first start, not a
    /// corrupt file, so it must not trigger the backup path.
    Missing,
    Invalid(String),
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PlayQueue {
    entries: VecDeque<Entry>,
    next_id: u64,
    #[serde(skip)]
    pub(crate) current_search: Option<TrackId>,
    #[serde(skip)]
    pub(crate) resume_search: Option<TrackId>,
}

impl PlayQueue {
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Err(LoadError::Missing),
            Err(error) => return Err(LoadError::Invalid(error.to_string())),
        };
        let mut queue: Self = serde_json::from_slice(&bytes)
            .map_err(|error| LoadError::Invalid(error.to_string()))?;
        // Search rows are self-contained service entries, never local file paths.
        queue.entries.retain(|e| {
            e.source.as_deref().is_none_or(|path| {
                track_open::embedded_path(path) && crate::stream::media(path).is_some()
            })
        });
        for e in &mut queue.entries {
            if e.source.is_some() {
                e.track = TrackId(rand::random());
            }
        }
        let mut seen = std::collections::HashSet::with_capacity(queue.entries.len());
        let mut highest = 0;
        for entry in &queue.entries {
            if !seen.insert(entry.id) {
                queue.renumber();
                return Ok(queue);
            }
            highest = highest.max(entry.id);
        }
        queue.next_id = queue.next_id.max(highest.saturating_add(1));
        if queue.next_id == u64::MAX {
            queue.renumber();
        }
        Ok(queue)
    }

    fn renumber(&mut self) {
        for (index, entry) in self.entries.iter_mut().enumerate() {
            entry.id = index as u64;
        }
        self.next_id = self.entries.len() as u64;
    }

    pub fn push(&mut self, track: TrackId, title: String) {
        self.push_entry(track, title, None);
    }

    fn push_entry(&mut self, track: TrackId, title: String, source: Option<PathBuf>) {
        // Load establishes a high water mark. Moving or removing rows cannot
        // invalidate it, so bulk insertion no longer scans every preceding ID.
        if self.next_id == u64::MAX {
            self.renumber();
        }
        let id = self.next_id;
        self.entries.push_back(Entry {
            id,
            track,
            title,
            source,
        });
        self.next_id += 1;
    }

    pub(crate) fn push_search(&mut self, source: PathBuf, title: String) {
        // Each occurrence has its own identity, even for consecutive repeats.
        self.push_entry(TrackId(rand::random()), title, Some(source));
    }

    pub(crate) fn search_path(&self, id: TrackId) -> Option<&Path> {
        self.entries
            .iter()
            .find(|e| e.track == id)?
            .source
            .as_deref()
    }

    pub(crate) fn take_search(&mut self, id: TrackId) -> Option<PathBuf> {
        let index = self
            .entries
            .iter()
            .position(|e| e.track == id && e.source.is_some())?;
        self.entries.remove(index)?.source
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(crate) fn promote_tail(&mut self, count: usize) {
        if count <= self.entries.len() {
            self.entries.rotate_right(count);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn next(&self) -> Option<(u64, TrackId)> {
        self.entries.front().map(|entry| (entry.id, entry.track))
    }

    pub fn take(&mut self, id: u64) -> Option<TrackId> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        self.entries.remove(index).map(|entry| entry.track)
    }

    fn position(&self, id: u64) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    fn move_to(&mut self, id: u64, position: usize) {
        if position <= self.entries.len()
            && let Some(from) = self.position(id)
            && let Some(entry) = self.entries.remove(from)
        {
            self.entries.insert(position.min(self.entries.len()), entry);
        }
    }

    pub fn retain(&mut self, keep: impl Fn(TrackId) -> bool) {
        self.entries.retain(|e| e.source.is_some() || keep(e.track));
    }

    /// Stable IDs held in the added section, for fresh metadata lookups.
    pub fn queued_tracks(&self) -> Vec<TrackId> {
        self.entries.iter().map(|entry| entry.track).collect()
    }

    /// Refresh stored labels from freshly indexed metadata. A track without
    /// metadata keeps its label so a transient index gap cannot blank the UI.
    /// Returns whether anything changed, so the caller can persist only then.
    pub fn refresh_titles(&mut self, titles: &HashMap<TrackId, String>) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            if let Some(title) = titles.get(&entry.track)
                && *title != entry.title
            {
                entry.title.clone_from(title);
                changed = true;
            }
        }
        changed
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum QueueRow {
    Added(u64),
    Playlist(Track),
}

impl QueueRow {
    fn same_section(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

enum QueueEdit {
    Play(TrackId, track_open::Then),
    Remove(QueueRow),
    Move(QueueRow, usize),
}

/// Drag targets are row indices captured before the dragged row is removed.
/// Removing an earlier row shifts the target one to the left, so compensate to
/// keep dropping consistently *before* the target row. The context menu passes
/// post-removal indices already and therefore uses `Move` unchanged.
fn drop_target(from: Option<usize>, target: usize) -> usize {
    match from {
        Some(from) if from < target => target - 1,
        _ => target,
    }
}

impl Player {
    pub(super) fn clear_order(&mut self) {
        self.play_queue.resume_search = None;
        self.play_queue.current_search = None;
        self.order_list = None;
        self.order.clear();
        self.cursor = usize::MAX;
        self.queue_order_edited = false;
    }

    /// Identity of the current order entry. Locations can move on a reorder;
    /// the ID does not.
    pub(super) fn order_id(&self) -> Option<TrackId> {
        self.order.get(self.cursor).copied()
    }

    pub(super) fn adjacent_cursor(&self, offset: isize) -> Option<usize> {
        // A removed anchor can leave remaining playlist entries before any cursor.
        let target = if self.cursor == usize::MAX && offset == 1 {
            0
        } else {
            self.cursor.checked_add_signed(offset)?
        };
        (target < self.order.len()).then_some(target)
    }

    /// Explicit queue entries, front first. Entries whose track left the
    /// library are dropped with the result instead of being tried.
    pub(super) fn queue_candidates(&self, request: &mut track_open::Request) {
        for entry in &self.play_queue.entries {
            if let Some(path) = &entry.source {
                request.add_search_candidate(entry.track, entry.id, path);
            } else if self.library.locate(entry.track).is_none() {
                request.drop_stale_queue_entry(entry.id);
            } else {
                self.add_candidate(
                    request,
                    entry.track,
                    track_open::Then::Queued(entry.id),
                    "Skipped queued track",
                );
            }
        }
    }

    pub(super) fn queue_count(&self) -> usize {
        self.play_queue.entries.len() + self.order.len() - self.upcoming_start()
    }

    fn upcoming_start(&self) -> usize {
        self.cursor
            .checked_add(1)
            .unwrap_or_default()
            .min(self.order.len())
    }

    /// Current position of a dragged row, before any removal happens.
    fn row_position(&self, row: QueueRow) -> Option<usize> {
        match row {
            QueueRow::Added(id) => self.play_queue.position(id),
            QueueRow::Playlist(entry) if self.order_list == Some(entry.0) => self
                .order
                .iter()
                .position(|&id| self.library.track_id(entry) == Some(id)),
            QueueRow::Playlist(_) => None,
        }
    }

    pub(super) fn queue_panel(&mut self, ui: &mut egui::Ui) {
        let show_art = self.library.queue_artwork;
        let start = self.upcoming_start();
        let added = self.play_queue.entries.len();
        let count = added + self.order.len() - start;
        let repeat = self.library.repeat;
        let mut edit = None;
        ui.vertical(|ui| {
            if repeat == crate::gapless_ui::Repeat::One && self.playing.is_some() {
                ui.weak("Repeat One plays the current song again after any added tracks.");
            } else if repeat == crate::gapless_ui::Repeat::All && self.order_list.is_some() {
                ui.weak("The playlist repeats after this pass.");
            }
            if count == 0 {
                let polished = crate::ui::polish::enabled(ui);
                ui.add_space(if polished {
                    (ui.available_height() * 0.16).clamp(12., 74.)
                } else {
                    22.
                });
                ui.vertical_centered(|ui| {
                    if polished {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(94., 76.), egui::Sense::hover());
                        let p = ui.painter();
                        let v = ui.visuals();
                        let c = v.selection.stroke.color;
                        for n in (0..3).rev() {
                            let y = n as f32;
                            let tile = egui::Rect::from_center_size(
                                r.center() + egui::vec2(0., 6. - 8. * y),
                                egui::vec2(72. - 12. * y, 48.),
                            );
                            p.rect(
                                tile,
                                8.,
                                v.window_fill.lerp_to_gamma(c, 0.07 + 0.07 * y),
                                egui::Stroke::new(1.0_f32, c.gamma_multiply(0.35)),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let center = r.center() + egui::vec2(0., 6.);
                        for (i, h) in [5., 10., 7., 14., 9., 6., 11., 6., 4.]
                            .into_iter()
                            .enumerate()
                        {
                            let x = center.x + (i as f32 - 4.) * 5.;
                            p.rect_filled(
                                egui::Rect::from_center_size(
                                    egui::pos2(x, center.y),
                                    egui::vec2(2.5, h * 2.),
                                ),
                                1.25,
                                c,
                            );
                        }
                    } else {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(36.0, 30.0), egui::Sense::hover());
                        let pen = egui::Stroke::new(2.0_f32, ui.visuals().weak_text_color());
                        for (i, width) in [30.0, 21.0, 12.0].into_iter().enumerate() {
                            ui.painter().hline(
                                rect.left()..=rect.left() + width,
                                rect.top() + 5.0 + 8.0 * i as f32,
                                pen,
                            );
                        }
                        let center = rect.right_bottom() - egui::vec2(7.0, 10.0);
                        let accent =
                            egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color);
                        ui.painter()
                            .hline(center.x - 5.0..=center.x + 5.0, center.y, accent);
                        ui.painter()
                            .vline(center.x, center.y - 5.0..=center.y + 5.0, accent);
                    }
                    ui.strong(if self.playing.is_some() {
                        "End of queue"
                    } else {
                        "Queue is empty"
                    });
                    if polished {
                        ui.weak("Right-click a song to add it here.");
                    } else {
                        ui.weak("Right-click a track and choose Add to Play Queue.");
                    }
                });
                return;
            }
            let height = ui.text_style_height(&egui::TextStyle::Body)
                + ui.text_style_height(&egui::TextStyle::Small)
                + 9.0;
            let height = if show_art { height.max(36.0) } else { height };
            let added_header = usize::from(added > 0);
            let playlist_header = usize::from(count > added);
            egui::ScrollArea::vertical()
                .id_salt("desk queue")
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    height,
                    count + added_header + playlist_header,
                    |ui, rows| {
                        for display_index in rows {
                            let section = if display_index == 0 && added_header != 0 {
                                Some(format!("Play next  ·  {added}"))
                            } else if display_index == added + added_header && playlist_header != 0
                            {
                                Some(format!("From the playlist  ·  {}", count - added))
                            } else {
                                None
                            };
                            if let Some(section) = section {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), height),
                                    egui::Sense::hover(),
                                );
                                ui.painter().text(
                                    rect.left_bottom() - egui::vec2(0.0, 3.0),
                                    egui::Align2::LEFT_BOTTOM,
                                    section,
                                    egui::TextStyle::Small.resolve(ui.style()),
                                    ui.visuals().weak_text_color(),
                                );
                                continue;
                            }
                            let index = display_index
                                - added_header
                                - usize::from(display_index > added + added_header);
                            let (row, position, section_start, section_end, title) =
                                if index < added {
                                    let entry = &self.play_queue.entries[index];
                                    (
                                        QueueRow::Added(entry.id),
                                        index,
                                        0,
                                        added,
                                        std::borrow::Cow::Borrowed(entry.title.as_str()),
                                    )
                                } else {
                                    let Some(list) = self.order_list else {
                                        continue;
                                    };
                                    let position = start + index - added;
                                    let Some(id) = self.order.get(position).copied() else {
                                        continue;
                                    };
                                    let Some((_, track)) = self.library.locate(id) else {
                                        continue;
                                    };
                                    let title = self
                                        .views
                                        .get(&list)
                                        .and_then(|view| view.tracks.get(track))
                                        .map(|info| std::borrow::Cow::Borrowed(info.title.as_str()))
                                        .unwrap_or_else(|| {
                                            crate::file_title(
                                                &self.library.playlists[list].tracks[track],
                                            )
                                            .into()
                                        });
                                    (
                                        QueueRow::Playlist((list, track)),
                                        position,
                                        start,
                                        self.order.len(),
                                        title,
                                    )
                                };
                            let (location, source) = match row {
                                QueueRow::Added(_) => {
                                    let entry = &self.play_queue.entries[index];
                                    (self.library.locate(entry.track), entry.source.as_deref())
                                }
                                QueueRow::Playlist(track) => (Some(track), None),
                            };
                            let Some(path) = source.or_else(|| {
                                location.map(|(list, i)| {
                                    self.library.playlists[list].tracks[i].as_path()
                                })
                            }) else {
                                continue;
                            };
                            let metadata =
                                location.and_then(|(list, i)| self.views.get(&list)?.tracks.get(i));
                            let song = source.and_then(crate::stream::media);
                            let artist = metadata
                                .map(|info| info.artist.as_str())
                                .or_else(|| song.as_ref().map(|s| s.artist.as_str()))
                                .unwrap_or_default();
                            let duration = metadata
                                .and_then(|info| info.duration)
                                .or_else(|| song.as_ref().and_then(|s| s.duration))
                                .map(crate::time);
                            let title = metadata.map_or(title.as_ref(), |info| info.title.as_str());
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), height),
                                egui::Sense::hover(),
                            );
                            let response = ui
                                .interact(rect, ui.id().with(row), egui::Sense::click_and_drag())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    format!("Play from queue: {title}"),
                                )
                            });
                            if response.clicked() {
                                // Preserve the existing order, including shuffle and manual edits.
                                // Explicit entries are consumed by their unique queue ID.
                                let (id, then) = match row {
                                    QueueRow::Added(entry) => (
                                        self.play_queue.entries[index].track,
                                        track_open::Then::Queued(entry),
                                    ),
                                    QueueRow::Playlist(_) => {
                                        (self.order[position], track_open::Then::Cursor(position))
                                    }
                                };
                                edit = Some(QueueEdit::Play(id, then));
                            }
                            let painter =
                                ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                            let muted = ui.visuals().weak_text_color();
                            let small = egui::TextStyle::Small.resolve(ui.style());
                            let body = egui::TextStyle::Body.resolve(ui.style());
                            let t = crate::ui::navigation::hover(ui, &response);
                            if t > 0. {
                                painter.rect_filled(
                                    rect,
                                    6.,
                                    ui.visuals()
                                        .widgets
                                        .hovered
                                        .bg_fill
                                        .gamma_multiply(t * 0.68),
                                );
                            }
                            if response.hovered() || response.dragged() {
                                for col in [5., 9.] {
                                    for y in [-4., 0., 4.] {
                                        painter.circle_filled(
                                            rect.left_center() + egui::vec2(col, y),
                                            1.1,
                                            muted,
                                        );
                                    }
                                }
                            } else {
                                painter.text(
                                    rect.left_center()
                                        + egui::vec2(if count >= 1000 { 14. } else { 9. }, 0.),
                                    egui::Align2::CENTER_CENTER,
                                    (index + 1).to_string(),
                                    egui::FontId::proportional(10.),
                                    muted.gamma_multiply(0.85),
                                );
                            }
                            if response.hovered() && !response.dragged() {
                                response.clone().on_hover_ui(|ui| {
                                    ui.label(title);
                                    if !artist.is_empty() {
                                        ui.weak(artist);
                                    }
                                });
                            }
                            let mut label = rect.left_center()
                                + egui::vec2(if count >= 1000 { 32. } else { 22. }, 0.0);
                            if show_art {
                                let side = (height - 6.0).min(36.0);
                                let cover = egui::Rect::from_center_size(
                                    label + egui::vec2(side * 0.5, 0.0),
                                    egui::Vec2::splat(side),
                                );

                                if let Some(texture) = self.thumbs.get(ui.ctx(), path) {
                                    egui::Image::new((texture, cover.size()))
                                        .corner_radius(4)
                                        .paint_at(ui, cover);
                                } else {
                                    crate::ui::polish::print_cover(&painter, cover, title);
                                }
                                label.x += side + 7.0;
                            }
                            let mut label_clip = rect;
                            if let Some(duration) = &duration {
                                painter.text(
                                    rect.right_center() - egui::vec2(3.0, 0.0),
                                    egui::Align2::RIGHT_CENTER,
                                    duration,
                                    small.clone(),
                                    muted,
                                );
                                label_clip.max.x -= 43.0;
                            }
                            let align = if artist.is_empty() {
                                egui::Align2::LEFT_CENTER
                            } else {
                                egui::Align2::LEFT_BOTTOM
                            };
                            let line = |text: &str, align: egui::Align2, font, color| {
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    text.to_owned(),
                                    font,
                                    color,
                                );
                                job.wrap.max_width = (label_clip.right() - label.x).max(1.);
                                job.wrap.max_rows = 1;
                                job.wrap.break_anywhere = true;
                                let galley = ui.painter().layout_job(job);
                                crate::paint_cell(
                                    ui.painter(),
                                    label_clip,
                                    align.anchor_size(label, galley.size()).min,
                                    galley,
                                    color,
                                );
                            };
                            line(title, align, body, ui.visuals().text_color());
                            if !artist.is_empty() {
                                line(artist, egui::Align2::LEFT_TOP, small, muted);
                            }
                            response.dnd_set_drag_payload(row);
                            if let Some(source) = response.dnd_hover_payload::<QueueRow>()
                                && *source != row
                                && source.same_section(row)
                            {
                                ui.painter().rect_stroke(
                                    response.rect,
                                    3.0,
                                    ui.visuals().selection.stroke,
                                    egui::StrokeKind::Inside,
                                );
                                if response.dnd_release_payload::<QueueRow>().is_some() {
                                    let target = drop_target(self.row_position(*source), position);
                                    edit = Some(QueueEdit::Move(*source, target));
                                }
                            }
                            response.context_menu(|ui| {
                                crate::ui::navigation::menu(ui);
                                if ui
                                    .add_enabled(
                                        position > section_start,
                                        egui::Button::new("Move to top"),
                                    )
                                    .clicked()
                                {
                                    edit = Some(QueueEdit::Move(row, section_start));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        position + 1 < section_end,
                                        egui::Button::new("Move to bottom"),
                                    )
                                    .clicked()
                                {
                                    edit = Some(QueueEdit::Move(row, section_end - 1));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        position > section_start,
                                        egui::Button::new("Move up"),
                                    )
                                    .clicked()
                                {
                                    edit = Some(QueueEdit::Move(row, position - 1));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        position + 1 < section_end,
                                        egui::Button::new("Move down"),
                                    )
                                    .clicked()
                                {
                                    edit = Some(QueueEdit::Move(row, position + 1));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Remove from queue").clicked() {
                                    edit = Some(QueueEdit::Remove(row));
                                    ui.close();
                                }
                            });
                        }
                    },
                );
        });
        let Some(edit) = edit else { return };
        let (row, destination) = match edit {
            QueueEdit::Play(id, then) => {
                let mut request = track_open::Request::new(track_open::Exhausted::Report);
                self.add_candidate(&mut request, id, then, "Could not play queued track");
                self.request_open(request, ui.ctx());
                return;
            }
            QueueEdit::Remove(row) => (row, None),
            QueueEdit::Move(row, position) => (row, Some(position)),
        };
        let added_row = matches!(row, QueueRow::Added(_));
        match row {
            QueueRow::Added(id) => {
                if let Some(position) = destination {
                    self.play_queue.move_to(id, position);
                } else {
                    self.play_queue.take(id);
                }
            }
            QueueRow::Playlist((list, track)) if self.order_list == Some(list) => {
                if let Some(offset) = self.order[start..]
                    .iter()
                    .position(|&queued| self.library.track_id((list, track)) == Some(queued))
                {
                    let track = self.order.remove(start + offset);
                    if let Some(position) = destination {
                        self.order.insert(position, track);
                    }
                    self.queue_order_edited = true;
                }
            }
            _ => {}
        }
        if added_row {
            self.save_queue();
        }
        self.refresh_gapless();
    }
}

#[cfg(test)]
mod tests {
    use super::{LoadError, PlayQueue, TrackId, drop_target};
    use std::collections::HashMap;

    #[test]
    fn bulk_queue_keeps_duplicate_tracks_addressable() {
        let mut q = PlayQueue::default();
        for i in 0..100_000 {
            q.push(TrackId(i % 37), String::new());
        }
        assert_eq!(q.take(99_999), Some(TrackId(99_999 % 37)));
        q.push(TrackId(1), String::new());
        assert_eq!(q.entries.back().unwrap().id, 100_000);
        assert_eq!(q.len(), 100_000);
    }

    #[test]
    fn duplicate_saved_ids_are_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let mut q = PlayQueue::default();
        q.push(TrackId(1), "One".into());
        q.push(TrackId(2), "Two".into());
        q.entries[1].id = q.entries[0].id;
        std::fs::write(&path, serde_json::to_vec(&q).unwrap()).unwrap();
        let loaded = PlayQueue::load(&path).unwrap();
        assert_ne!(loaded.entries[0].id, loaded.entries[1].id);
    }

    #[test]
    fn a_missing_queue_file_is_not_reported_as_corrupt() {
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            PlayQueue::load(&directory.path().join("queue.json")),
            Err(LoadError::Missing)
        ));
    }

    #[test]
    fn a_drop_before_the_source_keeps_its_target_index() {
        assert_eq!(drop_target(Some(3), 1), 1);
        assert_eq!(drop_target(Some(1), 1), 1);
        assert_eq!(drop_target(None, 2), 2);
    }

    #[test]
    fn a_drop_after_the_source_shifts_the_target_left() {
        assert_eq!(drop_target(Some(0), 2), 1);
        assert_eq!(drop_target(Some(1), 3), 2);
    }

    #[test]
    fn a_dropped_row_lands_before_the_target() {
        let mut queue = PlayQueue::default();
        queue.push(TrackId(1), "A".into());
        queue.push(TrackId(2), "B".into());
        queue.push(TrackId(3), "C".into());
        let a = queue.next().unwrap().0;
        let c = queue.entries[2].id;
        // Drag A onto C: from 0, target 2 becomes insert index 1.
        queue.move_to(a, drop_target(Some(0), 2));
        let titles: Vec<_> = queue.entries.iter().map(|entry| entry.track.0).collect();
        assert_eq!(titles, vec![2, 1, 3]);
        assert_eq!(c, queue.entries[2].id);
    }

    #[test]
    fn queue_round_trips_and_prunes_stale_tracks() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("queue.json");
        let mut queue = PlayQueue::default();
        queue.push(TrackId(1), "A".into());
        queue.push(TrackId(2), "B".into());
        std::fs::write(&path, serde_json::to_vec(&queue).unwrap()).unwrap();

        let mut loaded = PlayQueue::load(&path).unwrap();
        assert_eq!(loaded.next(), queue.next());
        loaded.retain(|id| id != TrackId(1));
        assert_eq!(loaded.next().unwrap().1, TrackId(2));
        queue.push(TrackId(3), "C".into());
        assert_ne!(queue.next().unwrap().0, loaded.next().unwrap().0);
    }

    #[test]
    fn load_repairs_a_stale_next_id() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("queue.json");
        let mut queue = PlayQueue::default();
        queue.push(TrackId(7), "A".into());
        let bytes = serde_json::to_vec(&queue).unwrap().to_vec();
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["next_id"] = serde_json::json!(0);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

        let mut loaded = PlayQueue::load(&path).unwrap();
        let existing = loaded.next().unwrap().0;
        loaded.push(TrackId(8), "B".into());
        assert_ne!(loaded.entries[1].id, existing);
    }

    #[test]
    fn a_saturated_saved_id_is_renumbered_before_the_next_push() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("queue.json");
        let mut queue = PlayQueue::default();
        queue.push(TrackId(1), "A".into());
        let bytes = serde_json::to_vec(&queue).unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["entries"][0]["id"] = serde_json::json!(u64::MAX);
        value["next_id"] = serde_json::json!(u64::MAX);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

        let mut loaded = PlayQueue::load(&path).unwrap();
        loaded.push(TrackId(2), "B".into());
        let ids: Vec<_> = loaded.entries.iter().map(|entry| entry.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert_eq!(ids, vec![0, 1]);
    }

    #[test]
    fn fresh_metadata_refreshes_stored_titles_and_reports_the_change() {
        let mut queue = PlayQueue::default();
        queue.push(TrackId(1), "Old title".into());
        queue.push(TrackId(2), "Second".into());
        let id = queue.next().unwrap().0;
        let titles = HashMap::from([(TrackId(1), "New title".to_string())]);

        assert_eq!(queue.queued_tracks(), vec![TrackId(1), TrackId(2)]);
        assert!(queue.refresh_titles(&titles));
        assert_eq!(queue.entries[0].id, id);
        assert_eq!(queue.entries[0].title, "New title");
        assert_eq!(queue.entries[1].title, "Second");
        assert!(!queue.refresh_titles(&titles));
    }

    #[test]
    fn missing_metadata_keeps_a_queued_title() {
        let mut queue = PlayQueue::default();
        queue.push(TrackId(1), "Keep me".into());
        assert!(!queue.refresh_titles(&HashMap::new()));
        assert_eq!(queue.entries.front().unwrap().title, "Keep me");
        assert_eq!(queue.next(), Some((0, TrackId(1))));
    }

    #[test]
    fn reorder_and_remap_keep_duplicate_entries_independent() {
        let mut queue = PlayQueue::default();
        queue.push(TrackId(2), "First".into());
        let first = queue.next().unwrap().0;
        queue.push(TrackId(3), "Second".into());
        queue.push(TrackId(2), "First again".into());
        queue.move_to(first, 2);
        assert_eq!(queue.next().unwrap().1, TrackId(3));

        queue.retain(|id| id != TrackId(3));
        let (duplicate, track) = queue.next().unwrap();
        assert_ne!(duplicate, first);
        assert_eq!(track, TrackId(2));
        assert_eq!(queue.take(first), Some(track));
        assert_eq!(queue.next(), Some((duplicate, track)));
        assert_eq!(queue.take(duplicate), Some(track));
        assert!(queue.is_empty());
    }
}
