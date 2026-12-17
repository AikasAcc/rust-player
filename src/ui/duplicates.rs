use crate::*;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

#[derive(Default)]
pub(crate) struct Finder {
    pub open: bool,
    scope: bool,
    job: Option<mpsc::Receiver<Report>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    total: usize,
    report: Option<Report>,
    confirm: Option<usize>,
    message: String,
}
impl Drop for Finder {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}
struct Item {
    path: PathBuf,
    id: TrackId,
    list: String,
    label: String,
    tags: Option<(String, String, u64)>,
}
impl Item {
    fn current(&self, library: &Library) -> bool {
        library.track_path(self.id) == Some(self.path.as_path())
    }

    fn removable(&self, library: &Library, playing: Option<TrackId>) -> bool {
        self.current(library)
            && playing != Some(self.id)
            && library.locate(self.id).is_some_and(|(index, _)| {
                let playlist = &library.playlists[index];
                !playlist.album_list
                    && playlist.smart_query.is_none()
                    && playlist.watch_folder.is_none()
            })
    }

    fn details(&self, bytes: Option<u64>) -> String {
        let format = self
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("Unknown")
            .to_uppercase();
        let size = bytes.map_or_else(
            || "Size unavailable".into(),
            |n| format!("{:.2} MiB  ·  {n} bytes", n as f64 / 1048576.),
        );
        format!("{format}  ·  {size}")
    }
}

#[derive(Default)]
struct Report {
    items: Vec<Item>,
    sizes: Vec<Option<u64>>,
    groups: Vec<(&'static str, Vec<usize>)>,
    skipped: usize,
}

// Only strip explicit edition suffixes. Words such as "Live" in the song
// title itself are significant. Input is already lowercased for comparison.
fn version_base(title: &str) -> &str {
    let pair = title
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('('))
        .or_else(|| title.strip_suffix(']').and_then(|s| s.rsplit_once('[')))
        .or_else(|| title.rsplit_once(" - "));
    let Some((name, version)) = pair else {
        return title;
    };
    let name = name.trim();
    let version = version.trim();
    let edition = version
        .split_once(' ')
        .filter(|(y, _)| y.len() == 4 && y.bytes().all(|c| c.is_ascii_digit()))
        .map_or(version, |(_, edition)| edition);
    if !name.is_empty()
        && [
            "live",
            "radio edit",
            "radio mix",
            "radio version",
            "album version",
            "album mix",
            "remaster",
            "remastered",
        ]
        .iter()
        .any(|label| {
            edition == *label
                || edition.strip_prefix(label).is_some_and(|rest| {
                    rest.starts_with(' ') && (*label == "live" || label.starts_with("remaster"))
                })
        })
    {
        name
    } else {
        title
    }
}

fn scan(items: Vec<Item>, cancel: &AtomicBool, progress: &AtomicUsize) -> Report {
    let mut report = Report {
        sizes: vec![None; items.len()],
        ..Default::default()
    };
    let mut paths = BTreeMap::<String, Vec<usize>>::new();
    let mut tags = BTreeMap::new();
    let mut editions = BTreeMap::new();
    let mut sizes = HashMap::<u64, Vec<usize>>::new();
    for (i, t) in items.iter().enumerate() {
        if cancel.load(Relaxed) {
            return Report::default();
        }
        progress.store(i + 1, Relaxed);
        if stream::is_stream(&t.path) {
            report.skipped += 1;
            continue;
        }
        let group = paths.entry(library::path_key(&t.path)).or_default();
        group.push(i);
        if group.len() > 1 {
            report.sizes[i] = report.sizes[group[0]];
            continue;
        }
        if cue::reference(&t.path).is_some() || archive::is_member(&t.path) {
            report.skipped += 1;
            continue;
        }
        match t.path.metadata() {
            Ok(meta) if meta.is_file() && meta.len() > 0 => {
                report.sizes[i] = Some(meta.len());
                sizes.entry(meta.len()).or_default().push(i);
                if let Some(key) = &t.tags {
                    tags.entry(key).or_insert_with(Vec::new).push(i);
                    let (artist, title, _) = key;
                    let base = version_base(title);
                    if base != title {
                        editions
                            .entry((artist, base))
                            .or_insert_with(Vec::new)
                            .push(i);
                    }
                }
            }
            _ => report.skipped += 1,
        }
    }
    for ids in paths.into_values().filter(|v| v.len() > 1) {
        report.groups.push(("Same playlist path", ids));
    }
    let mut hashes = BTreeMap::new();
    let mut fingerprint = HashMap::new();
    for ids in sizes.values().filter(|ids| ids.len() > 1) {
        for &idx in ids {
            if cancel.load(Relaxed) {
                return Report::default();
            }
            if let Some(hash) = digest::file_hash(&items[idx].path, cancel) {
                hashes
                    .entry(hash.clone())
                    .or_insert_with(Vec::new)
                    .push(idx);
                fingerprint.insert(idx, hash);
            } else {
                report.skipped += 1;
            }
        }
    }
    for ids in hashes.into_values().filter(|v| v.len() > 1) {
        report.groups.push(("Identical bytes", ids));
    }
    // Only keep a second index for titles with an explicit edition suffix.
    for ((artist, title, _), ids) in tags {
        if let Some(matches) = editions.get_mut(&(artist, title.as_str())) {
            matches.extend_from_slice(&ids);
        }
        if ids.len() < 2 {
            continue;
        }
        if ids
            .iter()
            .any(|i| !fingerprint.contains_key(i) || fingerprint.get(i) != fingerprint.get(&ids[0]))
        {
            report
                .groups
                .push(("Possible versions · same artist, title and duration", ids));
        }
    }
    for ((_, base), mut ids) in editions.into_iter().filter(|(_, ids)| ids.len() > 1) {
        if cancel.load(Relaxed) {
            return Report::default();
        }
        ids.sort_unstable();
        let first = items[ids[0]].tags.as_ref().map(|t| t.1.as_str());
        let variants = ids.iter().any(|&i| {
            items[i]
                .tags
                .as_ref()
                .is_some_and(|t| Some(t.1.as_str()) != first)
        });
        if variants
            && !base.is_empty()
            && ids.iter().any(|i| {
                !fingerprint.contains_key(i) || fingerprint.get(i) != fingerprint.get(&ids[0])
            })
        {
            report
                .groups
                .push(("Possible editions · review before removing", ids));
        }
    }
    report.items = items;
    report
}
impl Player {
    fn begin_duplicates(&mut self) {
        let mut items = Vec::new();
        for (list, p) in self.library.playlists.iter().enumerate() {
            if !self.finder.scope && self.library.selected != list {
                continue;
            }
            if self.finder.scope
                && (Some(list) == self.library.favorites || p.smart_query.is_some() || p.album_list)
            {
                continue;
            }
            for (i, (path, id)) in p.tracks.iter().zip(&p.ids).enumerate() {
                let info = self.views.get(&list).and_then(|v| v.tracks.get(i));
                let tags = info
                    .and_then(|t| {
                        Some((
                            t.artist.trim().to_lowercase(),
                            t.title.trim().to_lowercase(),
                            t.duration?.as_secs(),
                        ))
                    })
                    .filter(|(a, t, d)| !a.is_empty() && !t.is_empty() && *d > 0);
                let label = info.map_or_else(
                    || file_title(path),
                    |t| {
                        format!(
                            "{} · {} · {} · {}",
                            t.title,
                            t.artist,
                            t.album,
                            t.duration.map(time).unwrap_or_default()
                        )
                    },
                );
                items.push(Item {
                    path: path.clone(),
                    id: *id,
                    list: p.name.clone(),
                    label,
                    tags,
                });
            }
        }
        let f = &mut self.finder;
        f.total = items.len();
        f.report = None;
        f.confirm = None;
        f.message.clear();
        let (tx, rx) = mpsc::channel();
        f.cancel = Arc::default();
        f.progress = Arc::default();
        let (cancel, progress) = (f.cancel.clone(), f.progress.clone());
        match std::thread::Builder::new()
            .name("duplicate-scan".into())
            .spawn(move || {
                let _ = tx.send(scan(items, &cancel, &progress));
            }) {
            Ok(_) => f.job = Some(rx),
            Err(e) => f.message = e.to_string(),
        }
    }
    pub(crate) fn duplicates_ui(&mut self, ctx: &egui::Context) {
        if !self.finder.open {
            return;
        }
        let mut open = true;
        let mut run = false;
        let mut folder = None;
        let mut play = None;
        let mut remove = None;
        let f = &mut self.finder;
        if let Some(rx) = &f.job {
            match rx.try_recv() {
                Ok(report) => {
                    f.job = None;
                    if !f.cancel.load(Relaxed) {
                        f.report = Some(report);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    f.job = None;
                    f.message = "Scan stopped".into();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(150))
                }
            }
        }
        egui::Window::new("Find duplicates")
            .open(&mut open)
            .default_width(580.)
            .show(ctx, |ui| {
                ui.weak("Review playlist references only. Audio files are never deleted.");
                if f.job.is_some() {
                    ui.horizontal(|ui| {
                        let done = f.progress.load(Relaxed);
                        ui.label(if done == f.total {
                            "Comparing file contents…".into()
                        } else {
                            format!("Reading {done} of {}", f.total)
                        });
                        if ui.button("Cancel").clicked() {
                            f.cancel.store(true, Relaxed);
                            f.message = "Cancelled".into();
                        }
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut f.scope, false, "Current playlist");
                    ui.selectable_value(&mut f.scope, true, "Library");
                    run = ui.button("Scan").clicked();
                });
                if !f.message.is_empty() {
                    ui.label(&f.message);
                }
                let Some(report) = &f.report else { return };
                ui.label(format!(
                    "{} groups · {} skipped or virtual files",
                    report.groups.len(),
                    report.skipped
                ));
                if let Some(i) = f.confirm {
                    let item = &report.items[i];
                    ui.label(format!(
                        "Remove {} from {}? Undo is available in Tools.",
                        file_title(&item.path),
                        item.list
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Remove from playlist").clicked() {
                            remove = Some(i);
                        }
                        if ui.button("Keep").clicked() {
                            f.confirm = None;
                        }
                    });
                }
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height().clamp(72.,380.))
                    .show(ui, |ui| {
                        for (n, (kind, ids)) in report.groups.iter().enumerate() {
                            ui.push_id(n, |ui| {
                                egui::CollapsingHeader::new(format!(
                                    "{}  ·  {}  ·  {}",
                                    kind,
                                    ids.len(),
                                    file_title(&report.items[ids[0]].path)
                                ))
                                .show(ui, |ui| {
                                    for &i in ids {
                                        let t = &report.items[i];
                                        ui.add(egui::Label::new(egui::RichText::new(&t.label).strong()).truncate())
                                            .on_hover_text(&t.label);
                                        ui.weak(t.details(report.sizes[i]));
                                        ui.add(
                                            egui::Label::new(format!(
                                                "{}  /  {}",
                                                t.list,
                                                t.path.display()
                                            ))
                                            .truncate(),
                                        )
                                        .on_hover_text(t.path.display().to_string());
                                        ui.horizontal_wrapped(|ui| {
                                            let current = t.current(&self.library);
                                            if ui.add_enabled(current,egui::Button::new("Play").small()).clicked() {
                                                play = Some(t.id);
                                            }
                                            if ui.small_button("Open folder").clicked() {
                                                folder = Some(t.path.clone());
                                            }
                                            let removable=t.removable(&self.library,self.playing.as_ref().map(|p|p.id));
                                            if ui.add_enabled(removable,egui::Button::new("Remove…").small())
                                                .on_disabled_hover_text("Unavailable for the playing track, automatic playlists or outdated results.")
                                                .clicked() {
                                                f.confirm = Some(i);
                                            }
                                        });
                                        ui.separator();
                                    }
                                });
                            });
                        }
                    });
            });
        f.open = open;
        if !open {
            f.cancel.store(true, Relaxed);
            f.report = None;
            f.confirm = None;
        }
        if run {
            self.begin_duplicates();
        }
        if let Some(path) = folder {
            self.open_containing_folder(path);
        }
        if let Some(id) = play
            && self.library.locate(id).is_some()
        {
            self.start(id, ctx);
        }
        if let Some(i) = remove {
            self.finder.confirm = None;
            if let Some(item) = self.finder.report.as_ref().and_then(|r| r.items.get(i))
                && item.removable(&self.library, self.playing.as_ref().map(|p| p.id))
                && let Some((list, index)) = self.library.locate(item.id)
            {
                self.remove_tracks(list, &[index]);
                self.finder.report = None;
                self.finder.message = "Reference removed. Scan again to refresh results.".into();
            } else {
                self.finder.message = "Cannot remove a playing, managed or changed entry.".into();
            }
        }
    }
}
#[test]
fn distinguishes_paths_copies_and_alternates() {
    let dir = tempfile::tempdir().unwrap();
    let mut items = vec![];
    for (n, (name, data)) in [("a", "abc"), ("a", "abc"), ("b", "abc"), ("c", "xyz")]
        .into_iter()
        .enumerate()
    {
        let path = dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        items.push(Item {
            path,
            id: TrackId(n as u64 + 1),
            list: String::new(),
            label: String::new(),
            tags: Some(("a".into(), "song".into(), 10)),
        });
    }
    let report = scan(items, &AtomicBool::new(false), &AtomicUsize::new(0));
    assert_eq!(report.sizes, vec![Some(3); 4]);
    assert_eq!(report.groups.len(), 3);
    assert_eq!(report.groups[0].1, [0, 1]);
    assert_eq!(report.groups[1].1, [0, 2]);
}

#[test]
fn recognizes_edition_suffixes_only() {
    for name in [
        "song (live at home)",
        "song - radio edit",
        "song [album version]",
        "song (2018 remaster)",
        "song - remastered 2020",
    ] {
        assert_eq!(version_base(name), "song");
    }
    for name in [
        "live and learn",
        "song (lively)",
        "song (part ii)",
        "song - radio silence",
        "(live)",
    ] {
        assert_eq!(version_base(name), name);
    }
}
#[test]
fn variants_can_differ_in_duration_but_never_in_artist() {
    let dir = tempfile::tempdir().unwrap();
    let items = [
        ("a", "song", 180),
        ("a", "song (live)", 270),
        ("b", "song", 180),
        ("b", "song (part ii)", 179),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (artist, title, secs))| {
        let path = dir.path().join(i.to_string());
        std::fs::write(&path, [i as u8; 3]).unwrap();
        Item {
            path,
            id: TrackId(i as u64 + 1),
            list: String::new(),
            label: title.into(),
            tags: Some((artist.into(), title.into(), secs)),
        }
    })
    .collect();
    let report = scan(items, &AtomicBool::new(false), &AtomicUsize::new(0));
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].1, [0, 1]);
    assert!(report.groups[0].0.starts_with("Possible editions"));
}

#[test]
fn stale_and_managed_duplicates_cannot_be_removed() {
    let mut lib = Library::default();
    lib.playlists[0].tracks.push("song.wav".into());
    lib.rebuild_locations();
    let item = Item {
        path: "song.wav".into(),
        id: lib.playlists[0].ids[0],
        label: String::new(),
        tags: None,
        list: String::new(),
    };
    assert!(item.removable(&lib, None));
    assert!(!item.removable(&lib, Some(item.id)));
    lib.playlists[0].album_list = true;
    assert!(!item.removable(&lib, None));
    lib.playlists[0].album_list = false;
    lib.playlists[0].tracks[0] = "changed.wav".into();
    assert!(!item.current(&lib));
    assert!(!item.removable(&lib, None));
}
