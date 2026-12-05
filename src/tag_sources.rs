//! Settings for the extra tag sources: the user's Discogs token and
//! AcoustID API key (kept in Windows Credential Manager, read and written on
//! worker threads) and where `fpcalc.exe` is.

use crate::{Player, credentials};
use eframe::egui;
use std::sync::mpsc;

const DISCOGS: &str = "Rust Player/Discogs";
const ACOUSTID: &str = "Rust Player/AcoustID";

#[derive(Default)]
pub struct Keys {
    pub discogs: String,
    pub acoustid: String,
    loading: Option<mpsc::Receiver<Result<(String, String), String>>>,
    discogs_input: String,
    acoustid_input: String,
    status: Option<String>,
    saved: Option<mpsc::Receiver<Result<(), String>>>,
}

impl Keys {
    /// True once the stored keys have been read.
    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        self.loading.is_none()
    }

    pub fn load(ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let read = |target| credentials::read(target).map(Option::unwrap_or_default);
            let _ = tx.send(read(DISCOGS).and_then(|discogs| Ok((discogs, read(ACOUSTID)?))));
            repaint.request_repaint();
        });
        Self {
            loading: Some(rx),
            ..Default::default()
        }
    }

    /// Takes in the keys once the worker has read them.
    pub fn poll(&mut self) {
        if let Some(rx) = &self.loading
            && let Ok(result) = rx.try_recv()
        {
            self.loading = None;
            match result {
                Ok((discogs, acoustid)) => {
                    self.discogs = discogs;
                    self.acoustid = acoustid;
                }
                Err(error) => self.status = Some(error),
            }
        }
        if let Some(rx) = &self.saved
            && let Ok(result) = rx.try_recv()
        {
            self.saved = None;
            self.status = result.err();
        }
    }

    fn store(&mut self, target: &'static str, value: String, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = if value.is_empty() {
                credentials::delete(target)
            } else {
                credentials::write(target, &value)
            };
            let _ = tx.send(result);
            repaint.request_repaint();
        });
        self.saved = Some(rx);
    }

    /// One row: the saved state with Remove, or a field with Save.
    fn row(&mut self, ui: &mut egui::Ui, discogs: bool) {
        let (saved, input, target) = if discogs {
            (&mut self.discogs, &mut self.discogs_input, DISCOGS)
        } else {
            (&mut self.acoustid, &mut self.acoustid_input, ACOUSTID)
        };
        let mut store = None;
        ui.horizontal(|ui| {
            if !saved.is_empty() {
                ui.weak("Saved in Windows Credential Manager");
                if ui.button("Remove").clicked() {
                    saved.clear();
                    store = Some(String::new());
                }
            } else {
                ui.add(
                    egui::TextEdit::singleline(input)
                        .password(true)
                        .desired_width(260.0),
                );
                let value = input.trim().to_owned();
                let valid = !value.is_empty() && value.chars().all(|c| c.is_ascii_graphic());
                if ui.add_enabled(valid, egui::Button::new("Save")).clicked() {
                    *saved = value.clone();
                    input.clear();
                    store = Some(value);
                }
            }
        });
        if let Some(value) = store {
            self.store(target, value, ui.ctx());
        }
    }
}

impl Player {
    pub(crate) fn tag_source_settings(&mut self, ui: &mut egui::Ui) {
        self.tag_keys.poll();
        ui.heading("Tag sources");
        ui.weak(
            "MusicBrainz needs nothing. Discogs and AcoustID need your own token or key; \
             they are sent only to those services.",
        );
        ui.horizontal(|ui| {
            ui.label("Discogs token");
            ui.hyperlink_to("get one", "https://www.discogs.com/settings/developers");
        });
        self.tag_keys.row(ui, true);
        ui.horizontal(|ui| {
            ui.label("AcoustID API key");
            ui.hyperlink_to("get one", "https://acoustid.org/new-application");
        });
        self.tag_keys.row(ui, false);
        ui.horizontal(|ui| {
            ui.label("fpcalc.exe");
            match &self.library.fpcalc_path {
                Some(path) => {
                    ui.monospace(path.display().to_string());
                }
                None => {
                    ui.weak("next to Rust Player or on PATH");
                }
            }
            let mut changed = false;
            if ui.button("Browse…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title("fpcalc.exe from Chromaprint")
                    .add_filter("fpcalc", &["exe"])
                    .pick_file()
            {
                self.library.fpcalc_path = Some(path);
                changed = true;
            }
            if self.library.fpcalc_path.is_some() && ui.button("Clear").clicked() {
                self.library.fpcalc_path = None;
                changed = true;
            }
            ui.hyperlink_to("Chromaprint", "https://acoustid.org/chromaprint");
            if changed {
                self.save();
            }
        });
        if let Some(status) = &self.tag_keys.status {
            ui.colored_label(ui.visuals().error_fg_color, status);
        }
    }
}
