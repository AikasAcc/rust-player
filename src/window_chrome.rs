#[cfg(windows)]
mod placement;
use eframe::egui::{
    self, Color32, Context, PointerButton, Rect, Sense, Stroke, StrokeKind, Ui, ViewportCommand,
    pos2, vec2,
};
use raw_window_handle::HasWindowHandle;
#[cfg(windows)]
use raw_window_handle::RawWindowHandle;
#[cfg(windows)]
use std::cell::{Cell, RefCell};
#[cfg(windows)]
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL,
            DwmSetWindowAttribute,
        },
        Gdi::ScreenToClient,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT,
            HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, WM_NCDESTROY, WM_NCHITTEST,
        },
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(crate) enum Corners {
    Square,
    Small,
    #[default]
    Round,
}

#[cfg(any(windows, test))]
struct Caption {
    header: Rect,
    points_per_pixel: f32,
    excluded: Vec<Rect>,
}
#[cfg(any(windows, test))]
impl Caption {
    fn contains(&self, point: egui::Pos2) -> bool {
        let point = (point.to_vec2() * self.points_per_pixel).to_pos2();
        self.header.contains(point) && !self.excluded.iter().any(|r| r.contains(point))
    }
}
#[cfg(windows)]
const SUBCLASS: usize = 2;

#[cfg(windows)]
struct HitRegions {
    caption: RefCell<Caption>,
    alive: Cell<bool>,
}

#[cfg(windows)]
pub(super) struct NativeChrome {
    hwnd: HWND,
    regions: Box<HitRegions>,
    corners: Option<Corners>,
    pub corners_unavailable: bool,
}

#[cfg(windows)]
impl NativeChrome {
    pub fn new(window: &impl HasWindowHandle) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = HWND(handle.hwnd.get());
        let regions = Box::new(HitRegions {
            caption: RefCell::new(Caption {
                header: Rect::NOTHING,
                points_per_pixel: 1.,
                excluded: Vec::with_capacity(6),
            }),
            alive: Cell::new(true),
        });
        // Windows invokes the subclass on the UI thread. Its data stays boxed until removal.
        if !unsafe {
            SetWindowSubclass(
                hwnd,
                Some(hit_test),
                SUBCLASS,
                &*regions as *const HitRegions as usize,
            )
        }
        .as_bool()
        {
            return None;
        }
        Some(Self {
            hwnd,
            regions,
            corners: None,
            corners_unavailable: false,
        })
    }

    pub fn apply_corners(&mut self, corners: Corners) {
        if self.corners == Some(corners) || !self.regions.alive.get() {
            return;
        }
        self.corners = Some(corners);
        let preference = match corners {
            Corners::Square => DWMWCP_DONOTROUND,
            Corners::Small => DWMWCP_ROUNDSMALL,
            Corners::Round => DWMWCP_ROUND,
        };
        // DWM handles DPI, maximization and snapping. No per-frame region or
        // transparency changes, which would disable native corner smoothing.
        self.corners_unavailable = unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&preference).cast(),
                std::mem::size_of_val(&preference) as u32,
            )
        }
        .is_err();
    }

    pub fn set_caption(&self, header: Rect, controls: impl IntoIterator<Item = Rect>, scale: f32) {
        let mut caption = self.regions.caption.borrow_mut();
        caption.header = header;
        caption.points_per_pixel = scale.recip();
        caption.excluded.clear();
        caption
            .excluded
            .extend(controls.into_iter().filter(|r| r.intersects(header)));
    }
}

#[cfg(windows)]
impl Drop for NativeChrome {
    fn drop(&mut self) {
        if self.regions.alive.get() {
            unsafe {
                let _ = RemoveWindowSubclass(self.hwnd, Some(hit_test), SUBCLASS);
            }
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn hit_test(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        unsafe {
            (*(data as *const HitRegions)).alive.set(false);
            let _ = RemoveWindowSubclass(hwnd, Some(hit_test), SUBCLASS);
        }
    }
    let original = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message != WM_NCHITTEST || original.0 != HTCLIENT as isize {
        return original;
    }
    let mut point = POINT {
        x: i32::from(lparam.0 as i16),
        y: i32::from((lparam.0 >> 16) as i16),
    };
    if !unsafe { ScreenToClient(hwnd, &mut point) }.as_bool() {
        return original;
    }
    if !unsafe { IsZoomed(hwnd) }.as_bool() {
        let mut client = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
            let border = (unsafe { GetDpiForWindow(hwnd) }.max(96) * 6 / 96) as i32;
            let x = if point.x < border {
                -1
            } else if point.x >= client.right - border {
                1
            } else {
                0
            };
            let y = if point.y < border {
                -1
            } else if point.y >= client.bottom - border {
                1
            } else {
                0
            };
            let edge = match (x, y) {
                (-1, -1) => HTTOPLEFT,
                (0, -1) => HTTOP,
                (1, -1) => HTTOPRIGHT,
                (-1, 0) => HTLEFT,
                (1, 0) => HTRIGHT,
                (-1, 1) => HTBOTTOMLEFT,
                (0, 1) => HTBOTTOM,
                (1, 1) => HTBOTTOMRIGHT,
                _ => HTCLIENT,
            };
            if edge != HTCLIENT {
                return LRESULT(edge as isize);
            }
        }
    }
    let regions = unsafe { &*(data as *const HitRegions) };
    if regions
        .caption
        .borrow()
        .contains(pos2(point.x as f32, point.y as f32))
    {
        LRESULT(HTCAPTION as isize)
    } else {
        original
    }
}

/// Other systems keep their own window frame (see `main`), so there is no
/// native hit testing to set up.
#[cfg(not(windows))]
pub(super) struct NativeChrome {
    never: std::convert::Infallible,
}

#[cfg(not(windows))]
impl NativeChrome {
    pub fn new(_window: &impl HasWindowHandle) -> Option<Self> {
        None
    }

    pub fn set_caption(
        &self,
        _header: Rect,
        _rects: impl IntoIterator<Item = Rect>,
        _pixels_per_point: f32,
    ) {
        match self.never {}
    }
}

fn maximized(ctx: &Context) -> bool {
    ctx.input(|input| input.viewport().maximized.unwrap_or(false))
}

pub(super) fn title_drag(ui: &Ui, rect: Rect, zone: usize) {
    let title = ui.interact(
        rect,
        ui.id().with(("window drag", zone)),
        Sense::click_and_drag(),
    );
    if title.double_clicked_by(PointerButton::Primary) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized(ui.ctx())));
    } else if title.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

pub(super) fn buttons(ui: &mut Ui, xp: bool) {
    let maximized = maximized(ui.ctx());
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        // The header lays out actions right-to-left.
        for (index, label) in [
            "Close window",
            if maximized {
                "Restore window"
            } else {
                "Maximize window"
            },
            "Minimize window",
        ]
        .into_iter()
        .enumerate()
        {
            let response = ui.add(
                egui::Button::new("")
                    .frame(false)
                    .min_size(vec2(29.0, 28.0)),
            );
            // Native video surfaces cover egui overlays below the title bar.
            let mut hint = egui::Tooltip::for_enabled(&response);
            hint.popup = hint
                .popup
                .align(egui::emath::RectAlign::LEFT)
                .align_alternatives(&[])
                .gap(4.0);
            hint.show(|ui| {
                ui.label(label);
            });
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            let painter = ui.painter();
            let mut color = ui.visuals().weak_text_color();
            if xp {
                let fill = match (index == 0, response.hovered() || response.has_focus()) {
                    (true, true) => Color32::from_rgb(252, 98, 54),
                    (true, false) => Color32::from_rgb(210, 63, 31),
                    (false, true) => Color32::from_rgb(75, 156, 250),
                    (false, false) => Color32::from_rgb(37, 112, 220),
                };
                let rect = response.rect.shrink(1.5);
                painter.rect_filled(rect, 5, fill);
                painter.rect_stroke(
                    rect,
                    5,
                    Stroke::new(1.0_f32, Color32::WHITE),
                    StrokeKind::Inside,
                );
                painter.hline(
                    rect.left() + 4.0..=rect.right() - 4.0,
                    rect.top() + 2.0,
                    Stroke::new(1.0_f32, Color32::from_white_alpha(120)),
                );
                color = Color32::WHITE;
            } else if response.hovered() || response.has_focus() {
                let fill = if index == 0 {
                    color = Color32::WHITE;
                    Color32::from_rgb(168, 42, 53)
                } else {
                    color = ui.visuals().text_color();
                    ui.visuals().widgets.hovered.weak_bg_fill
                };
                painter.rect_filled(response.rect, 4, fill);
            }
            let center = response.rect.center();
            let stroke = Stroke::new(1.0_f32, color);
            match index {
                0 => {
                    painter
                        .line_segment([center + vec2(-4.0, -4.0), center + vec2(4.0, 4.0)], stroke);
                    painter
                        .line_segment([center + vec2(-4.0, 4.0), center + vec2(4.0, -4.0)], stroke);
                }
                1 if maximized => {
                    let front = Rect::from_center_size(center + vec2(-1.0, 1.0), vec2(7.0, 7.0));
                    let back = front.translate(vec2(2.0, -2.0));
                    painter.hline(back.x_range(), back.top(), stroke);
                    painter.vline(back.right(), back.y_range(), stroke);
                    painter.rect_stroke(front, 0, stroke, StrokeKind::Inside);
                }
                1 => {
                    painter.rect_stroke(
                        Rect::from_center_size(center, vec2(9.0, 9.0)),
                        0,
                        stroke,
                        StrokeKind::Inside,
                    );
                }
                _ => {
                    painter.hline(center.x - 4.5..=center.x + 4.5, center.y + 3.5, stroke);
                }
            }
            if response.clicked() {
                ui.ctx().send_viewport_cmd(match index {
                    0 => ViewportCommand::Close,
                    1 => ViewportCommand::Maximized(!maximized),
                    _ => ViewportCommand::Minimized(true),
                });
            }
        }
    });
}
/// Fallback for windows where native subclassing failed. `controls` are cut out: header
/// widgets, and floating dialogs that overlap the header. Windows treats the
/// zones as its own title bar and takes every click there before egui sees
/// it, so a dialog's close button inside a zone could never be clicked.
pub fn drag_zones(header: Rect, controls: impl IntoIterator<Item = Rect>) -> Vec<Rect> {
    let mut zones = vec![header];
    for control in controls {
        zones = zones
            .into_iter()
            .flat_map(|r| {
                let c = r.intersect(control);
                if !c.is_positive() {
                    return vec![r];
                }
                [
                    Rect::from_min_max(r.min, pos2(r.right(), c.top())),
                    Rect::from_min_max(pos2(r.left(), c.bottom()), r.max),
                    Rect::from_min_max(pos2(r.left(), c.top()), c.left_bottom()),
                    Rect::from_min_max(c.right_top(), pos2(r.right(), c.bottom())),
                ]
                .into_iter()
                .filter(Rect::is_positive)
                .collect()
            })
            .collect();
    }
    zones
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_caption_matches_fallback_around_overlapping_controls() {
        let header = Rect::from_min_max(pos2(0., 0.), pos2(800., 48.));
        let controls = [
            Rect::from_min_max(pos2(200., 6.), pos2(400., 40.)),
            Rect::from_min_max(pos2(310., 21.), pos2(700., 120.)),
        ];
        let caption = Caption {
            header,
            points_per_pixel: 1.,
            excluded: controls.to_vec(),
        };
        let zones = drag_zones(header, controls);
        let hidpi = Caption {
            header,
            points_per_pixel: 0.5,
            excluded: controls.to_vec(),
        };
        assert!(hidpi.contains(pos2(300., 40.)));
        assert!(!hidpi.contains(pos2(500., 40.)));
        for x in 0..800 {
            for y in 0..50 {
                let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                assert_eq!(caption.contains(p), zones.iter().any(|r| r.contains(p)));
            }
        }
    }

    #[test]
    fn window_corners_preserve_old_profiles_and_round_trip() {
        let mut library: crate::Library = serde_json::from_str("{}").unwrap();
        assert_eq!(library.window_corners, Corners::Round);
        for choice in [Corners::Small, Corners::Square, Corners::Round] {
            library.window_corners = choice;
            let json = serde_json::to_string(&library).unwrap();
            assert_eq!(
                serde_json::from_str::<crate::Library>(&json)
                    .unwrap()
                    .window_corners,
                choice
            );
        }
    }

    #[test]
    fn drag_includes_gap_and_excludes_controls() {
        let rect = |x, y, w, h| Rect::from_min_size(pos2(x, y), vec2(w, h));
        let zones = drag_zones(
            rect(0., 0., 1000., 48.),
            [rect(400., 10., 190., 28.), rect(800., 8., 199., 32.)],
        );
        let hit = |x, y| zones.iter().any(|r| r.contains(pos2(x, y)));
        assert!(hit(720., 24.) && hit(450., 4.) && hit(50., 24.));
        assert!(!hit(460., 20.) && !hit(950., 20.));
    }

    #[test]
    fn a_dialog_over_the_header_is_not_a_drag_zone() {
        let rect = |x, y, w, h| Rect::from_min_size(pos2(x, y), vec2(w, h));
        // An artwork window whose title bar and close button reach into the header.
        let dialog = rect(20., 10., 600., 700.);
        let zones = drag_zones(
            rect(0., 0., 1000., 48.),
            [rect(800., 8., 199., 32.), dialog],
        );
        let hit = |x, y| zones.iter().any(|r| r.contains(pos2(x, y)));
        assert!(
            !hit(600., 30.),
            "the dialog's close button must stay clickable"
        );
        assert!(hit(700., 24.) && hit(10., 24.) && hit(300., 4.));
    }
}
