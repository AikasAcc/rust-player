//! Pace requested frames only. Never wake an idle player to poll displays.
use std::time::{Duration, Instant};
use windows::{Win32::Graphics::Gdi::*, core::PCWSTR};

fn fastest() -> Option<u32> {
    let mut fastest = None;
    for index in 0.. {
        let mut adapter = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // The name is a NUL-terminated buffer owned by adapter for this iteration.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut adapter, 0) }.as_bool() {
            break;
        }
        if adapter.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
            continue;
        }
        let mut mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if unsafe {
            EnumDisplaySettingsW(
                PCWSTR(adapter.DeviceName.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
        }
        .as_bool()
        {
            let hz = mode.dmDisplayFrequency;
            if (10..=2000).contains(&hz) {
                fastest = fastest.max(Some(hz));
            }
        }
    }
    fastest
}

#[derive(Default)]
pub(crate) struct Clock {
    next: Option<Instant>,
    checked: Option<Instant>,
    hz: u32,
}
impl Clock {
    pub(crate) fn target(&self) -> u32 {
        if self.hz == 0 { 60 } else { self.hz }
    }
    pub(crate) fn pace(&mut self, input: &mut eframe::egui::RawInput) {
        let now = Instant::now();
        if self
            .checked
            .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3))
        {
            if let Some(hz) = fastest()
                && self.hz != hz
            {
                self.hz = hz;
                self.next = None;
            }
            self.checked = Some(now);
        }
        let step = Duration::from_secs_f64(1. / self.target() as f64);
        input.predicted_dt = step.as_secs_f32();
        let due = self.next.unwrap_or(now);
        let wait = due.saturating_duration_since(now);
        if !wait.is_zero()
            && input.events.iter().all(|e| {
                matches!(
                    e,
                    eframe::egui::Event::PointerMoved(_) | eframe::egui::Event::MouseMoved(_)
                )
            })
        {
            std::thread::sleep(wait);
        }
        let ready = Instant::now();
        if let Some(time) = input.time.as_mut() {
            *time += ready.duration_since(now).as_secs_f64();
        }
        self.next = Some(next_deadline(due, ready, step));
    }
}
// Keep phase across small scheduler delays, reset after idle or a slow frame.
fn next_deadline(due: Instant, now: Instant, step: Duration) -> Instant {
    if now < due || now.duration_since(due) >= step {
        now + step
    } else {
        due + step
    }
}

#[test]
fn design_frame_clock_recovers_after_idle() {
    let now = Instant::now();
    let step = Duration::from_secs_f64(1. / 240.);
    assert_eq!(
        next_deadline(now, now + Duration::from_micros(80), step),
        now + step
    );
    let later = now + Duration::from_secs(5);
    assert_eq!(next_deadline(now, later, step), later + step);
    println!("Active Windows target: {:?} Hz", fastest());
}
