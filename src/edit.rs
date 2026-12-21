use crate::{App, Status, crop::Crop, overlay, ui};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::SystemServices::{MK_CONTROL, MK_SHIFT},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Mode {
    #[default]
    Locked,
    Move,
    Crop,
}

#[derive(Clone, Copy)]
enum Drag {
    Move(i32, i32),
    Pan((f64, f64), Crop),
    Select((f64, f64)),
}

#[derive(Default)]
pub struct Editor {
    pub mode: Cell<Mode>,
    drag: Cell<Option<Drag>>,
    shade: Cell<HWND>,
    wheel: Cell<i32>,
}

pub fn inset(w: i32, h: i32, editing: bool) -> i32 {
    if editing && w.min(h) > 8 { 2 } else { 0 }
}

fn relative(x: i32, y: i32, w: i32, h: i32) -> (f64, f64) {
    let edge = inset(w, h, true);
    let axis = |n, span: i32| (n - edge) as f64 / (span - 2 * edge).max(1) as f64;
    (axis(x, w), axis(y, h))
}

impl Editor {
    pub fn cancel(&self) {
        self.drag.set(None);
        unsafe {
            let mask = self.shade.take();
            if !mask.is_null() {
                DestroyWindow(mask);
            }
        }
    }

    pub fn change(&self, preview: HWND, mode: Mode) {
        self.mode.set(mode);
        self.wheel.set(0);
        self.cancel();
        unsafe {
            if GetCapture() == preview {
                ReleaseCapture();
            }
        }
    }

    // During a selection, dim the part of the video that would be removed.
    // A GDI drawing on the preview itself would sit behind the DWM thumbnail.
    fn shade(&self, preview: HWND, bounds: RECT, start: (f64, f64), end: (f64, f64)) {
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let edge = inset(w, h, true);
        let axis =
            |n: f64, span: i32| edge + (n.clamp(0., 1.) * (span - 2 * edge) as f64).round() as i32;
        let (x1, y1) = (axis(start.0, w), axis(start.1, h));
        let (x2, y2) = (axis(end.0, w), axis(end.1, h));
        unsafe {
            let mut mask = self.shade.get();
            if mask.is_null() {
                let instance = GetWindowLongPtrW(preview, GWLP_HINSTANCE) as HINSTANCE;
                let class = WNDCLASSW {
                    hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
                    hInstance: instance,
                    lpfnWndProc: Some(DefWindowProcW),
                    lpszClassName: w!("Sideview.CropMask"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                mask = CreateWindowExW(
                    WS_EX_TOOLWINDOW
                        | WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_NOACTIVATE
                        | WS_EX_TOPMOST,
                    class.lpszClassName,
                    null(),
                    WS_POPUP,
                    bounds.left,
                    bounds.top,
                    w,
                    h,
                    preview,
                    null_mut(),
                    instance,
                    null(),
                );
                if mask.is_null() {
                    return;
                }
                self.shade.set(mask);
                SetLayeredWindowAttributes(mask, 0, 155, LWA_ALPHA);
            }
            let outer = CreateRectRgn(0, 0, w, h);
            let inner = CreateRectRgn(x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2));
            CombineRgn(outer, outer, inner, RGN_DIFF);
            DeleteObject(inner);
            // A successful SetWindowRgn transfers ownership to Windows.
            if SetWindowRgn(mask, outer, 1) == 0 {
                DeleteObject(outer);
            }
            if IsWindowVisible(mask) == 0 {
                ShowWindow(mask, SW_SHOWNOACTIVATE);
            }
            UpdateWindow(mask);
        }
    }
}

impl App {
    pub fn set_mode(&self, mode: Mode) {
        if mode != Mode::Locked {
            self.stop_input();
        }
        if mode != Mode::Locked && !self.status.get().enabled() {
            self.toggle(false);
        }
        let mode = if self.status.get() == Status::Showing {
            mode
        } else {
            Mode::Locked
        };
        self.editor.change(self.overlay.hwnd, mode);
        self.update();
        ui::refresh(self);
    }

    pub fn zoom(&self, value: u16, anchor: (f64, f64)) {
        let mut s = self.settings.get();
        if s.crop.zoom == value {
            return;
        }
        s.crop.zoom_to(value, anchor);
        self.settings.set(s);
        self.update();
        ui::refresh_zoom(self);
    }

    fn drag_update(&self, bounds: RECT, x: i32, y: i32, done: bool) {
        let Some(drag) = self.editor.drag.get() else {
            return;
        };
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let here = relative(x, y, w, h);
        let mut s = self.settings.get();
        match drag {
            Drag::Move(dx, dy) => {
                if x == dx && y == dy {
                    return;
                }
                s.move_to(
                    overlay::display(),
                    (bounds.left + x - dx, bounds.top + y - dy),
                    (w, h),
                );
            }
            Drag::Pan(start, mut crop) => {
                crop.pan((here.0 - start.0, here.1 - start.1));
                s.crop = crop;
            }
            Drag::Select(start) => {
                if !done {
                    self.editor.shade(self.overlay.hwnd, bounds, start, here);
                    return;
                }
                let clip = |n: f64| n.clamp(0., 1.);
                if (clip(start.0) - clip(here.0)).abs() * f64::from(w) < 5.0
                    || (clip(start.1) - clip(here.1)).abs() * f64::from(h) < 5.0
                {
                    return;
                }
                s.crop.select(start, here);
                self.editor.mode.set(Mode::Move);
            }
        }
        self.settings.set(s);
        self.update();
    }
}

// The preview is transparent to input except in explicit edit mode. All input
// is local to this window, with capture limited to the duration of a drag.
pub unsafe extern "system" fn preview_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        let app = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App).as_ref();
        let Some(app) = app else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        let editor = &app.editor;
        let mode = editor.mode.get();
        if msg == WM_CLOSE {
            if mode != Mode::Locked {
                app.set_mode(Mode::Locked);
            }
            return 0;
        }
        if mode == Mode::Locked {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        match msg {
            WM_SETCURSOR => {
                let cursor = if mode == Mode::Crop || GetKeyState(VK_CONTROL as i32) < 0 {
                    IDC_CROSS
                } else if GetKeyState(VK_SHIFT as i32) < 0 {
                    IDC_HAND
                } else {
                    IDC_SIZEALL
                };
                SetCursor(LoadCursorW(null_mut(), cursor));
                return 1;
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                editor.cancel();
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_RBUTTONUP => {
                app.set_mode(Mode::Locked);
                return 0;
            }
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP | WM_MOUSEWHEEL => {}
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        if msg == WM_MOUSEMOVE && editor.drag.get().is_none() {
            return 0;
        }
        let mut bounds = RECT::default();
        GetWindowRect(hwnd, &mut bounds);
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let x = lp as i16 as i32;
        let y = (lp >> 16) as i16 as i32;
        match msg {
            WM_LBUTTONDOWN => {
                let start = relative(x, y, w, h);
                let drag = if mode == Mode::Crop || wp & MK_CONTROL as usize != 0 {
                    Drag::Select(start)
                } else if wp & MK_SHIFT as usize != 0 {
                    Drag::Pan(start, app.settings.get().crop)
                } else {
                    Drag::Move(x, y)
                };
                editor.drag.set(Some(drag));
                SetCapture(hwnd);
            }
            WM_MOUSEMOVE => app.drag_update(bounds, x, y, false),
            WM_LBUTTONUP if editor.drag.get().is_some() => {
                app.drag_update(bounds, x, y, true);
                editor.cancel();
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                ui::refresh(app);
            }
            WM_MOUSEWHEEL if editor.drag.get().is_none() => {
                let delta = editor.wheel.get() + (wp >> 16) as i16 as i32;
                editor.wheel.set(delta % 120);
                let pct =
                    (i32::from(app.settings.get().crop.zoom) + 10 * (delta / 120)).clamp(100, 400);
                app.zoom(pct as u16, relative(x - bounds.left, y - bounds.top, w, h));
            }
            _ => {}
        }
        0
    }
}
