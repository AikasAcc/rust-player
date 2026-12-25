use crate::album_tree::{self, Entry, PRESETS, Row, Selection};
use crate::*;

enum Action {
    Toggle(String),
    Select(Selection),
    Play(Selection),
    Queue(Selection),
    NewPlaylist(Selection, String),
    AddTo(Selection, usize),
}

impl Player {
    /// Levels of the album list being drawn.
    fn album_format(&self) -> &str {
        self.album_format_override
            .as_deref()
            .unwrap_or(&self.library.album_list_format)
    }

    fn album_format_mut(&mut self) -> &mut String {
        match &mut self.album_format_override {
            Some(format) => format,
            None => &mut self.library.album_list_format,
        }
    }

    /// Draws a further album list of the free layout with its own state and
    /// levels. Its state stands in for the shared one while it is drawn.
    pub(crate) fn album_list_instance(&mut self, ui: &mut egui::Ui, id: u32, format: &mut String) {
        let mut state = self.album_lists.remove(&id).unwrap_or_default();
        std::mem::swap(&mut self.album_list, &mut state);
        self.album_format_override = Some(std::mem::take(format));
        self.album_list_view(ui);
        *format = self.album_format_override.take().unwrap_or_default();
        std::mem::swap(&mut self.album_list, &mut state);
        self.album_lists.insert(id, state);
    }

    /// Lists whose tracks make up the album list: ordinary playlists only,
    /// since Favorites and smart playlists repeat tracks found elsewhere.
    fn album_list_sources(&self) -> Vec<usize> {
        (0..self.library.playlists.len())
            .filter(|&list| {
                let playlist = &self.library.playlists[list];
                Some(list) != self.library.favorites
                    && playlist.smart_query.is_none()
                    && !playlist.album_list
            })
            .collect()
    }

    /// Starts a rebuild once every source playlist is indexed and the
    /// library or the view expression changed since the last build.
    fn refresh_album_list(&mut self, ctx: &egui::Context) {
        self.album_list.finish_build();
        if self.album_list.pending.is_some() {
            return;
        }
        let sources = self.album_list_sources();
        let mut waiting = false;
        for &list in &sources {
            let indexed = self.views.get(&list).map_or(0, |view| view.tracks.len());
            if indexed < self.library.playlists[list].tracks.len() {
                self.request_index(list, ctx);
                waiting = true;
            }
        }
        if waiting {
            return;
        }
        let total: usize = sources
            .iter()
            .map(|&list| self.library.playlists[list].tracks.len())
            .sum();
        let generation = self
            .library_generation
            .wrapping_mul(1_000_003)
            .wrapping_add(total as u64)
            .wrapping_add((self.library.playlists.len() as u64) << 40);
        let format = self.album_format().to_owned();
        if self.album_list.built_for.as_ref() == Some(&(format.clone(), generation)) {
            return;
        }
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for list in sources {
            let Some(view) = self.views.get(&list) else {
                continue;
            };
            let playlist = &self.library.playlists[list];
            for (index, (path, info)) in playlist.tracks.iter().zip(&view.tracks).enumerate() {
                if seen.insert(library::path_key(path)) {
                    let entry = Entry {
                        list,
                        index,
                        path: path.clone(),
                    };
                    items.push((entry, info.clone()));
                }
            }
        }
        self.album_list.start_build(format, generation, items, ctx);
    }

    pub(crate) fn album_list_panel(&mut self, root: &mut egui::Ui) {
        egui::CentralPanel::default().show_inside(root, |ui| {
            crate::ui::navigation::transition(ui, "album tree");
            self.album_list_view(ui)
        });
    }

    /// The album list tree with its view menu.
    pub(crate) fn album_list_view(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        self.refresh_album_list(ctx);
        let mut actions = Vec::new();
        let mut format_changed = false;
        self.album_list_contents(ui, &mut actions, &mut format_changed);
        if format_changed {
            self.save();
        }
        for action in actions {
            self.run_album_list_action(action, ctx);
        }
    }

    fn album_list_contents(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<Action>,
        format_changed: &mut bool,
    ) {
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("Album list").strong().size(23.0));
                match &self.album_list.tree {
                    Some(tree) => ui.weak(format!("{} tracks", tree.entries.len())),
                    None => ui.weak("Reading tags…"),
                };
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                *format_changed |= self.album_list_view_menu(ui);
            });
        });
        if self.album_list.custom {
            ui.horizontal(|ui| {
                ui.label("Levels");
                let edit = ui
                    .add(
                        egui::TextEdit::singleline(self.album_format_mut())
                            .desired_width(f32::INFINITY)
                            .hint_text(album_tree::DEFAULT_FORMAT),
                    )
                    .on_hover_text(
                        "Title-format expressions separated by |. Each one is a level; \
                         the last one labels the tracks.",
                    );
                *format_changed |= edit.lost_focus();
            });
        }
        if let Some(error) = &self.album_list.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        let Some(tree) = &self.album_list.tree else {
            ui.spinner();
            return;
        };
        if tree.entries.is_empty() {
            ui.weak("Add music to a playlist and it appears here, grouped by artist and album.");
            return;
        }
        let rows = album_tree::rows(tree, &self.album_list.expanded);
        let playlists: Vec<(usize, String)> = self
            .library
            .sidebar_playlists()
            .into_iter()
            .filter(|&list| {
                let playlist = &self.library.playlists[list];
                playlist.smart_query.is_none() && Some(list) != self.library.favorites
            })
            .map(|list| (list, self.library.playlists[list].name.clone()))
            .collect();
        let row_height = ui.spacing().interact_size.y;
        let selected = self.album_list.selected.clone();
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            row_height,
            rows.len(),
            |ui, range| {
                for row in &rows[range] {
                    let (depth, selection, label, count, open) = match row {
                        Row::Group {
                            depth,
                            key,
                            node,
                            open,
                        } => (
                            *depth,
                            Selection::Group(key.clone()),
                            node.label.as_str(),
                            Some(node.count),
                            Some(*open),
                        ),
                        Row::Leaf {
                            depth,
                            label,
                            entry,
                        } => (*depth, Selection::Track(*entry), *label, None, None),
                    };
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Sense::click(),
                    );
                    let visuals = ui.visuals();
                    if selected.as_ref() == Some(&selection) {
                        ui.painter()
                            .rect_filled(rect, 3.0, visuals.selection.bg_fill);
                    } else if response.hovered() {
                        ui.painter()
                            .rect_filled(rect, 3.0, visuals.widgets.hovered.weak_bg_fill);
                    }
                    let x = rect.left() + 6.0 + depth as f32 * 16.0;
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let color = visuals.text_color();
                    if let Some(open) = open {
                        ui.painter().text(
                            egui::pos2(x, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            if open { "▾" } else { "▸" },
                            font.clone(),
                            color,
                        );
                    }
                    let count_text = count.map(|count| count.to_string());
                    let count_width = count_text.as_ref().map_or(0.0, |text| {
                        ui.painter()
                            .text(
                                egui::pos2(rect.right() - 8.0, rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                text,
                                font.clone(),
                                visuals.weak_text_color(),
                            )
                            .width()
                            + 16.0
                    });
                    let text_left = x + if open.is_some() { 16.0 } else { 4.0 };
                    let width = (rect.right() - count_width - text_left).max(10.0);
                    let galley = ui
                        .painter()
                        .layout(label.to_owned(), font, color, f32::INFINITY);
                    let clip = egui::Rect::from_min_max(
                        egui::pos2(text_left, rect.top()),
                        egui::pos2(text_left + width, rect.bottom()),
                    );
                    ui.painter().with_clip_rect(clip).galley(
                        egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
                        galley.clone(),
                        color,
                    );
                    let response = if galley.size().x > width {
                        response.on_hover_text(label)
                    } else {
                        response
                    };
                    if response.double_clicked() {
                        actions.push(Action::Play(selection.clone()));
                    } else if response.clicked() {
                        if let Selection::Group(key) = &selection {
                            actions.push(Action::Toggle(key.clone()));
                        }
                        actions.push(Action::Select(selection.clone()));
                    }
                    response.context_menu(|ui| {
                        if ui.button("Play").clicked() {
                            actions.push(Action::Play(selection.clone()));
                            ui.close();
                        }
                        if ui.button("Add to queue").clicked() {
                            actions.push(Action::Queue(selection.clone()));
                            ui.close();
                        }
                        if ui.button("Send to new playlist").clicked() {
                            actions.push(Action::NewPlaylist(selection.clone(), label.to_owned()));
                            ui.close();
                        }
                        ui.menu_button("Add to playlist", |ui| {
                            for (list, name) in &playlists {
                                if ui.button(name).clicked() {
                                    actions.push(Action::AddTo(selection.clone(), *list));
                                    ui.close();
                                }
                            }
                        });
                    });
                }
            },
        );
    }

    fn album_list_view_menu(&mut self, ui: &mut egui::Ui) -> bool {
        let current = self.album_format().trim();
        let current = if current.is_empty() {
            album_tree::DEFAULT_FORMAT
        } else {
            current
        };
        let preset = PRESETS.iter().find(|(_, format)| *format == current);
        let label = match (self.album_list.custom, preset) {
            (false, Some((name, _))) => *name,
            _ => "Custom",
        };
        let mut changed = false;
        egui::ComboBox::from_id_salt("album list view")
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (name, format) in PRESETS {
                    if ui.selectable_label(label == *name, *name).clicked() {
                        *self.album_format_mut() = if *format == album_tree::DEFAULT_FORMAT {
                            String::new()
                        } else {
                            (*format).to_owned()
                        };
                        self.album_list.custom = false;
                        self.album_list.expanded.clear();
                        changed = true;
                    }
                }
                if ui.selectable_label(label == "Custom", "Custom…").clicked() {
                    if self.album_format().is_empty() {
                        *self.album_format_mut() = album_tree::DEFAULT_FORMAT.to_owned();
                    }
                    self.album_list.custom = true;
                }
            });
        ui.weak("View");
        changed
    }

    fn run_album_list_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Toggle(key) => {
                if !self.album_list.expanded.remove(&key) {
                    self.album_list.expanded.insert(key);
                }
            }
            Action::Select(selection) => self.album_list.selected = Some(selection),
            Action::Play(selection) => {
                let paths = self.album_list_paths(&selection);
                self.play_album_list_paths(paths, ctx);
            }
            Action::Queue(selection) => {
                let sources = self.album_list_sources_of(&selection);
                let mut by_list: Vec<(usize, Vec<usize>)> = Vec::new();
                for (list, index) in sources {
                    match by_list.last_mut() {
                        Some((last, indices)) if *last == list => indices.push(index),
                        _ => by_list.push((list, vec![index])),
                    }
                }
                for (list, indices) in by_list {
                    self.enqueue_tracks(list, &indices);
                }
            }
            Action::NewPlaylist(selection, name) => {
                let paths = self.album_list_paths(&selection);
                let count = paths.len();
                self.library.playlists.push(Playlist {
                    ids: Vec::new(),
                    name: name.clone(),
                    tracks: paths,
                    pinned: false,
                    sidebar_position: None,
                    sort: Sort::Album,
                    descending: false,
                    sort_format: String::new(),
                    smart_query: None,
                    album_list: false,
                    watch_folder: None,
                    service: None,
                    cover: Default::default(),
                });
                self.library.rebuild_locations();
                self.library_generation += 1;
                self.save();
                self.show_notice(format!("Created playlist \"{name}\" with {count} tracks."));
            }
            Action::AddTo(selection, list) => {
                let paths = self.album_list_paths(&selection);
                let count = paths.len();
                self.append_to_playlist(list, paths, ctx);
                let name = &self.library.playlists[list].name;
                self.show_notice(format!("Added {count} tracks to \"{name}\"."));
            }
        }
    }

    fn album_list_paths(&self, selection: &Selection) -> Vec<PathBuf> {
        let Some(tree) = &self.album_list.tree else {
            return Vec::new();
        };
        self.album_list
            .selected_entries(selection)
            .into_iter()
            .filter_map(|entry| tree.entries.get(entry))
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// Current playlist positions of the selection. A tree built before an
    /// edit can point at moved rows, so each position is checked by path.
    fn album_list_sources_of(&self, selection: &Selection) -> Vec<(usize, usize)> {
        let Some(tree) = &self.album_list.tree else {
            return Vec::new();
        };
        self.album_list
            .selected_entries(selection)
            .into_iter()
            .filter_map(|entry| tree.entries.get(entry))
            .filter(|entry| {
                self.library
                    .playlists
                    .get(entry.list)
                    .and_then(|playlist| playlist.tracks.get(entry.index))
                    .is_some_and(|path| library::same_path(path, &entry.path))
            })
            .map(|entry| (entry.list, entry.index))
            .collect()
    }

    pub(crate) fn append_to_playlist(
        &mut self,
        list: usize,
        paths: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        if paths.is_empty() {
            return;
        }
        self.record_edit(list);
        let first_new = self.library.playlists[list].tracks.len();
        self.library.playlists[list].tracks.extend(paths);
        self.library.rebuild_locations();
        if self.order_list == Some(list) {
            let mut extra: Vec<_> = self.library.playlists[list]
                .ids
                .iter()
                .skip(first_new)
                .copied()
                .collect();
            if self.library.shuffle {
                extra.shuffle(&mut rand::rng());
            }
            self.order.extend(extra);
        }
        self.library_generation += 1;
        self.refresh_smart_playlists(ctx);
        self.save();
    }

    /// Fills the album-list playlist with these tracks and plays the first,
    /// like foobar2000's "Library Selection" playlist.
    pub(crate) fn play_album_list_paths(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        if paths.is_empty() {
            return;
        }
        let list = match self
            .library
            .playlists
            .iter()
            .position(|playlist| playlist.album_list)
        {
            Some(list) => list,
            None => {
                self.library.playlists.push(Playlist {
                    ids: Vec::new(),
                    name: "Album list selection".into(),
                    tracks: Vec::new(),
                    pinned: false,
                    sidebar_position: None,
                    sort: Sort::Added,
                    descending: false,
                    sort_format: String::new(),
                    smart_query: None,
                    album_list: true,
                    watch_folder: None,
                    service: None,
                    cover: Default::default(),
                });
                self.library.playlists.len() - 1
            }
        };
        self.record_edit(list);
        let saved = self.previously_saved();
        let playlist = &mut self.library.playlists[list];
        playlist.tracks = paths;
        playlist.ids.clear();
        // Keep the tree's order: a sorted view would reshuffle the album.
        playlist.sort = Sort::Added;
        playlist.descending = false;
        self.views.remove(&list);
        self.indexing.remove(&list);
        self.library.rebuild_locations();
        self.save();
        self.refresh_playback_ids(saved);
        if let Some(&id) = self.library.playlists[list].ids.first() {
            self.start(id, ctx);
        }
    }
}
