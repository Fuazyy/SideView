use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use crate::{edit, layout::Settings};

pub fn display() -> RECT {
    unsafe {
        RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        }
    }
}

pub fn attribute(hwnd: HWND, id: i32, value: u32) {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            id as u32,
            (&raw const value).cast(),
            size_of::<u32>() as u32,
        );
    }
}

#[derive(PartialEq, Clone, Copy)]
struct Placement {
    source: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    alpha: u8,
    sample: [i32; 4],
    editing: bool,
}

pub struct Overlay {
    pub hwnd: HWND,
    thumbnail: Cell<isize>,
    last: Cell<Option<Placement>>,
}

impl Overlay {
    pub fn create(instance: HINSTANCE) -> Result<Self, &'static str> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(edit::preview_proc),
                hInstance: instance,
                // The thumbnail covers this brush except for the edit outline.
                hbrBackground: CreateSolidBrush(0x00f26558),
                lpszClassName: w!("Sideview.Preview"),
                ..Default::default()
            };
            RegisterClassW(&class);
            // A separate, unowned top-level window keeps the preview visible
            // when the user minimizes the control panel.
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class.lpszClassName,
                w!("Sideview preview"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err("Windows couldn't create the preview.");
            }
            attribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                DWMWCP_DONOTROUND as u32,
            );
            Ok(Self {
                hwnd,
                thumbnail: Cell::new(0),
                last: Cell::new(None),
            })
        }
    }

    pub fn hide(&self) {
        unsafe {
            if self.last.take().is_some() {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            let handle = self.thumbnail.take();
            if handle != 0 {
                DwmUnregisterThumbnail(handle);
            }
        }
    }

    pub fn show(
        &self,
        source: HWND,
        size: (i32, i32),
        settings: Settings,
        editing: bool,
    ) -> Result<(), ()> {
        unsafe {
            let r = settings.placement(display(), size);
            let sample = settings.crop.rect(size);
            let p = Placement {
                source,
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
                // Zero-alpha windows cannot receive mouse input. Give the
                // editor a faint minimum opacity, then restore it on lock.
                alpha: if editing {
                    settings.alpha().max(26)
                } else {
                    settings.alpha()
                },
                sample: [sample.left, sample.top, sample.right, sample.bottom],
                editing,
            };
            if self.last.get().is_some_and(|old| old.source != source) {
                self.hide();
            }
            let old = self.last.get();
            if old == Some(p) {
                return Ok(());
            }
            let mode_change = old.is_none_or(|v| v.editing != editing);
            if mode_change {
                let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
                let mask = (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
                let new_style = if editing { style & !mask } else { style | mask };
                if SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, new_style) == 0 {
                    return Err(());
                }
                InvalidateRect(self.hwnd, null(), 1);
            }
            if old.is_none_or(|v| v.alpha != p.alpha)
                && SetLayeredWindowAttributes(self.hwnd, 0, p.alpha, LWA_ALPHA) == 0
            {
                return Err(());
            }
            let resize = old.is_none_or(|v| v.w != p.w || v.h != p.h);
            if mode_change || resize || old.is_none_or(|v| v.x != p.x || v.y != p.y) {
                let flags = SWP_NOACTIVATE
                    | if mode_change {
                        SWP_FRAMECHANGED
                    } else {
                        SWP_NOZORDER
                    };
                if SetWindowPos(self.hwnd, HWND_TOPMOST, p.x, p.y, p.w, p.h, flags) == 0 {
                    return Err(());
                }
            }
            // Moving the window and adjusting transparency don't require any
            // change to the thumbnail or its source.
            if !mode_change && !resize && old.is_some_and(|v| v.sample == p.sample) {
                self.last.set(Some(p));
                return Ok(());
            }
            if self.thumbnail.get() == 0 {
                let mut handle = 0;
                if DwmRegisterThumbnail(self.hwnd, source, &mut handle) < 0 {
                    return Err(());
                }
                self.thumbnail.set(handle);
            }
            let border = edit::inset(p.w, p.h, editing);
            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_SOURCECLIENTAREAONLY
                    | DWM_TNP_RECTSOURCE,
                rcSource: sample,
                rcDestination: RECT {
                    left: border,
                    top: border,
                    right: p.w - border,
                    bottom: p.h - border,
                },
                fVisible: 1,
                fSourceClientAreaOnly: 1,
                ..Default::default()
            };
            if DwmUpdateThumbnailProperties(self.thumbnail.get(), &properties) < 0 {
                return Err(());
            }
            self.last.set(Some(p));
            if old.is_none() {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            Ok(())
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
