//! Two independent kinds of windows: ink is always click-through, and only
//! explicit drawing or zone selection creates a mouse/keyboard target.
use crate::ink::Canvas;
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    slice,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub const INPUT: u32 = WM_APP + 16;
pub const DOWN: usize = 1;
pub const MOVE: usize = 2;
pub const UP: usize = 3;
pub const CANCEL: usize = 4;
pub const UNDO: usize = 5;
pub const REDO: usize = 6;
pub const CLEAR: usize = 7;

// A top-down DIB lets the rasterizer write directly to the layered window's
// source DC. The selected bitmap has to outlive all uses of the pixel slice.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Dib {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 64_000_000 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                width,
                height,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }

    fn bgra(&mut self) -> &mut [u8] {
        unsafe {
            slice::from_raw_parts_mut(self.bits.cast(), (self.width * self.height * 4) as usize)
        }
    }

    fn present(&self, hwnd: HWND, x: i32, y: i32) -> bool {
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &POINT { x, y },
                &size,
                self.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn window(input: bool) -> HWND {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: if input {
                w!("Sideview.InkInput")
            } else {
                w!("Sideview.Ink")
            },
            lpfnWndProc: if input {
                Some(input_proc)
            } else {
                Some(DefWindowProcW)
            },
            ..Default::default()
        };
        RegisterClassW(&class);
        let mut flags = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        if !input {
            flags |= WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        }
        CreateWindowExW(
            flags,
            class.lpszClassName,
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    }
}

// Window regions are relative to the overlay's top-left corner. Include its
// size in the cache key because a surface can grow as new strokes are added.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Cutout {
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Cutout {
    fn intersection(zone: RECT, panel: RECT) -> Option<Self> {
        let left = zone.left.max(panel.left);
        let top = zone.top.max(panel.top);
        let right = zone.right.min(panel.right);
        let bottom = zone.bottom.min(panel.bottom);
        (left < right && top < bottom).then(|| Self {
            width: zone.right - zone.left,
            height: zone.bottom - zone.top,
            left: left - zone.left,
            top: top - zone.top,
            right: right - zone.left,
            bottom: bottom - zone.top,
        })
    }

    fn for_panel(zone: RECT, panel: HWND) -> Option<Self> {
        let mut bounds = RECT::default();
        // GetWindowRect includes the controller's draggable title bar.
        unsafe {
            if IsWindowVisible(panel) == 0
                || IsIconic(panel) != 0
                || GetWindowRect(panel, &mut bounds) == 0
            {
                return None;
            }
        }
        Self::intersection(zone, bounds)
    }

    fn contains(self, p: POINT) -> bool {
        (self.left..self.right).contains(&p.x) && (self.top..self.bottom).contains(&p.y)
    }

    // SetCapture continues delivering moves outside a window's region.
    // Intersect the entire segment with the blocked pixel rectangle so a
    // fast jump over the panel cannot join two marks across it.
    fn clip(self, a: POINT, b: POINT) -> Option<POINT> {
        let mut enter = 0.0_f64;
        let mut leave = 1.0_f64;
        for (start, end, lo, hi) in [
            (a.x, b.x, self.left, self.right),
            (a.y, b.y, self.top, self.bottom),
        ] {
            if start.max(end) < lo || start.min(end) >= hi {
                return None;
            }
            if end == start {
                continue;
            }
            // Integer coordinates are pixel centers. Subtract half a pixel
            // from each exclusive-edge coordinate to get the outer boundary.
            let edge = |v: i32| (f64::from(v - start) - 0.5) / f64::from(end - start);
            let (t1, t2) = (edge(lo), edge(hi));
            enter = enter.max(t1.min(t2));
            leave = leave.min(t1.max(t2));
            if enter > leave {
                return None;
            }
        }
        // Round the displacement toward the last known outside point.
        Some(POINT {
            x: a.x + (f64::from(b.x - a.x) * enter) as i32,
            y: a.y + (f64::from(b.y - a.y) * enter) as i32,
        })
    }
}

// A real hole lets the controls receive both client and non-client mouse
// events. Reuse the existing region until the overlap or bitmap size changes.
fn update_region(hwnd: HWND, panel: HWND, zone: RECT, previous: &Cell<Option<Cutout>>) -> bool {
    let next = Cutout::for_panel(zone, panel);
    if previous.get() == next {
        return true;
    }
    unsafe {
        let shape = if let Some(c) = next {
            let full = CreateRectRgn(0, 0, c.width, c.height);
            if full.is_null() {
                return false;
            }
            let gap = CreateRectRgn(c.left, c.top, c.right, c.bottom);
            if gap.is_null() {
                DeleteObject(full);
                return false;
            }
            let result = CombineRgn(full, full, gap, RGN_DIFF);
            DeleteObject(gap);
            if result == RGN_ERROR {
                DeleteObject(full);
                return false;
            }
            full
        } else {
            null_mut()
        };
        // Windows owns the region only after SetWindowRgn succeeds.
        if SetWindowRgn(hwnd, shape, 1) == 0 {
            if !shape.is_null() {
                DeleteObject(shape);
            }
            return false;
        }
    }
    previous.set(next);
    true
}

#[derive(Default)]
pub struct Surface {
    hwnd: HWND,
    dib: Option<Dib>,
    bounds: RECT,
    cutout: Cell<Option<Cutout>>,
}

impl Surface {
    #[cfg(test)]
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn refresh_panel(&mut self, panel: HWND) {
        if !self.hwnd.is_null() && !update_region(self.hwnd, panel, self.bounds, &self.cutout) {
            self.hide();
        }
    }

    pub fn render(&mut self, canvas: &Canvas, zone: RECT, now: u64, panel: HWND) {
        let width = zone.right - zone.left;
        let height = zone.bottom - zone.top;
        if width <= 0 || height <= 0 || canvas.is_empty() {
            return self.hide();
        }
        let Some((l, t, r, b)) = canvas.visible_bounds(width as u32, height as u32) else {
            return self.hide();
        };
        // Snap outwards to avoid reallocating the DIB for every new point.
        let left = l & !63;
        let top = t & !63;
        let right = ((r + 63) & !63).min(width);
        let bottom = ((b + 63) & !63).min(height);
        let size = (right - left, bottom - top);
        if self
            .dib
            .as_ref()
            .is_none_or(|d| (d.width, d.height) != size)
        {
            self.dib = None;
            self.dib = Dib::new(size.0, size.1);
        }
        let Some(dib) = self.dib.as_mut() else {
            return self.hide();
        };
        let pixels = dib.bgra();
        pixels.fill(0);
        canvas.render_region(
            pixels,
            width as u32,
            height as u32,
            now,
            (left, top, right, bottom),
        );
        if self.hwnd.is_null() {
            self.hwnd = window(false);
            if self.hwnd.is_null() {
                return self.hide();
            }
            // Best effort: avoid returning the received ink in a screen share.
            // Older Windows may fall back to blacking out the entire rectangle.
            #[cfg(not(test))]
            unsafe {
                let mut actual = WDA_NONE;
                if SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE) != 0
                    && (GetWindowDisplayAffinity(self.hwnd, &mut actual) == 0
                        || actual != WDA_EXCLUDEFROMCAPTURE)
                {
                    SetWindowDisplayAffinity(self.hwnd, WDA_NONE);
                }
            }
        }
        self.bounds = RECT {
            left: zone.left + left,
            top: zone.top + top,
            right: zone.left + right,
            bottom: zone.top + bottom,
        };
        if !dib.present(self.hwnd, self.bounds.left, self.bounds.top)
            || !update_region(self.hwnd, panel, self.bounds, &self.cutout)
        {
            return self.hide();
        }
        unsafe {
            if IsWindowVisible(self.hwnd) == 0 {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    pub fn hide(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(std::mem::take(&mut self.hwnd));
            }
        }
        self.dib = None;
        self.cutout.set(None);
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.hide();
    }
}

// A zero-alpha pixel lets clicks through even without WS_EX_TRANSPARENT.
// Keep 1/255 alpha inside the zone so clicks never reach the game underneath.
const CLEAR_ZONE: u32 = 0x01000000;
const DIM: u32 = 0x600a0b10;
const BORDER: u32 = 0xff7983ff;

fn frame(dib: &mut Dib, start: POINT, end: POINT) {
    let left = start.x.min(end.x) as usize;
    let right = start.x.max(end.x) as usize;
    let top = start.y.min(end.y) as usize;
    let bottom = start.y.max(end.y) as usize;
    let stride = dib.width as usize;
    let pixels = dib.pixels();
    for y in top..bottom {
        let row = &mut pixels[y * stride + left..y * stride + right];
        if y < top + 2 || y + 2 >= bottom || right - left <= 4 {
            row.fill(BORDER);
        } else {
            row[..2].fill(BORDER);
            row[2..right - left - 2].fill(CLEAR_ZONE);
            row[right - left - 2..].fill(BORDER);
        }
    }
}

fn hint(dib: &mut Dib) {
    let center = dib.width / 2;
    let mut rect = RECT {
        left: (center - 220).max(0),
        top: 24.min(dib.height),
        right: (center + 220).min(dib.width),
        bottom: 68.min(dib.height),
    };
    let stride = dib.width as usize;
    for y in rect.top..rect.bottom {
        let off = y as usize * stride;
        dib.pixels()[off + rect.left as usize..off + rect.right as usize].fill(0xff242529);
    }
    unsafe {
        let font = CreateFontW(
            -16,
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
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
        let previous = SelectObject(dib.dc, font);
        SetTextColor(dib.dc, 0x00ffffff);
        SetBkMode(dib.dc, TRANSPARENT as i32);
        DrawTextW(
            dib.dc,
            w!("Drag around the shared video    ·    Esc to cancel"),
            -1,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        GdiFlush();
        SelectObject(dib.dc, previous);
        DeleteObject(font);
    }
    // Ordinary GDI text can overwrite the alpha channel with zero.
    for y in rect.top..rect.bottom {
        let off = y as usize * stride;
        for px in &mut dib.pixels()[off + rect.left as usize..off + rect.right as usize] {
            *px |= 0xff000000;
        }
    }
}

// The callback uses this stable address only between start and stop. The
// parent can stop the session synchronously in response to any INPUT event.
#[derive(Default)]
pub struct Input(Box<InputState>);

#[derive(Default)]
struct InputState {
    hwnd: Cell<HWND>,
    parent: Cell<HWND>,
    previous: Cell<HWND>,
    zone: Cell<RECT>,
    cutout: Cell<Option<Cutout>>,
    selecting: Cell<bool>,
    drag: Cell<Option<POINT>>,
    current: Cell<POINT>,
    selection: Cell<Option<Dib>>,
    scheduled: Cell<bool>,
}

impl Input {
    pub fn hwnd(&self) -> HWND {
        self.0.hwnd.get()
    }

    pub fn refresh_panel(&self) {
        let state = &*self.0;
        if !self.hwnd().is_null()
            && !state.selecting.get()
            && !update_region(
                self.hwnd(),
                state.parent.get(),
                state.zone.get(),
                &state.cutout,
            )
        {
            state.send(CANCEL, POINT::default());
        }
    }

    pub fn start(&self, parent: HWND, zone: RECT, selecting: bool) -> bool {
        self.stop();
        let width = zone.right - zone.left;
        let height = zone.bottom - zone.top;
        let Some(mut dib) = Dib::new(width, height) else {
            return false;
        };
        if selecting {
            dib.pixels().fill(DIM);
            hint(&mut dib);
        } else {
            frame(
                &mut dib,
                POINT::default(),
                POINT {
                    x: width,
                    y: height,
                },
            );
        }
        let hwnd = window(true);
        if hwnd.is_null() {
            return false;
        }
        if !dib.present(hwnd, zone.left, zone.top)
            || (!selecting && !update_region(hwnd, parent, zone, &self.0.cutout))
        {
            unsafe {
                DestroyWindow(hwnd);
            }
            return false;
        }
        let state = &*self.0;
        state.hwnd.set(hwnd);
        state.parent.set(parent);
        state.zone.set(zone);
        state.selecting.set(selecting);
        // A static draw target doesn't need a local copy after presentation.
        state.selection.set(selecting.then_some(dib));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as *const InputState as isize);
            state.previous.set(GetForegroundWindow());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            #[cfg(not(test))]
            SetForegroundWindow(hwnd);
        }
        true
    }

    pub fn stop(&self) {
        let state = &*self.0;
        let hwnd = state.hwnd.take();
        if hwnd.is_null() {
            return;
        }
        state.selection.take();
        state.cutout.set(None);
        state.scheduled.set(false);
        state.drag.set(None);
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if GetCapture() == hwnd {
                ReleaseCapture();
            }
            let previous = state.previous.take();
            if GetForegroundWindow() == hwnd
                && IsWindow(previous) != 0
                && IsIconic(previous) == 0
                && IsWindowVisible(previous) != 0
            {
                SetForegroundWindow(previous);
            }
            DestroyWindow(hwnd);
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.stop();
    }
}

impl InputState {
    fn repaint(&self) {
        let Some(start) = self.drag.get() else { return };
        let Some(mut dib) = self.selection.take() else {
            return;
        };
        dib.pixels().fill(DIM);
        frame(&mut dib, start, self.current.get());
        let zone = self.zone.get();
        dib.present(self.hwnd.get(), zone.left, zone.top);
        self.selection.set(Some(dib));
    }

    fn send(&self, command: usize, point: POINT) {
        let zone = self.zone.get();
        let x = (zone.left + point.x) as u16 as isize;
        let y = (zone.top + point.y) as u16 as isize;
        unsafe {
            SendMessageW(self.parent.get(), INPUT, command, (y << 16) | x);
        }
    }

    fn mouse(&self, msg: u32, lp: LPARAM) {
        if msg != WM_LBUTTONDOWN && self.drag.get().is_none() {
            return;
        }
        let zone = self.zone.get();
        let (width, height) = (zone.right - zone.left, zone.bottom - zone.top);
        let (x, y) = (lp as i16 as i32, (lp >> 16) as i16 as i32);
        let mut point = POINT {
            x: x.clamp(0, width),
            y: y.clamp(0, height),
        };
        let mut outside = x < 0 || y < 0 || x >= width || y >= height;
        if let Some(cutout) = self.cutout.get() {
            if msg == WM_LBUTTONDOWN {
                if cutout.contains(point) {
                    return;
                }
            } else if let Some(clipped) = cutout.clip(self.current.get(), point) {
                point = clipped;
                outside = true;
            }
        }
        let hwnd = self.hwnd.get();
        self.current.set(point);
        if msg == WM_LBUTTONDOWN {
            self.drag.set(Some(point));
            unsafe {
                SetCapture(hwnd);
            }
            self.send(DOWN, point);
        } else if msg == WM_LBUTTONUP || (!self.selecting.get() && outside) {
            self.drag.set(None); // ReleaseCapture synchronously causes WM_CAPTURECHANGED.
            unsafe {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
            self.send(UP, point);
        } else {
            if self.selecting.get() && !self.scheduled.get() {
                // Redraw one selection frame per tick, even with a high-polling mouse.
                let timer = unsafe { SetTimer(hwnd, 1, 16, None) };
                self.scheduled.set(timer != 0);
                if timer == 0 {
                    self.repaint();
                }
            }
            self.send(MOVE, point);
        }
    }
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(state) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const InputState).as_ref()
        else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => state.mouse(msg, lp),
            WM_CAPTURECHANGED | WM_CANCELMODE if state.drag.take().is_some() => {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                state.send(CANCEL, POINT::default());
            }
            WM_RBUTTONUP | WM_CLOSE => state.send(CANCEL, POINT::default()),
            WM_KEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0 && !state.selecting.get();
                let command = match wp as u16 {
                    VK_ESCAPE => CANCEL,
                    VK_Z if ctrl && GetKeyState(VK_SHIFT as i32) < 0 => REDO,
                    VK_Y if ctrl => REDO,
                    VK_Z if ctrl => UNDO,
                    VK_DELETE if ctrl => CLEAR,
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                };
                state.send(command, POINT::default());
            }
            WM_TIMER if wp == 1 => {
                KillTimer(hwnd, 1);
                state.scheduled.set(false);
                state.repaint();
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn cutout_is_relative_to_the_visible_bitmap_and_clamps_to_edges() {
        let zone = rect(640, 50, 840, 200);
        assert!(Cutout::intersection(zone, rect(0, 0, 640, 200)).is_none());
        let gap = Cutout::intersection(zone, rect(600, 90, 800, 300)).unwrap();
        assert_eq!(
            [gap.left, gap.top, gap.right, gap.bottom],
            [0, 40, 160, 150]
        );
        assert!(gap.contains(POINT { x: 0, y: 40 }));
        assert!(!gap.contains(POINT { x: 160, y: 40 }));
        assert!(!gap.contains(POINT { x: 0, y: 150 }));
        let resized =
            Cutout::intersection(rect(640, 50, 980, 200), rect(600, 90, 800, 300)).unwrap();
        assert_ne!(resized, gap);
    }

    #[test]
    fn crossing_the_panel_ends_at_the_last_outside_pixel() {
        let gap = Cutout::intersection(rect(0, 0, 300, 300), rect(100, 50, 200, 150)).unwrap();
        let p = |x, y| POINT { x, y };
        for (a, b, want) in [
            (p(0, 70), p(250, 70), p(99, 70)),
            (p(250, 70), p(0, 70), p(200, 70)),
            (p(140, 0), p(140, 100), p(140, 49)),
            (p(140, 240), p(140, 90), p(140, 150)),
            (p(20, 20), p(260, 260), p(99, 99)),
            (p(200, 60), p(199, 60), p(200, 60)),
        ] {
            let clipped = gap.clip(a, b).unwrap();
            assert_eq!((clipped.x, clipped.y), (want.x, want.y));
            assert!(!gap.contains(clipped));
        }
        // The bounding box touches the cutout, but the line goes around it.
        assert!(gap.clip(p(40, 90), p(125, 0)).is_none());
        assert!(gap.clip(p(20, 150), p(250, 150)).is_none());
        assert!(gap.clip(p(99, 70), p(99, 70)).is_none());
    }
}
