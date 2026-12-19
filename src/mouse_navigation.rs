//! Session-only navigation. Store destinations, never track lists or playback state.
use crate::*;
use std::collections::VecDeque;

/// egui starts window drags on *any* pointer button. Separate the two
/// navigation buttons before egui updates its pointer and drag state.
#[derive(Default)]
pub(crate) struct SideButtons {
    back: bool,
    forward: bool,
}

impl egui::Plugin for SideButtons {
    fn debug_name(&self) -> &'static str {
        "Mouse navigation"
    }

    fn input_hook(&mut self, input: &mut egui::RawInput) {
        use egui::PointerButton::{Extra1, Extra2};
        let main = input.viewport_id == egui::ViewportId::ROOT;
        input.events.retain(|event| {
            let egui::Event::PointerButton {
                button, pressed, ..
            } = event
            else {
                return true;
            };
            let pending = match button {
                Extra1 => &mut self.back,
                Extra2 => &mut self.forward,
                _ => return true,
            };
            *pending |= main && *pressed;
            false
        });
    }
}

#[derive(Default)]
pub(crate) struct History {
    back: VecDeque<Page>,
    current: Option<Page>,
    forward: Vec<Page>,
}

struct Page {
    list: usize,
    sort: Sort,
    descending: bool,
    format: String,
    grid: bool,
    tree: bool,
    lyrics: bool,
    activity: bool,
    query: String,
    artist: Option<String>,
    album: Option<(String, String)>,
}

impl Page {
    fn capture(p: &Player) -> Self {
        let list = p.library.selected;
        let playlist = &p.library.playlists[list];
        let (artist, album) = p.album_grid.location();
        Self {
            list,
            sort: playlist.sort,
            descending: playlist.descending,
            format: playlist.sort_format.clone(),
            grid: p.album_grid.enabled,
            tree: p.album_list.open,
            lyrics: p.lyrics_expanded,
            activity: p.dialogs.activity_open,
            query: p.track_search.clone(),
            artist: artist.map(str::to_owned),
            album: album.map(|(name, artist)| (name.to_owned(), artist.to_owned())),
        }
    }

    fn matches(&self, p: &Player) -> bool {
        let (artist, album) = p.album_grid.location();
        self.list == p.library.selected
            && self.sort == p.library.playlists[self.list].sort
            && self.grid == p.album_grid.enabled
            && self.tree == p.album_list.open
            && self.lyrics == p.lyrics_expanded
            && self.activity == p.dialogs.activity_open
            && self.artist.as_deref() == artist
            && self.album.as_ref().map(|(n, a)| (n.as_str(), a.as_str())) == album
    }

    fn restore(&self, p: &mut Player, ctx: &egui::Context) {
        let list = self.list;
        let playlist = &mut p.library.playlists[list];
        let sort_changed = playlist.sort != self.sort
            || playlist.descending != self.descending
            || playlist.sort_format != self.format;
        let list_changed = list != p.library.selected;
        p.library.selected = list;
        if sort_changed {
            playlist.sort = self.sort;
            playlist.descending = self.descending;
            playlist.sort_format.clone_from(&self.format);
            p.refresh_sorted_view(list, ctx);
        } else if list_changed {
            p.save_view();
        }
        if list_changed {
            p.track_selection.clear();
            p.track_anchor = None;
            p.request_index(list, ctx);
        }
        if self.query != p.track_search {
            p.track_search.clone_from(&self.query);
            p.search_deadline = None;
            p.invalidate_search();
        }
        p.album_grid.enabled = self.grid;
        p.album_list.open = self.tree;
        p.lyrics_expanded = self.lyrics;
        p.dialogs.activity_open = self.activity;
        p.album_grid
            .restore_location(self.artist.clone(), self.album.clone());
    }
}

impl Player {
    pub(crate) fn mouse_navigation(&mut self, ctx: &egui::Context) {
        // Observe the last frame before handling input. Typing in search and
        // reversing sort direction update the page without adding a step.
        let mut history = std::mem::take(&mut self.navigation);
        match &mut history.current {
            Some(page) if page.matches(self) => {
                let playlist = &self.library.playlists[page.list];
                page.descending = playlist.descending;
                if page.format != playlist.sort_format {
                    page.format.clone_from(&playlist.sort_format);
                }
                if page.query != self.track_search {
                    page.query.clone_from(&self.track_search);
                }
            }
            _ => {
                if let Some(old) = history.current.replace(Page::capture(self)) {
                    if history.back.len() == 64 {
                        history.back.pop_front();
                    }
                    history.back.push_back(old);
                    history.forward.clear();
                }
            }
        }
        let SideButtons { back, forward } = ctx
            .with_plugin::<SideButtons, _>(std::mem::take)
            .unwrap_or_default();
        if back != forward
            && self.dialogs.settings_page.is_none()
            && !egui::Popup::is_any_open(ctx)
            && !ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .into_iter()
                    .any(|l| l.order == egui::Order::Middle && !self.dialogs.activity_open)
            })
        {
            let next = if back {
                history.back.pop_back()
            } else {
                history.forward.pop()
            };
            if let Some(page) = next {
                page.restore(self, ctx);
                if let Some(previous) = history.current.replace(page) {
                    if back {
                        history.forward.push(previous);
                    } else {
                        history.back.push_back(previous);
                    }
                }
            }
        }
        self.navigation = history;
    }
}
