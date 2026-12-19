//! Main-window placement in physical desktop pixels. Keep it local to the
//! profile so a shared theme never moves someone else's window.
use super::NativeChrome;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow,
    },
    UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SWP_NOACTIVATE, SWP_NOZORDER,
        SetWindowPos, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    },
};

#[derive(Debug, serde::Serialize, serde::Deserialize, PartialEq)]
struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    maximized: bool,
}

impl Placement {
    fn fit(&mut self, work: RECT) {
        self.width = self.width.min(work.right - work.left);
        self.height = self.height.min(work.bottom - work.top);
        self.x = self.x.clamp(work.left, work.right - self.width);
        self.y = self.y.clamp(work.top, work.bottom - self.height);
    }

    fn bounds(&self) -> Option<RECT> {
        if self.width < 1 || self.height < 1 {
            return None;
        }
        Some(RECT {
            left: self.x,
            top: self.y,
            right: self.x.checked_add(self.width)?,
            bottom: self.y.checked_add(self.height)?,
        })
    }
}

fn monitor_info(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info)
}

impl NativeChrome {
    pub(crate) fn save_placement(&self, folder: &std::path::Path) {
        if !self.regions.alive.get() {
            return;
        }
        let mut state = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(self.hwnd, &mut state) }.is_err() {
            return;
        }
        let Some(info) =
            monitor_info(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) })
        else {
            return;
        };
        // rcNormalPosition uses workspace coordinates even when minimized.
        let r = state.rcNormalPosition;
        let placement = Placement {
            x: r.left + (info.rcWork.left - info.rcMonitor.left),
            y: r.top + (info.rcWork.top - info.rcMonitor.top),
            width: r.right - r.left,
            height: r.bottom - r.top,
            maximized: state.showCmd == SW_SHOWMAXIMIZED.0 as u32
                || (state.showCmd == SW_SHOWMINIMIZED.0 as u32
                    && state.flags.contains(WPF_RESTORETOMAXIMIZED)),
        };
        if placement.bounds().is_some()
            && let Err(e) = crate::library::save_json(&placement, &folder.join("window.json"))
        {
            crate::diagnostics::append_shutdown(&format!("Could not save window position: {e}"));
        }
    }

    pub(crate) fn restore_placement(
        &self,
        folder: &std::path::Path,
        ctx: &eframe::egui::Context,
    ) -> Option<()> {
        let file = std::fs::File::open(folder.join("window.json")).ok()?;
        let mut placement: Placement = serde_json::from_reader(file).ok()?;
        let bounds = placement.bounds()?;
        let info = monitor_info(unsafe { MonitorFromRect(&bounds, MONITOR_DEFAULTTONEAREST) })?;
        placement.fit(info.rcWork);
        // Position before eframe reveals the first frame. No activation or Z-order change.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND::default(),
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .ok()?;
        if placement.maximized {
            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Maximized(true));
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn left_monitor_and_unplugged_monitor() {
        let mut p = Placement {
            x: -1350,
            y: 80,
            width: 1120,
            height: 680,
            maximized: false,
        };
        p.fit(RECT {
            left: -1440,
            top: 40,
            right: 0,
            bottom: 900,
        });
        assert_eq!((p.x, p.y), (-1350, 80));
        p.fit(RECT {
            left: 0,
            top: 0,
            right: 1024,
            bottom: 750,
        });
        assert_eq!((p.x, p.y, p.width, p.height), (0, 70, 1024, 680));
    }
    #[test]
    fn reject_invalid_dimensions_and_overflow() {
        let mut p = Placement {
            x: i32::MAX,
            y: 0,
            width: 900,
            height: 600,
            maximized: true,
        };
        assert!(p.bounds().is_none());
        p.x = 0;
        p.height = -1;
        assert!(p.bounds().is_none());
    }
}
