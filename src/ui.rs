use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        UI::{Controls::*, HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

use crate::{
    App, Status, bind, edit::Mode, layout::*, overlay::attribute, shortcuts::ACTIONS, wide,
};

pub mod draw;
pub mod friends;
pub const DRAWING: usize = 55;
pub const CLASS: *const u16 = w!("Sideview.Controls");
pub const PICK: usize = 10;
pub const CORNER: usize = 20;
pub const SIZE: usize = 30;
pub const SLIDER: usize = 40;
pub const ZOOM: usize = 41;
pub const TOGGLE: usize = 50;
pub const EDIT: usize = 51;
pub const CROP: usize = 52;
pub const RESET: usize = 53;
pub const KEYBINDS: usize = 54;
pub const RECORD: usize = 60;
pub const CLEAR: usize = 70;
pub const DEFAULT_KEYS: usize = 80;
pub const CANCEL_KEYS: usize = 81;
pub const SAVE_KEYS: usize = 82;
const WIDTH: i32 = 480;
const HEIGHT: i32 = 564;
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

const BG: u32 = 0x313338;
const FOOTER: u32 = 0x2b2d31;
const PANEL: u32 = 0x4e5058;
const EDGE: u32 = 0x41434a;
const TEXT: u32 = 0xf2f3f5;
const MUTED: u32 = 0xb5bac1;
const ACCENT: u32 = 0x5865f2;
const GREEN: u32 = 0x58d68d;
const WARN: u32 = 0xf0b232;
const SCREEN: u32 = 0x1e1f22;

pub(crate) fn rgb(c: u32) -> COLORREF {
    (c >> 16) | (c & 0xff00) | ((c & 0xff) << 16)
}

fn px(n: i32, dpi: u32) -> i32 {
    (n * dpi as i32 + 48) / 96
}

// Keep both bottom actions accessible on a small screen at high scaling.
pub fn window_size(dpi: u32, work: RECT) -> (i32, i32, u32) {
    let mut r = RECT::default();
    unsafe {
        AdjustWindowRectExForDpi(&mut r, STYLE, 0, 0, dpi);
    }
    let (frame_w, frame_h) = (r.right - r.left, r.bottom - r.top);
    let available_w = work.right - work.left - frame_w - 8;
    let available_h = work.bottom - work.top - frame_h - 8;
    let fit = (available_w * 96 / WIDTH).min(available_h * 96 / HEIGHT);
    let scale = if fit > 0 { dpi.min(fit as u32) } else { dpi };
    (
        px(WIDTH, scale) + frame_w,
        px(HEIGHT, scale) + frame_h,
        scale,
    )
}

pub fn create(instance: HINSTANCE, procedure: WNDPROC) -> Result<(HWND, u32), &'static str> {
    unsafe {
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        };
        if InitCommonControlsEx(&controls) == 0 {
            return Err("Windows couldn't initialize the slider.");
        }
        let class = WNDCLASSW {
            lpfnWndProc: procedure,
            hInstance: instance,
            hIcon: LoadIconW(instance, 1usize as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let mut work = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0);
        let (w, h, scale) = window_size(GetDpiForSystem(), work);
        let x = work.left + ((work.right - work.left - w) / 2).max(0);
        let y = work.top + ((work.bottom - work.top - h) / 2).max(0);
        let hwnd = CreateWindowExW(
            0,
            CLASS,
            wide(concat!("Sideview ", env!("CARGO_PKG_VERSION"))).as_ptr(),
            STYLE,
            x,
            y,
            w,
            h,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err("Windows couldn't open Sideview.");
        }
        attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        attribute(hwnd, DWMWA_CAPTION_COLOR, rgb(SCREEN));
        attribute(hwnd, DWMWA_TEXT_COLOR, rgb(TEXT));
        Ok((hwnd, scale))
    }
}

// Native buttons keep keyboard focus, Tab order, tool accessibility and press handling.
const KEY_HEIGHT: i32 = 31;

fn key_rows() -> impl Iterator<Item = (usize, i32)> {
    // Keep UI order separate from the persisted action indices.
    const ORDER: [usize; bind::COUNT] = [3, 0, 1, 2, 4, 5, 6, 7];
    ORDER
        .into_iter()
        .enumerate()
        .map(|(row, i)| (i, 96 + row as i32 * (KEY_HEIGHT + 8)))
}

pub fn controls(hwnd: HWND, dpi: u32, create: bool) -> Result<(), &'static str> {
    let button = |id: usize, label: &str, x, y, w, h| unsafe {
        let (x, y, w, h) = (px(x, dpi), px(y, dpi), px(w, dpi), px(h, dpi));
        if create {
            let b = CreateWindowExW(
                0,
                w!("BUTTON"),
                wide(label).as_ptr(),
                (if id < RECORD { WS_VISIBLE } else { 0 })
                    | WS_CHILD
                    | WS_TABSTOP
                    | BS_OWNERDRAW as u32,
                x,
                y,
                w,
                h,
                hwnd,
                id as HMENU,
                null_mut(),
                null(),
            );
            if b.is_null() {
                return Err("Windows couldn't create the overlay controls.");
            }
        } else {
            MoveWindow(GetDlgItem(hwnd, id as i32), x, y, w, h, 1);
        }
        Ok(())
    };
    button(DRAWING, "Live drawing", 212, 15, 120, 32)?;
    button(PICK, "Choose a window", 24, 116, 432, 42)?;
    let positions = [(36, 220), (154, 220), (154, 288), (36, 288)];
    for (i, (x, y)) in positions.into_iter().enumerate() {
        button(CORNER + i, CORNERS[i], x, y, 48, 28)?;
    }
    for (i, width) in WIDTHS.into_iter().enumerate() {
        button(
            SIZE + i,
            &format!("Width {width}%"),
            236 + 56 * i as i32,
            208,
            52,
            36,
        )?;
    }
    for (id, title, x, y, w, min, max) in [
        (SLIDER, w!("Transparency"), 236, 280, 220, 0, 100),
        (ZOOM, w!("Zoom"), 24, 369, 190, 100, 400),
        (draw::WIDTH, w!("Brush size"), 24, 336, 202, 1, 64),
        (draw::OPACITY, w!("Brush opacity"), 254, 336, 202, 1, 100),
        (draw::FADE, w!("Fade duration"), 126, 375, 230, 0, 60),
    ] {
        unsafe {
            let (x, y, w, h) = (px(x, dpi), px(y, dpi), px(w, dpi), px(26, dpi));
            let slider = if create {
                let control = CreateWindowExW(
                    0,
                    TRACKBAR_CLASSW,
                    title,
                    WS_CHILD
                        | (if id < RECORD { WS_VISIBLE } else { 0 })
                        | WS_TABSTOP
                        | TBS_HORZ
                        | TBS_NOTICKS
                        | TBS_FIXEDLENGTH,
                    x,
                    y,
                    w,
                    h,
                    hwnd,
                    id as HMENU,
                    null_mut(),
                    null(),
                );
                if control.is_null() {
                    return Err("Windows couldn't create a slider.");
                }
                SendMessageW(control, TBM_SETRANGE, 0, min | (max << 16));
                SendMessageW(
                    control,
                    TBM_SETPAGESIZE,
                    0,
                    if id == draw::FADE { 2 } else { 10 },
                );
                control
            } else {
                let control = GetDlgItem(hwnd, id as i32);
                MoveWindow(control, x, y, w, h, 1);
                control
            };
            SendMessageW(slider, TBM_SETTHUMBLENGTH, px(20, dpi) as usize, 0);
        }
    }
    button(CROP, "Crop", 236, 352, 96, 36)?;
    button(RESET, "Reset view", 340, 352, 116, 36)?;
    button(KEYBINDS, "Keybinds", 328, 445, 128, 33)?;
    button(EDIT, "Edit overlay", 24, 507, 210, 39)?;
    button(TOGGLE, "Show overlay", 246, 507, 210, 39)?;
    for (i, y) in key_rows() {
        button(RECORD + i, ACTIONS[i], 188, y, 222, KEY_HEIGHT)?;
        button(
            CLEAR + i,
            &format!("Clear {}", ACTIONS[i]),
            418,
            y,
            38,
            KEY_HEIGHT,
        )?;
    }
    button(DEFAULT_KEYS, "Restore defaults", 24, 438, 156, 36)?;
    button(CANCEL_KEYS, "Cancel", 24, 507, 210, 39)?;
    button(SAVE_KEYS, "Save changes", 246, 507, 210, 39)?;
    friends::controls(hwnd, dpi, create, button)?;
    draw::controls(button)?;
    Ok(())
}

pub fn switch_page(app: &App) {
    let keys = app.hotkeys.draft.get().is_some();
    unsafe {
        app.hover.set(null_mut());
        for id in PICK..=friends::LAST {
            let child = GetDlgItem(app.hwnd, id as i32);
            if !child.is_null() {
                let show = if keys {
                    (RECORD..=SAVE_KEYS).contains(&id)
                } else if app.drawing.page.get() {
                    if app.drawing.friends.page.get() {
                        id >= friends::BACK
                    } else {
                        (draw::BACK..=draw::FRIENDS).contains(&id)
                    }
                } else {
                    id < RECORD
                };
                ShowWindow(child, if show { SW_SHOWNA } else { SW_HIDE });
            }
        }
        if GetForegroundWindow() == app.hwnd {
            let focus = if keys {
                RECORD + 3
            } else if app.drawing.page.get() {
                if app.drawing.friends.page.get() {
                    friends::BACK
                } else {
                    draw::BACK
                }
            } else {
                KEYBINDS
            };
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(GetDlgItem(
                app.hwnd,
                focus as i32,
            ));
        }
    }
    refresh(app);
}

fn record_label(app: &App, i: usize) -> String {
    if app.hotkeys.recording.get() == Some(i) {
        return "Press keys…".into();
    }
    let keys = app
        .hotkeys
        .draft
        .get()
        .unwrap_or_else(|| app.hotkeys.current.get());
    bind::label(keys[i])
}

pub fn refresh_zoom(app: &App) {
    unsafe {
        let slider = GetDlgItem(app.hwnd, ZOOM as i32);
        let zoom = app.settings.get().crop.zoom as isize;
        if SendMessageW(slider, crate::TBM_GETPOS, 0, 0) != zoom {
            SendMessageW(slider, TBM_SETPOS, 1, zoom);
        }
        InvalidateRect(slider, null(), 0);
        let c = Canvas {
            dc: null_mut(),
            dpi: app.dpi.get(),
        };
        InvalidateRect(app.hwnd, &c.rect([24, 343, 190, 25]), 0);
    }
}

fn edit_label(app: &App) -> &'static str {
    if app.editor.mode.get() == Mode::Locked {
        "Edit overlay"
    } else {
        "Lock overlay"
    }
}

fn crop_label(app: &App) -> &'static str {
    if app.editor.mode.get() == Mode::Crop {
        "Cancel crop"
    } else {
        "Crop"
    }
}

pub fn refresh_percentage(app: &App, hint_changed: bool) {
    unsafe {
        // The native trackbar only invalidates the old and new thumb positions.
        // Redraw the colored fill between them, including on large jumps.
        InvalidateRect(GetDlgItem(app.hwnd, SLIDER as i32), null(), 0);
        let c = Canvas {
            dc: null_mut(),
            dpi: app.dpi.get(),
        };
        InvalidateRect(app.hwnd, &c.rect([376, 254, 80, 25]), 0);
        if hint_changed {
            InvalidateRect(app.hwnd, &c.rect([24, 45, 432, 30]), 0);
        }
    }
}

pub fn refresh(app: &App) {
    if app.drawing.page.get() {
        if app.drawing.friends.page.get() {
            friends::sync(app)
        } else {
            draw::sync(app)
        }
    }
    refresh_zoom(app);
    unsafe {
        if app.hotkeys.draft.get().is_some() {
            for (i, action) in ACTIONS.iter().enumerate() {
                let name = format!("{action}, {}", record_label(app, i));
                SetWindowTextW(
                    GetDlgItem(app.hwnd, (RECORD + i) as i32),
                    wide(&name).as_ptr(),
                );
            }
        }
        SetWindowTextW(
            GetDlgItem(app.hwnd, EDIT as i32),
            wide(edit_label(app)).as_ptr(),
        );
        SetWindowTextW(
            GetDlgItem(app.hwnd, CROP as i32),
            wide(crop_label(app)).as_ptr(),
        );
        let source = app.source.borrow();
        let title = source
            .as_ref()
            .map_or("Choose a window", |s| s.title.as_str());
        SetWindowTextW(GetDlgItem(app.hwnd, PICK as i32), wide(title).as_ptr());
        SetWindowTextW(
            GetDlgItem(app.hwnd, TOGGLE as i32),
            wide(app.status.get().button()).as_ptr(),
        );
        RedrawWindow(
            app.hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
    }
}

struct Canvas {
    dc: HDC,
    dpi: u32,
}

impl Canvas {
    fn p(&self, x: i32) -> i32 {
        px(x, self.dpi)
    }
    fn rect(&self, [x, y, w, h]: [i32; 4]) -> RECT {
        RECT {
            left: self.p(x),
            top: self.p(y),
            right: self.p(x + w),
            bottom: self.p(y + h),
        }
    }

    fn fill(&self, r: RECT, color: u32) {
        unsafe {
            SetDCBrushColor(self.dc, rgb(color));
            FillRect(self.dc, &r, GetStockObject(DC_BRUSH) as _);
        }
    }

    fn panel(&self, r: RECT, radius: i32, fill: u32, stroke: u32) {
        unsafe {
            let brush = SelectObject(self.dc, GetStockObject(DC_BRUSH));
            let pen = SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCBrushColor(self.dc, rgb(fill));
            SetDCPenColor(self.dc, rgb(stroke));
            let curve = self.p(2 * radius);
            RoundRect(self.dc, r.left, r.top, r.right, r.bottom, curve, curve);
            SelectObject(self.dc, pen);
            SelectObject(self.dc, brush);
        }
    }

    fn label(&self, mut r: RECT, text: &str, size: i32, color: u32, flags: u32) {
        unsafe {
            let weight = if size < 0 { FW_SEMIBOLD } else { FW_NORMAL };
            let font = CreateFontW(
                -self.p(size.abs()),
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                w!("Segoe UI"),
            );
            let original = SelectObject(self.dc, font);
            SetBkMode(self.dc, TRANSPARENT as i32);
            SetTextColor(self.dc, rgb(color));
            DrawTextW(
                self.dc,
                wide(text).as_ptr(),
                -1,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | flags,
            );
            SelectObject(self.dc, original);
            DeleteObject(font);
        }
    }

    fn line(&self, a: (i32, i32), b: (i32, i32), color: u32) {
        unsafe {
            let pen = SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCPenColor(self.dc, rgb(color));
            MoveToEx(self.dc, self.p(a.0), self.p(a.1), null_mut());
            LineTo(self.dc, self.p(b.0), self.p(b.1));
            SelectObject(self.dc, pen);
        }
    }
}

fn paint_keybinds(c: &Canvas, app: &App, draft: bind::Binds) {
    let keys = &app.hotkeys;
    let active = keys.current.get();
    c.label(c.rect([24, 16, 280, 30]), "Keybinds", -22, TEXT, 0);
    if draft != active {
        c.label(
            c.rect([306, 18, 150, 26]),
            "Unsaved changes",
            -13,
            WARN,
            DT_RIGHT,
        );
    }
    c.label(
        c.rect([24, 44, 432, 24]),
        "Click a shortcut, then press the keys you want to use.",
        14,
        MUTED,
        0,
    );
    c.label(c.rect([24, 70, 164, 22]), "ACTION", -13, MUTED, 0);
    c.label(c.rect([188, 70, 222, 22]), "GLOBAL SHORTCUT", -13, MUTED, 0);
    for (i, y) in key_rows() {
        let unavailable = keys.missing(i) && draft[i] == active[i];
        c.label(
            c.rect([24, y, 161, if unavailable { 17 } else { KEY_HEIGHT }]),
            ACTIONS[i],
            -15,
            TEXT,
            0,
        );
        if unavailable {
            c.label(c.rect([24, y + 17, 161, 15]), "Unavailable", 12, WARN, 0);
        }
        c.line((24, y + KEY_HEIGHT + 4), (456, y + KEY_HEIGHT + 4), EDGE);
    }
    let error = keys.error.borrow();
    let (message, color) = if !error.is_empty() {
        (error.as_str(), WARN)
    } else if keys.recording.get().is_some() {
        (
            "Press Esc to cancel or Backspace to clear the shortcut.",
            0xb5baff,
        )
    } else {
        (
            "Use Ctrl or Alt with letters and numbers, or a function key.",
            MUTED,
        )
    };
    c.label(c.rect([24, 407, 432, 24]), message, 14, color, 0);
    c.label(
        c.rect([194, 438, 262, 36]),
        "Shortcuts work with Sideview minimized.",
        13,
        MUTED,
        DT_RIGHT,
    );
    c.fill(c.rect([0, 489, 480, 75]), FOOTER);
}

pub fn paint(app: &App) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(app.hwnd, &mut ps);
        let c = Canvas {
            dc,
            dpi: app.dpi.get(),
        };
        c.fill(ps.rcPaint, BG);
        if let Some(draft) = app.hotkeys.draft.get() {
            paint_keybinds(&c, app, draft);
            EndPaint(app.hwnd, &ps);
            return;
        }
        if app.drawing.page.get() {
            if app.drawing.friends.page.get() {
                friends::paint(&c, app)
            } else {
                draw::paint(&c, app)
            }
            EndPaint(app.hwnd, &ps);
            return;
        }
        let settings = app.settings.get();
        let editing = app.editor.mode.get() != Mode::Locked;
        let zoom = settings.crop.zoom;
        c.label(
            c.rect([24, 344, 125, 23]),
            if settings.crop.cropped() && zoom == 100 {
                "ZOOM · CROPPED"
            } else {
                "ZOOM"
            },
            -13,
            MUTED,
            0,
        );
        c.label(
            c.rect([150, 344, 64, 23]),
            &format!("{zoom}%"),
            -15,
            TEXT,
            DT_RIGHT,
        );
        let transparency = app.settings.get().transparency;
        c.label(c.rect([236, 255, 130, 23]), "TRANSPARENCY", -13, MUTED, 0);
        let value = if editing && transparency > 90 {
            format!("{transparency}% on lock")
        } else {
            format!("{transparency}%")
        };
        c.label(
            c.rect([376, 255, 80, 23]),
            &value,
            if editing && transparency > 90 {
                -12
            } else {
                -15
            },
            TEXT,
            DT_RIGHT,
        );
        // A normal drag only needs the percentage readout.
        if (ps.rcPaint.top >= c.p(254)
            && ps.rcPaint.bottom <= c.p(279)
            && ps.rcPaint.left >= c.p(376))
            || (ps.rcPaint.top >= c.p(343)
                && ps.rcPaint.bottom <= c.p(368)
                && ps.rcPaint.right <= c.p(214))
        {
            EndPaint(app.hwnd, &ps);
            return;
        }

        c.label(c.rect([24, 16, 280, 30]), "Stream Overlay", -22, TEXT, 0);
        let (state, color, hint) = match app.status.get() {
            Status::Idle => (
                "Off",
                MUTED,
                "Pop out your Discord stream and keep its window open.",
            ),
            Status::Showing if app.editor.mode.get() == Mode::Crop => (
                "Cropping",
                WARN,
                "Draw a box on the overlay around the area you want to keep.",
            ),
            Status::Showing if editing => (
                "Editing",
                WARN,
                "Drag to move  ·  Shift + drag to pan  ·  Scroll to zoom",
            ),
            Status::Showing => (
                "On",
                GREEN,
                "You can minimize Sideview. Keep the stream window open.",
            ),
            Status::Paused => (
                "Paused",
                WARN,
                "Restore the stream window to resume the overlay.",
            ),
            Status::Gone => (
                "Closed",
                WARN,
                "The window closed. Choose another stream to continue.",
            ),
            Status::Error => (
                "Unavailable",
                WARN,
                "Windows couldn't show this window. Try another source.",
            ),
        };
        let hint = if transparency == 100 && !editing {
            "The stream is invisible at 100% transparency."
        } else {
            hint
        };
        c.label(
            c.rect([310, 18, 146, 26]),
            &format!("●  {state}"),
            -14,
            color,
            DT_RIGHT,
        );
        c.label(
            c.rect([24, 46, 432, 28]),
            hint,
            14,
            if transparency == 100 { WARN } else { MUTED },
            0,
        );

        for (x, y, name) in [
            (24, 88, "STREAM WINDOW"),
            (24, 181, "POSITION"),
            (236, 181, "WIDTH"),
        ] {
            c.label(c.rect([x, y, 190, 22]), name, -13, MUTED, 0);
        }
        if settings.position.is_some() {
            c.label(
                c.rect([114, 181, 100, 22]),
                "Custom",
                -13,
                0xb5baff,
                DT_RIGHT,
            );
        }
        c.panel(c.rect([24, 208, 190, 120]), 6, SCREEN, SCREEN);
        for x in (51..200).step_by(17) {
            for y in (217..323).step_by(17) {
                c.fill(c.rect([x, y, 1, 1]), 0x4e5058);
            }
        }
        c.line((111, 268), (128, 268), 0x777b87);
        c.line((119, 260), (119, 277), 0x777b87);
        c.label(c.rect([236, 305, 110, 23]), "Solid", 13, MUTED, 0);
        c.label(
            c.rect([346, 305, 110, 23]),
            "Invisible",
            13,
            MUTED,
            DT_RIGHT,
        );

        let tip = if editing {
            "Right-click the overlay to lock it and let clicks pass through."
        } else {
            "Choose Edit overlay to drag it anywhere. Lock it to play."
        };
        c.label(c.rect([24, 400, 432, 22]), tip, 14, MUTED, 0);
        c.line((24, 434), (456, 434), EDGE);
        if (0..bind::COUNT).any(|i| app.hotkeys.missing(i)) {
            c.label(
                c.rect([24, 440, 293, 22]),
                "Shortcut unavailable",
                -14,
                WARN,
                0,
            );
            c.label(
                c.rect([24, 462, 293, 20]),
                "Open Keybinds to change it.",
                13,
                MUTED,
                0,
            );
        } else {
            let current = app.hotkeys.current.get();
            for (i, y, title) in [(3, 439, "Edit / lock"), (0, 461, "Show / hide")] {
                c.label(c.rect([24, y, 86, 22]), title, 13, MUTED, 0);
                c.label(
                    c.rect([116, y, 202, 22]),
                    &bind::label(current[i]),
                    -13,
                    TEXT,
                    0,
                );
            }
        }
        c.fill(c.rect([0, 489, 480, 75]), FOOTER);
        EndPaint(app.hwnd, &ps);
    }
}

// Keep the native trackbar for mouse capture, keyboard navigation and accessibility.
// The thumb position comes from the control itself, so drawing and hit tests agree.
pub fn draw_slider(app: &App, draw: &NMCUSTOMDRAW) -> LRESULT {
    if draw.dwDrawStage != CDDS_PREPAINT {
        return CDRF_DODEFAULT as isize;
    }
    let c = Canvas {
        dc: draw.hdc,
        dpi: app.dpi.get(),
    };
    let mut thumb = RECT::default();
    let mut bounds = RECT::default();
    let slider = draw.hdr.hwndFrom;
    unsafe {
        SendMessageW(slider, TBM_GETTHUMBRECT, 0, (&raw mut thumb) as LPARAM);
        GetClientRect(slider, &mut bounds);
    }
    c.fill(bounds, BG);
    let x = (thumb.left + thumb.right) / 2;
    let y = (thumb.top + thumb.bottom) / 2;
    let channel = RECT {
        left: c.p(12),
        right: bounds.right - c.p(12),
        top: y - c.p(3),
        bottom: y + c.p(3),
    };
    c.panel(channel, 3, PANEL, PANEL);
    if x > channel.left {
        c.panel(
            RECT {
                right: x,
                ..channel
            },
            3,
            ACCENT,
            ACCENT,
        );
    }
    let focused = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() == slider };
    let color = if focused || app.hover.get() == slider {
        0xffffff
    } else {
        TEXT
    };
    c.panel(thumb, 3, color, if focused { 0xb1b7ff } else { color });
    CDRF_SKIPDEFAULT as isize
}

pub fn draw_button(app: &App, item: &DRAWITEMSTRUCT) {
    let c = Canvas {
        dc: item.hDC,
        dpi: app.dpi.get(),
    };
    let rect = item.rcItem;
    let id = item.CtlID as usize;
    let s = app.settings.get();
    let down = item.itemState & ODS_SELECTED != 0;
    let focus = item.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS;
    let hot = item.hwndItem == app.hover.get();
    let normal = if down {
        0x404249
    } else if hot {
        0x6d6f78
    } else {
        PANEL
    };
    let primary = if down {
        0x3c45a5
    } else if hot {
        0x4752c4
    } else {
        ACCENT
    };
    let corner = (CORNER..CORNER + 4).contains(&id);
    c.fill(
        rect,
        if corner {
            SCREEN
        } else if matches!(
            id,
            TOGGLE | EDIT | CANCEL_KEYS | SAVE_KEYS | draw::DRAW | draw::INCOMING
        ) {
            FOOTER
        } else {
            BG
        },
    );
    let stroke = |base| if focus { 0x66c0ff } else { base };
    match id {
        _ if id >= friends::BACK => friends::button(&c, item, normal, primary, focus),
        _ if id >= draw::BACK => draw::button(&c, app, item, normal, primary, focus),
        DRAWING | KEYBINDS | DEFAULT_KEYS | CANCEL_KEYS | SAVE_KEYS => {
            let label = match id {
                DRAWING => "Live drawing",
                KEYBINDS => "Keybinds",
                DEFAULT_KEYS => "Restore defaults",
                CANCEL_KEYS => "Cancel",
                _ => "Save changes",
            };
            let fill = if matches!(id, SAVE_KEYS | DRAWING) {
                primary
            } else {
                normal
            };
            c.panel(rect, 5, fill, stroke(fill));
            c.label(rect, label, -14, 0xffffff, DT_CENTER);
        }
        _ if (RECORD..RECORD + bind::COUNT).contains(&id) => {
            let i = id - RECORD;
            let listening = app.hotkeys.recording.get() == Some(i);
            let fill = if listening {
                0x3c426f
            } else if hot {
                FOOTER
            } else {
                SCREEN
            };
            c.panel(
                rect,
                5,
                fill,
                if listening { 0x949cf7 } else { stroke(fill) },
            );
            c.label(rect, &record_label(app, i), -14, TEXT, DT_CENTER);
        }
        _ if (CLEAR..CLEAR + bind::COUNT).contains(&id) => {
            c.panel(rect, 5, normal, stroke(normal));
            c.label(rect, "×", -21, TEXT, DT_CENTER);
        }
        PICK => {
            let fill = if hot { 0x232428 } else { SCREEN };
            c.panel(rect, 5, fill, stroke(fill));
            c.panel(c.rect([14, 13, 19, 14]), 3, fill, MUTED);
            c.line((14, 17), (32, 17), MUTED);
            c.line((407, 19), (412, 24), TEXT);
            c.line((412, 24), (418, 18), TEXT);
            let source = app.source.borrow();
            let title = source
                .as_ref()
                .map_or("Choose a window", |s| s.title.as_str());
            c.label(
                c.rect([45, 0, 345, 42]),
                title,
                15,
                if source.is_some() { TEXT } else { MUTED },
                0,
            );
        }
        TOGGLE | EDIT | CROP | RESET => {
            let mode = app.editor.mode.get();
            let (label, accent) = match id {
                EDIT => (edit_label(app), mode != Mode::Locked),
                CROP => (crop_label(app), mode == Mode::Crop),
                RESET => ("Reset view", false),
                _ => (app.status.get().button(), mode == Mode::Locked),
            };
            let fill = if accent { primary } else { normal };
            c.panel(rect, 5, fill, stroke(fill));
            c.label(
                rect,
                label,
                if matches!(id, CROP | RESET) { -14 } else { -15 },
                0xffffff,
                DT_CENTER,
            );
        }
        _ if corner => {
            let chosen = s.position.is_none() && id == CORNER + s.corner;
            let fill = if chosen {
                primary
            } else if hot || down {
                normal
            } else {
                BG
            };
            c.panel(
                rect,
                4,
                fill,
                stroke(if chosen || hot { fill } else { PANEL }),
            );
            if chosen {
                for dy in [0, 1] {
                    c.line((18, 14 + dy), (22, 18 + dy), TEXT);
                    c.line((22, 18 + dy), (31, 9 + dy), TEXT);
                }
            }
        }
        _ if (SIZE..SIZE + 4).contains(&id) => {
            let fill = if id == SIZE + s.size { primary } else { normal };
            c.panel(rect, 4, fill, stroke(fill));
            c.label(
                rect,
                &format!("{}%", WIDTHS[id - SIZE]),
                -14,
                0xffffff,
                DT_CENTER,
            );
        }
        _ => {}
    }
}
