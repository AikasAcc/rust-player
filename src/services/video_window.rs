//! Keep the existing WebView visible while the main window is minimized.
//! WM_SIZE also fires when egui is no longer being repainted.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
use wry::{WebView, WebViewExtWindows};
thread_local! {
    static CURRENT:RefCell<Weak<VideoWindow>>=const {RefCell::new(Weak::new())};
}
const ID: usize = 0x52505954;

pub(super) struct VideoWindow {
    root: HWND,
    popup: Cell<HWND>,
    view: Weak<WebView>,
    bounds: Cell<wry::Rect>,
}
impl VideoWindow {
    pub fn install(
        frame: &impl HasWindowHandle,
        view: &Rc<WebView>,
        area: wry::Rect,
    ) -> Option<Rc<Self>> {
        let RawWindowHandle::Win32(handle) = frame.window_handle().ok()?.as_raw() else {
            return None;
        };
        let root = HWND(handle.hwnd.get());
        let this = Rc::new(Self {
            root,
            popup: Cell::default(),
            view: Rc::downgrade(view),
            bounds: Cell::new(area),
        });
        // SAFETY: the frame and WebView share this UI thread. No borrowed pointers
        // are stored by the subclass. The callback upgrades a weak reference.
        if !unsafe { SetWindowSubclass(root, Some(events), ID, 0) }.as_bool() {
            return None;
        }
        CURRENT.with(|slot| slot.replace(Rc::downgrade(&this)));
        if unsafe { IsIconic(root) }.as_bool() {
            this.detach();
        }
        Some(this)
    }
    pub fn layout(&self, area: wry::Rect) -> bool {
        self.bounds.set(area);
        self.popup.get().0 != 0
    }
    fn detach(&self) {
        if self.popup.get().0 != 0 {
            return;
        }
        let Some(view) = self.view.upgrade() else {
            return;
        };
        // SAFETY: only called on the window thread with live handles. The
        // top-level popup has no owner so Windows won't minimize it too.
        unsafe {
            let mut monitor = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(
                MonitorFromWindow(self.root, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
            .as_bool()
            {
                return;
            }
            let style = WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let mut rect = RECT {
                right: 400,
                bottom: 225,
                ..Default::default()
            };
            if AdjustWindowRectEx(&mut rect, style, false, ex).is_err() {
                return;
            }
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            let area = monitor.rcWork;
            let popup = CreateWindowExW(
                ex,
                w!("STATIC"),
                w!("Rust Player · YouTube"),
                style,
                area.right - w - 18,
                area.bottom - h - 18,
                w,
                h,
                None,
                None,
                None,
                None,
            );
            if popup.0 == 0 {
                return;
            }
            if !SetWindowSubclass(popup, Some(events), ID, 0).as_bool()
                || view.reparent(popup.0).is_err()
            {
                let _ = DestroyWindow(popup);
                return;
            }
            self.popup.set(popup);
            let mut client = RECT::default();
            let _ = GetClientRect(popup, &mut client);
            let _ = view.set_bounds(wry::Rect {
                position: wry::dpi::PhysicalPosition::new(0, 0).into(),
                size: wry::dpi::PhysicalSize::new(
                    client.right.max(200) as u32,
                    client.bottom.max(200) as u32,
                )
                .into(),
            });
            let _ = ShowWindow(popup, SW_SHOWNOACTIVATE);
        }
    }
    fn restore(&self) {
        let popup = self.popup.get();
        if popup.0 == 0 {
            return;
        }
        if let Some(view) = self.view.upgrade() {
            if view.reparent(self.root.0).is_err() {
                return;
            }
            let _ = view.set_bounds(self.bounds.get());
        }
        self.popup.set(HWND::default());
        // SAFETY: the child is detached and we own the popup.
        unsafe {
            let _ = DestroyWindow(popup);
        }
    }
}
impl Drop for VideoWindow {
    fn drop(&mut self) {
        // SAFETY: the UI thread owns both handles. No callback owns this state.
        unsafe {
            let _ = RemoveWindowSubclass(self.root, Some(events), ID);
        }
        self.restore();
    }
}
unsafe extern "system" fn events(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if (msg == WM_SIZE || msg == WM_CLOSE)
        && let Ok(Some(state)) = CURRENT.try_with(|v| v.borrow().upgrade())
    {
        if hwnd == state.root && msg == WM_SIZE {
            if wp.0 == SIZE_MINIMIZED as usize {
                state.detach()
            } else {
                state.restore()
            }
        } else if hwnd == state.popup.get() && msg == WM_CLOSE {
            // SAFETY: restore the root before destroying its temporary video host.
            unsafe {
                let _ = ShowWindow(state.root, SW_RESTORE);
            }
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
