use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Stats {
    pub paused: bool,
    since: u64,
    months: BTreeMap<String, Month>,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Month {
    millis: u64,
    days: BTreeMap<String, u64>,
    songs: HashMap<String, HashMap<String, u64>>,
}
impl Stats {
    fn month(&mut self, now: u64) -> &mut Month {
        if self.since == 0 {
            self.since = now;
        }
        self.months
            .entry(title_format::date_text(now)[..7].into())
            .or_default()
    }
    pub fn record(&mut self, at: u64, title: &str, artist: &str) {
        if self.paused {
            return;
        }
        let count = self
            .month(at)
            .songs
            .entry(artist.to_owned())
            .or_default()
            .entry(title.to_owned())
            .or_default();
        *count = count.saturating_add(1);
    }
    fn summary(&self, prefix: &str) -> Summary {
        let mut result = Summary::default();
        let mut tracks = HashMap::<(&str, &str), u64>::new();
        let mut artists = HashMap::<&str, u64>::new();
        for (date, m) in self.months.iter().filter(|(k, _)| k.starts_with(prefix)) {
            result.millis = result.millis.saturating_add(m.millis);
            if prefix.len() == 7 {
                result
                    .distribution
                    .extend(m.days.iter().map(|(day, ms)| (day.clone(), *ms)));
                let prior = m
                    .millis
                    .saturating_sub(m.days.values().fold(0u64, |acc, v| acc.saturating_add(*v)));
                if prior > 0 {
                    result.distribution.push(("No day recorded".into(), prior));
                }
            } else {
                result.distribution.push((date.clone(), m.millis));
            }
            for (artist, songs) in &m.songs {
                for (title, count) in songs {
                    let n = tracks.entry((artist, title)).or_default();
                    *n = n.saturating_add(*count);
                    let n = artists.entry(artist).or_default();
                    *n = n.saturating_add(*count);
                    result.plays = result.plays.saturating_add(*count);
                }
            }
        }
        let mut songs: Vec<_> = tracks.into_iter().collect();
        songs.sort_unstable_by_key(|&(key, n)| (std::cmp::Reverse(n), key));
        let mut artists: Vec<_> = artists.into_iter().collect();
        artists.sort_unstable_by_key(|&(key, n)| (std::cmp::Reverse(n), key));
        result.tracks = songs
            .into_iter()
            .take(10)
            .map(|((a, t), n)| (format!("{t}  ·  {a}"), t.to_owned(), n))
            .collect();
        result.artists = artists
            .into_iter()
            .filter(|(a, _)| !a.is_empty())
            .take(5)
            .map(|(a, n)| (a.to_owned(), a.to_owned(), n))
            .collect();
        result
    }
}
#[derive(Default)]
struct Summary {
    millis: u64,
    plays: u64,
    distribution: Vec<(String, u64)>,
    tracks: Vec<(String, String, u64)>,
    artists: Vec<(String, String, u64)>,
}
#[derive(Default)]
pub(crate) struct Overview {
    period: String,
    cache: Option<Summary>,
    pending: Duration,
    confirm: bool,
}
impl Overview {
    pub fn invalidate(&mut self) {
        self.cache = None;
    }
}
impl Player {
    fn account_embedded(&mut self) {
        let host = &mut self.dialogs.services.embedded;
        let Some(id) = host.row else {
            return;
        };
        // The provider clock only advances for actual listening, excluding seeks and ads.
        let delta = host.listened.saturating_sub(host.activity_pos);
        host.activity_pos = host.listened;
        if delta.is_zero() {
            return;
        }
        if self.listening.stats.paused {
            host.activity_counted = true;
            return;
        }
        self.overview.pending += delta;
        if host.activity_counted {
            return;
        }
        let Some(path) = self.video_path(id).map(std::path::Path::to_path_buf) else {
            return;
        };
        let Some(song) = stream::media(&path) else {
            return;
        };
        if song.title.trim().is_empty() {
            return;
        }
        self.dialogs.services.embedded.activity_counted = true;
        self.record_activity(path, &song.title, &song.artist);
    }

    pub(crate) fn account_audio(&mut self, flush: bool) {
        self.account_embedded();
        if let Some(p) = &mut self.playing {
            let now = p.sink.listened();
            if !self.listening.stats.paused {
                self.overview.pending += now.saturating_sub(p.stats_pos);
            }
            p.stats_pos = now;
        }
        let elapsed = self.overview.pending;
        if elapsed.as_millis() > 0 && (flush || elapsed >= Duration::from_secs(60)) {
            let delta = elapsed.as_millis() as u64;
            self.overview.pending -= Duration::from_millis(delta);
            let now = listening::now();
            let m = std::sync::Arc::make_mut(&mut self.listening)
                .stats
                .month(now);
            let day = m.days.entry(title_format::date_text(now)).or_default();
            *day = day.saturating_add(delta);
            m.millis = m.millis.saturating_add(delta);
            self.overview.invalidate();
            self.save_listening();
        }
    }
    pub(crate) fn overview_ui(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut clicked = None;
        let mut paused = self.listening.stats.paused;
        let toggle = ui
            .checkbox(&mut paused, "Pause local activity tracking")
            .changed();
        if toggle {
            self.account_audio(true);
            std::sync::Arc::make_mut(&mut self.listening).stats.paused = paused;
            self.save_listening();
        }
        let state = &mut self.overview;
        let stats = &self.listening.stats;
        if stats.since == 0 {
            ui.weak("Monthly stats begin with new plays. Older history remains in the other tabs.");
            return None;
        }
        ui.weak(format!(
            "Tracked since {} · UTC · partial history",
            title_format::date_text(stats.since)
        ));
        egui::ComboBox::from_id_salt("activity period")
            .selected_text(if state.period.is_empty() {
                "Since tracking began"
            } else {
                &state.period
            })
            .show_ui(ui, |ui| {
                if ui
                    .selectable_value(&mut state.period, String::new(), "Since tracking began")
                    .changed()
                {
                    state.cache = None;
                }
                let mut year = "";
                for key in stats.months.keys().rev() {
                    let Some(y) = key.get(..4) else { continue };
                    if year != y {
                        year = y;
                        if ui
                            .selectable_value(&mut state.period, y.to_owned(), y)
                            .changed()
                        {
                            state.cache = None;
                        }
                    }
                    if ui
                        .selectable_value(&mut state.period, key.clone(), key)
                        .changed()
                    {
                        state.cache = None;
                    }
                }
            });
        let result = state
            .cache
            .get_or_insert_with(|| stats.summary(&state.period));
        let pending = if title_format::date_text(listening::now()).starts_with(&state.period) {
            state.pending.as_secs()
        } else {
            0
        };
        ui.heading(format!(
            "{} listened    ·    {} plays",
            title_format::duration_text(result.millis / 1000 + pending),
            result.plays
        ));
        egui::ScrollArea::vertical()
            .max_height(340.)
            .show(ui, |ui| {
                if !result.distribution.is_empty() {
                    ui.separator();
                    ui.strong(if state.period.len() == 7 {
                        "Listening time by day"
                    } else {
                        "Listening time by month"
                    });
                    let peak = result
                        .distribution
                        .iter()
                        .map(|(_, ms)| *ms)
                        .max()
                        .unwrap_or_default()
                        .max(1);
                    for (date, ms) in &result.distribution {
                        ui.horizontal(|ui| {
                            ui.add_sized([108., 20.], egui::Label::new(date).truncate());
                            let (r, _) = ui.allocate_exact_size(
                                egui::vec2((ui.available_width() - 86.).max(10.), 8.),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(r, 4., ui.visuals().faint_bg_color);
                            let bar = egui::Rect::from_min_size(
                                r.min,
                                egui::vec2(r.width() * (*ms as f32 / peak as f32), r.height()),
                            );
                            ui.painter()
                                .rect_filled(bar, 4., ui.visuals().selection.stroke.color);
                            ui.label(title_format::duration_text(ms / 1000));
                        });
                    }
                }
                for (label, rows) in [
                    ("Top artists", &result.artists),
                    ("Top tracks", &result.tracks),
                ] {
                    ui.separator();
                    ui.strong(label);
                    for (name, q, n) in rows {
                        if ui
                            .add(
                                egui::Button::new(format!("{n}     {name}"))
                                    .frame(false)
                                    .truncate(),
                            )
                            .clicked()
                        {
                            clicked = Some(q.clone());
                        }
                    }
                }
            });
        if ui.small_button("Reset monthly stats…").clicked() {
            state.confirm = true;
        }
        if state.confirm {
            ui.label("Clear monthly statistics? History, play counts and music files will stay.");
            if ui.button("Clear statistics").clicked() {
                std::sync::Arc::make_mut(&mut self.listening).stats = Stats {
                    paused,
                    ..Default::default()
                };
                self.overview = Overview::default();
                self.save_listening();
            } else if ui.button("Cancel").clicked() {
                self.overview.confirm = false;
            }
        }
        clicked
    }
}
#[test]
fn monthly_totals_are_independent_of_recent_history() {
    let mut stats = Stats::default();
    for _ in 0..1100 {
        stats.record(1709164800, "Test", "Band");
    }
    stats.record(1735689600, "Test", "Other");
    let month = stats.month(1709164800);
    month.millis = 4000;
    month.days.insert("2024-02-29".into(), 3000);
    assert_eq!(
        stats.summary("2024-02").distribution,
        vec![
            ("2024-02-29".into(), 3000),
            ("No day recorded".into(), 1000)
        ]
    );
    assert_eq!(stats.summary("2024").millis, 4000);
    stats.paused = true;
    stats.record(1735689600, "Test", "Band");
    let stats: Stats = serde_json::from_slice(&serde_json::to_vec(&stats).unwrap()).unwrap();
    assert_eq!(stats.summary("2024-02").plays, 1100);
    assert_eq!(stats.summary("2025").plays, 1);
    assert_eq!(stats.summary("").tracks.len(), 2);
}

#[test]
fn service_activity_requires_progress_and_counts_each_play_once() {
    let mut t = crate::ui_tests::TestPlayer::new();
    let p = t.player();
    for (i, key) in [
        "spotify/web/0VjIjW4GlUZAMYd2vXMi3b",
        "catalog/video/abcdefghijk",
        "soundcloud/track/123",
    ]
    .iter()
    .enumerate()
    {
        let path = stream::media_entry(
            &format!("https://music-service.invalid/{key}"),
            &stream::MediaTrack {
                title: format!("Song {i}"),
                artist: "Test artist".into(),
                ..Default::default()
            },
        );
        let host = &mut p.dialogs.services.embedded;
        host.close();
        host.row = Some(TrackId(rand::random()));
        host.detached_path = Some(path.clone());
        host.elapsed = Duration::from_secs(60);
        p.account_audio(false);
        assert_eq!(p.listening.history.len(), i);
        p.dialogs.services.embedded.listened = Duration::from_secs(1);
        p.account_audio(false);
        p.dialogs.services.embedded.listened = Duration::from_secs(3);
        p.account_audio(true);
        p.account_audio(true);
        assert_eq!(p.listening.song(&path).unwrap().plays, 1);
        assert_eq!(p.listening.history[i].title, format!("Song {i}"));
    }
    let summary = p.listening.stats.summary("");
    assert_eq!((summary.millis, summary.plays), (9000, 3));
    assert_eq!(p.listening.rankings().songs.len(), 3);
    assert_eq!(p.listening.artists["test artist"].plays, 3);
    let host = &mut p.dialogs.services.embedded;
    host.activity_counted = false;
    host.listened += Duration::from_secs(2);
    std::sync::Arc::make_mut(&mut p.listening).stats.paused = true;
    p.account_audio(true);
    assert_eq!(p.listening.history.len(), 3);
    assert_eq!(p.listening.stats.summary("").millis, 9000);
}
