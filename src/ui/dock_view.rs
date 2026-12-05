use crate::dock::{self, Kind, Tab};
use crate::*;
use egui_dock::{DockArea, DockState, NodeIndex, SurfaceIndex, TabViewer};

struct Viewer<'a> {
    player: &'a mut Player,
    background: background::Settings,
    editing: bool,
    added: Vec<(SurfaceIndex, NodeIndex, Kind)>,
    done_editing: bool,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        let count = self.player.queue_count();
        match tab.kind {
            Kind::Queue if count > 0 => format!("Queue {count}").into(),
            Kind::AlbumList if tab.format.is_some() => format!("Album list {}", tab.id + 1).into(),
            Kind::Script => match tab.script.as_ref().and_then(|path| path.file_stem()) {
                Some(name) => name.to_string_lossy().into_owned().into(),
                None => Kind::Script.title().into(),
            },
            kind => kind.title().into(),
        }
    }

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(("dock tab", tab.kind, tab.id))
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        ui.push_id((tab.kind, tab.id), |ui| self.panel(ui, tab));
    }

    fn context_menu(
        &mut self,
        ui: &mut egui::Ui,
        _tab: &mut Tab,
        _surface: SurfaceIndex,
        _node: NodeIndex,
    ) {
        if ui.button("Done editing layout").clicked() {
            self.done_editing = true;
            ui.close();
        }
    }

    fn add_popup(&mut self, ui: &mut egui::Ui, surface: SurfaceIndex, node: NodeIndex) {
        ui.set_min_width(130.0);
        for kind in Kind::ALL {
            if ui.button(kind.title()).clicked() {
                self.added.push((surface, node, kind));
                ui.close();
            }
        }
    }

    fn is_closeable(&self, _tab: &Tab) -> bool {
        self.editing
    }

    fn allowed_in_windows(&self, _tab: &mut Tab) -> bool {
        false
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        // Panels with long content bring their own scroll area.
        [false, matches!(tab.kind, Kind::Library | Kind::Track)]
    }
}

impl Viewer<'_> {
    fn panel(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        let player = &mut *self.player;
        match tab.kind {
            Kind::Library => {
                if let Some(sort) = player.library_section(ui) {
                    player.dock.pending_sort = Some(sort);
                    ui.ctx().request_repaint();
                }
            }
            Kind::Playlists => player.playlists_section(ui),
            Kind::Playlist => {
                let sort = player.dock.pending_sort.take();
                player.playlist_view(ui, sort, &self.background);
            }
            Kind::AlbumList => match &mut tab.format {
                Some(format) => player.album_list_instance(ui, tab.id, format),
                None => player.album_list_view(ui),
            },
            Kind::Queue => player.queue_panel(ui),
            Kind::Track => {
                if player.playing.is_some() {
                    player.track_card(ui, 0.75);
                } else {
                    ui.weak("Nothing playing");
                }
            }
            Kind::Cover => player.cover_view(ui),
            Kind::Lyrics => {
                if player.playing.is_some() {
                    player.lyrics_section(ui);
                } else {
                    ui.weak("Nothing playing");
                }
            }
            Kind::Spectrum => {
                let rect = ui.available_rect_before_wrap();
                ui.allocate_rect(rect, egui::Sense::hover());
                player.spectrum_view(ui, rect.shrink(4.0));
            }
            Kind::Script => player.script_panel(ui, tab.id, &mut tab.script),
        }
    }
}

impl Player {
    /// Draws the free layout between the header and the controls.
    pub(crate) fn dock_area(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.library.dock.clone() else {
            return;
        };
        let background = self
            .theme_draft
            .as_ref()
            .map_or(&self.library.background, |draft| &draft.background)
            .clone();
        self.background.update(
            &background,
            self.playing.as_ref().and_then(Playing::cover),
            ctx,
        );
        let selected = self.library.selected;
        let editing = self.dock.editing;
        let mut viewer = Viewer {
            player: self,
            background,
            editing,
            added: Vec::new(),
            done_editing: false,
        };
        let mut style = egui_dock::Style::from_egui(&ctx.style());
        style.dock_area_padding = None;
        DockArea::new(&mut state)
            .id(egui::Id::new("free layout"))
            .style(style)
            .draggable_tabs(editing)
            .show_close_buttons(editing)
            .show_add_buttons(editing)
            .show_add_popup(editing)
            .tab_context_menus(editing)
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show(ctx, &mut viewer);
        let Viewer {
            added,
            done_editing,
            ..
        } = viewer;
        if done_editing {
            self.dock.editing = false;
        }
        for (surface, node, kind) in added {
            let tab = new_tab(&state, kind);
            state.set_focused_node_and_surface((surface, node));
            state.push_to_focused_leaf(tab);
        }
        if std::mem::take(&mut self.album_list.open) && !dock::focus(&mut state, Kind::AlbumList) {
            state.push_to_first_leaf(new_tab(&state, Kind::AlbumList));
        }
        if self.dock.pending_sort.is_some() || self.library.selected != selected {
            dock::focus(&mut state, Kind::Playlist);
        }
        self.album_lists.retain(|id, _| {
            state.iter_all_tabs().any(|(_, tab)| {
                tab.kind == Kind::AlbumList && tab.id == *id && tab.format.is_some()
            })
        });
        self.script_panels.retain(|id| {
            state
                .iter_all_tabs()
                .any(|(_, tab)| tab.kind == Kind::Script && tab.id == id && tab.script.is_some())
        });
        self.store_dock(state);
    }

    /// Keeps the layout and saves it once it differs from the saved one, so
    /// moved splitters and tabs survive a restart.
    fn store_dock(&mut self, state: DockState<Tab>) {
        let json = dock::saved::arrangement(&state);
        self.library.dock = Some(state);
        match &self.dock.saved {
            Some(saved) if *saved == json => {}
            Some(_) => {
                self.dock.saved = Some(json);
                self.save();
            }
            None => self.dock.saved = Some(json),
        }
    }

    /// Turns the free layout on, starting from the fixed layout in use, or
    /// off again.
    pub(crate) fn set_free_layout(&mut self, on: bool) {
        self.library.dock = on.then(|| dock::from_layout(&self.library.layout));
        self.dock.editing = on;
        self.dock.saved = None;
        self.album_lists.clear();
    }

    /// Whether some view shows the spectrum, so the decoder keeps samples.
    pub(crate) fn spectrum_wanted(&self) -> bool {
        self.library.spectrum
            || self
                .library
                .dock
                .as_ref()
                .is_some_and(|state| dock::contains(state, Kind::Spectrum))
    }
}

/// A new panel of `kind`. A further album list gets levels of its own;
/// the first one follows the shared setting.
fn new_tab(state: &DockState<Tab>, kind: Kind) -> Tab {
    let shared_album_list = state
        .iter_all_tabs()
        .any(|(_, tab)| tab.kind == Kind::AlbumList && tab.format.is_none());
    Tab {
        kind,
        id: dock::next_id(state, kind),
        format: (kind == Kind::AlbumList && shared_album_list).then(String::new),
        script: None,
    }
}
