use crate::*;

#[derive(Clone, Copy)]
enum End {
    At(Instant),
    Track(TrackId),
}
#[derive(Default)]
pub(crate) struct Timer {
    pub open: bool,
    end: Option<End>,
    minutes: u32,
    fade: u32,
    active_fade: u32,
    last_gain: Option<f32>,
}
fn gain(left: Duration, fade: u32, direct: bool) -> f32 {
    if direct || fade == 0 {
        1.
    } else {
        (left.as_secs_f32() / fade as f32).min(1.)
    }
}
impl Timer {
    pub fn at_end(&self, id: TrackId) -> bool {
        matches!(self.end,Some(End::Track(t)) if t==id)
    }
    pub fn clear_track(&mut self) {
        if matches!(self.end, Some(End::Track(_))) {
            self.end = None;
        }
    }
    fn left(&self, playing: Option<&Playing>, now: Instant) -> Option<Duration> {
        match self.end? {
            End::At(at) => Some(at.saturating_duration_since(now)),
            End::Track(id) => {
                let p = playing.filter(|p| p.id == id)?;
                Some(p.duration?.saturating_sub(p.sink.get_pos()))
            }
        }
    }
    pub fn multiplier(&self, p: Option<&Playing>) -> f32 {
        let direct = p.is_none_or(|p| p.sink.output.as_ref().is_none_or(|o| o.direct.is_some()));
        self.left(p, Instant::now())
            .map_or(1., |left| gain(left, self.active_fade, direct))
    }
}
impl Player {
    pub(crate) fn sleep_tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        if matches!(self.sleep.end,Some(End::At(t)) if t<=now) {
            self.open_job = None;
            self.pause();
            self.sleep.end = None;
            self.show_notice("Sleep timer finished");
        }
        if let Some(End::Track(id)) = self.sleep.end
            && self.playing.as_ref().is_none_or(|p| p.id != id)
        {
            self.sleep.end = None;
            self.refresh_gapless();
        }
        let current = self.sleep.multiplier(self.playing.as_ref());
        if self.sleep.last_gain.unwrap_or(1.) != current
            && let Some(p) = &self.playing
        {
            p.sink.set_volume(self.effective_volume());
        }
        self.sleep.last_gain = Some(current);
        if self.sleep.end.is_some() {
            ctx.request_repaint_after(Duration::from_millis(if current < 1. { 40 } else { 250 }));
        }
    }
    pub(crate) fn sleep_controls(&mut self, ui: &mut egui::Ui) {
        if let Some(left) = self.sleep.left(self.playing.as_ref(), Instant::now()) {
            ui.horizontal(|ui| {
                if ui
                    .small_button(format!("Sleep timer  {}", time(left)))
                    .clicked()
                {
                    self.sleep.open = true;
                }
                if ui.small_button("Cancel").clicked() {
                    self.sleep.end = None;
                    self.refresh_gapless();
                }
            });
        }
    }
    pub(crate) fn sleep_window(&mut self, ctx: &egui::Context) {
        if !self.sleep.open {
            return;
        }
        let mut open = true;
        let mut start = None;
        let mut cancel = false;
        let can_end = self
            .playing
            .as_ref()
            .filter(|p| p.duration.is_some_and(|d| !d.is_zero()))
            .map(|p| p.id);
        let s = &mut self.sleep;
        if s.minutes == 0 {
            s.minutes = 30;
        }
        egui::Window::new("Sleep timer")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label("Pause playback after");
                ui.horizontal(|ui| {
                    for m in [15, 30, 45, 60] {
                        ui.selectable_value(&mut s.minutes, m, format!("{m} min"));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Custom");
                    ui.add(
                        egui::DragValue::new(&mut s.minutes)
                            .range(1..=1440)
                            .suffix(" min"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Fade out");
                    for seconds in [0, 5, 15, 30] {
                        ui.selectable_value(
                            &mut s.fade,
                            seconds,
                            if seconds == 0 {
                                "Off".into()
                            } else {
                                format!("{seconds}s")
                            },
                        );
                    }
                });
                ui.weak("Countdown continues during pauses.");
                ui.weak("Direct output bypasses the fade.");
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Start timer").clicked() {
                        start = Some(End::At(
                            Instant::now() + Duration::from_secs(u64::from(s.minutes) * 60),
                        ));
                    }
                    if ui
                        .add_enabled(can_end.is_some(), egui::Button::new("End of track"))
                        .clicked()
                    {
                        start = can_end.map(End::Track);
                    }
                    if s.end.is_some() && ui.button("Cancel timer").clicked() {
                        cancel = true;
                    }
                });
            });
        if start.is_some() || cancel {
            s.end = start;
            s.active_fade = s.fade;
            s.open = false;
            self.refresh_gapless();
            ctx.request_repaint();
        } else {
            s.open = open;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fade_never_changes_direct_output() {
        assert_eq!(gain(Duration::from_secs(5), 10, false), 0.5);
        assert_eq!(gain(Duration::ZERO, 10, true), 1.);
        assert_eq!(gain(Duration::ZERO, 0, false), 1.);
        assert_eq!(gain(Duration::from_secs(15), 10, false), 1.);
    }
    #[test]
    fn countdown_saturates_and_cancels() {
        let now = Instant::now();
        let mut timer = Timer {
            end: Some(End::At(now + Duration::from_secs(10))),
            ..Default::default()
        };
        assert_eq!(
            timer.left(None, now + Duration::from_secs(11)),
            Some(Duration::ZERO)
        );
        timer.end = None;
        assert_eq!(timer.left(None, now), None);
    }
}
