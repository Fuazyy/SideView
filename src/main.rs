#![windows_subsystem = "windows"]

mod bind;
mod crop;
mod drawing;
#[cfg(test)]
mod drawing_test;
mod edit;
mod ink;
mod ink_windows;
mod layout;
mod link;
mod overlay;
#[cfg(test)]
mod preview_test;
mod profiles;
mod shortcuts;
mod source;
mod ui;

use std::{
    cell::{Cell, RefCell},
    env, fs,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{DRAWITEMSTRUCT, NM_CUSTOMDRAW, NMCUSTOMDRAW, NMHDR, TBM_SETPOS},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

use crop::Crop;
use edit::{Editor, Mode};
use layout::Settings;
use overlay::Overlay;
use shortcuts::Shortcuts;
use source::{Source, Watch};

// commctrl.h defines TBM_GETPOS as an alias for WM_USER.
const TBM_GETPOS: u32 = WM_USER;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Idle,
    Showing,
    Paused,
    Gone,
    Error,
}

impl Status {
    fn enabled(self) -> bool {
        matches!(self, Self::Showing | Self::Paused)
    }
    fn button(self) -> &'static str {
        if self.enabled() {
            "Hide overlay"
        } else {
            "Show overlay"
        }
    }
}

struct App {
    hwnd: HWND,
    dpi: Cell<u32>,
    hover: Cell<HWND>,
    overlay: Overlay,
    source: RefCell<Option<Source>>,
    watch: RefCell<Option<Watch>>,
    status: Cell<Status>,
    settings: Cell<Settings>,
    hotkeys: Shortcuts,
    drawing: drawing::Drawing,
    editor: Editor,
}

impl App {
    fn selected(&self) -> Option<HWND> {
        self.source.borrow().as_ref().map(|s| s.hwnd)
    }

    fn stop(&self, state: Status) {
        self.editor.change(self.overlay.hwnd, Mode::Locked);
        self.watch.take();
        self.overlay.hide();
        if state == Status::Gone {
            self.source.take();
        }
        self.status.set(state);
        self.preview_changed();
        ui::refresh(self);
    }

    fn update(&self) {
        if !self.status.get().enabled() {
            return;
        }
        let info = self
            .source
            .borrow()
            .as_ref()
            .filter(|s| s.valid())
            .map(|s| (s.hwnd, s.size()));
        let status = match info {
            None => return self.stop(Status::Gone),
            Some((_, None)) => {
                self.editor.change(self.overlay.hwnd, Mode::Locked);
                self.overlay.hide();
                Status::Paused
            }
            Some((hwnd, Some(size))) => {
                if self
                    .overlay
                    .show(
                        hwnd,
                        size,
                        self.settings.get(),
                        self.editor.mode.get() != Mode::Locked,
                    )
                    .is_err()
                {
                    return self.stop(Status::Error);
                }
                Status::Showing
            }
        };
        let changed = self.status.replace(status) != status;
        self.preview_changed();
        if changed {
            ui::refresh(self);
        }
    }

    fn start(&self) {
        if let Some(s) = self.source.borrow().as_ref() {
            self.watch.replace(Some(Watch::new(self.hwnd, s)));
        }
        self.status.set(Status::Showing);
        self.update();
        ui::refresh(self);
    }

    fn pick(&self, start: bool) {
        let button = unsafe { GetDlgItem(self.hwnd, ui::PICK as i32) };
        if let Some(s) = source::choose(self.hwnd, button, self.selected()) {
            self.editor.change(self.overlay.hwnd, Mode::Locked);
            self.watch.take();
            self.overlay.hide();
            self.source.replace(Some(s));
            if start {
                self.start();
            } else {
                self.stop(Status::Idle);
            }
        }
    }

    fn toggle(&self, from_keyboard: bool) {
        if self.status.get().enabled() {
            self.stop(Status::Idle);
        } else if self.selected().is_some() {
            self.start();
        } else if !from_keyboard {
            self.pick(true);
        }
    }

    fn command(&self, id: usize) {
        if id >= ui::draw::FRIENDS {
            return ui::friends::command(self, id);
        }
        if id == ui::DRAWING || id >= ui::draw::BACK {
            return self.draw_command(id);
        }
        if id >= ui::KEYBINDS {
            return self.shortcut_command(id);
        }
        let mut s = self.settings.get();
        match id {
            ui::PICK => return self.pick(self.status.get().enabled()),
            ui::TOGGLE => return self.toggle(false),
            ui::EDIT => {
                return self.set_mode(if self.editor.mode.get() == Mode::Locked {
                    Mode::Move
                } else {
                    Mode::Locked
                });
            }
            ui::CROP => {
                return self.set_mode(if self.editor.mode.get() == Mode::Crop {
                    Mode::Move
                } else {
                    Mode::Crop
                });
            }
            ui::RESET => {
                if self.editor.mode.get() != Mode::Locked {
                    self.editor.change(self.overlay.hwnd, Mode::Move);
                }
                s.crop = Crop::default();
            }
            _ if (ui::CORNER..ui::CORNER + layout::CORNERS.len()).contains(&id) => {
                s.corner = id - ui::CORNER;
                s.position = None;
            }
            _ if (ui::SIZE..ui::SIZE + layout::WIDTHS.len()).contains(&id) => {
                s.size = id - ui::SIZE
            }
            _ => return,
        }
        self.settings.set(s);
        self.update();
        ui::refresh(self);
    }

    fn transparency(&self, percent: u8) {
        let mut settings = self.settings.get();
        if settings.transparency != percent {
            let was_invisible = settings.transparency == 100;
            settings.transparency = percent;
            self.settings.set(settings);
            self.update();
            ui::refresh_percentage(self, was_invisible || percent == 100);
        }
    }

    fn hotkey(&self, id: usize) {
        let s = self.settings.get();
        match id {
            1 => self.toggle(true),
            2 => self.command(ui::CORNER + (s.corner + 1) % layout::CORNERS.len()),
            3 => self.command(ui::SIZE + (s.size + 1) % layout::WIDTHS.len()),
            4 if self.selected().is_some() => self.command(ui::EDIT),
            5 => self.draw_command(ui::draw::DRAW),
            6 => self.draw_command(ui::draw::INCOMING),
            7 => self.draw_command(ui::draw::SELECT),
            8 => self.draw_command(ui::draw::MONITOR),
            _ => {}
        }
    }

    fn hover(&self, child: HWND) {
        let old = self.hover.replace(child);
        if old != child {
            for hwnd in [old, child] {
                if !hwnd.is_null() {
                    unsafe {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // run() keeps the state alive until this window has been destroyed.
        // Windows can reenter the procedure, so use shared access throughout.
        let Some(app) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App).as_ref() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_WINDOWPOSCHANGED => {
                let result = DefWindowProcW(hwnd, msg, wp, lp);
                app.panel_moved();
                return result;
            }
            WM_PAINT => ui::paint(app),
            WM_ERASEBKGND => return 1,
            WM_DRAWITEM => {
                if let Some(item) = (lp as *const DRAWITEMSTRUCT).as_ref() {
                    ui::draw_button(app, item);
                }
                return 1;
            }
            WM_HSCROLL if lp != 0 && lp as HWND == GetDlgItem(hwnd, ui::SLIDER as i32) => {
                let percent = SendMessageW(lp as HWND, TBM_GETPOS, 0, 0);
                app.transparency(percent.clamp(0, 100) as u8);
            }
            WM_HSCROLL if lp != 0 && lp as HWND == GetDlgItem(hwnd, ui::ZOOM as i32) => {
                let zoom = SendMessageW(lp as HWND, TBM_GETPOS, 0, 0);
                app.zoom(zoom.clamp(100, 400) as u16, (0.5, 0.5));
            }
            WM_HSCROLL if lp != 0 => {
                let id = GetDlgCtrlID(lp as HWND) as usize;
                if (ui::draw::WIDTH..=ui::draw::FADE).contains(&id) {
                    app.draw_slider(id, SendMessageW(lp as HWND, TBM_GETPOS, 0, 0) as u32);
                }
            }
            WM_NOTIFY if lp != 0 => {
                let hdr = &*(lp as *const NMHDR);
                if matches!(
                    hdr.idFrom,
                    ui::SLIDER | ui::ZOOM | ui::draw::WIDTH..=ui::draw::FADE
                ) && hdr.code == NM_CUSTOMDRAW
                {
                    return ui::draw_slider(app, &*(lp as *const NMCUSTOMDRAW));
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_COMMAND if wp >> 16 == BN_CLICKED as usize => app.command(wp & 0xffff),
            WM_HOTKEY => app.registered_key(wp),
            WM_ACTIVATE if wp & 0xffff == WA_INACTIVE as usize => {
                app.stop_recording();
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_CTLCOLOREDIT => return ui::friends::edit_color(wp as _),
            WM_SETCURSOR => {
                let child = wp as HWND;
                if child != hwnd && IsChild(hwnd, child) != 0 {
                    app.hover(child);
                    let cursor = if ui::friends::is_edit(child) {
                        IDC_IBEAM
                    } else {
                        IDC_HAND
                    };
                    SetCursor(LoadCursorW(null_mut(), cursor));
                    return 1;
                }
                app.hover(null_mut());
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_DPICHANGED => {
                let r = &*(lp as *const RECT);
                let mut monitor = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                GetMonitorInfoW(MonitorFromRect(r, MONITOR_DEFAULTTONEAREST), &mut monitor);
                let (w, h, scale) = ui::window_size((wp & 0xffff) as u32, monitor.rcWork);
                app.dpi.set(scale);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let _ = ui::controls(hwnd, app.dpi.get(), false);
                ui::refresh(app);
                app.update();
            }
            WM_DISPLAYCHANGE => {
                app.stop_input();
                app.update();
                app.refresh_zones();
            }
            ink_windows::INPUT => app.draw_input(wp, lp),
            link::WAKE => app.network_events(),
            WM_TIMER if wp == drawing::TIMER => app.paint_ink(),
            source::REFRESH | source::CLOSED if app.selected() == Some(wp as HWND) => {
                if msg == source::CLOSED {
                    app.stop(Status::Gone);
                } else {
                    app.update();
                }
            }
            WM_TIMER if wp == source::SETTLED || wp == source::FALLBACK => {
                if wp == source::SETTLED {
                    KillTimer(hwnd, wp);
                }
                app.update();
            }
            WM_DESTROY => {
                app.shutdown_drawing();
                app.editor.change(app.overlay.hwnd, Mode::Locked);
                SetWindowLongPtrW(app.overlay.hwnd, GWLP_USERDATA, 0);
                app.watch.take();
                app.overlay.hide();
                app.hotkeys.shutdown(hwnd);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

fn read_settings(path: Option<&PathBuf>) -> Option<Settings> {
    parse_settings(&fs::read_to_string(path?).ok()?)
}

fn parse_settings(text: &str) -> Option<Settings> {
    let mut fields = text.split_whitespace();
    Some(Settings {
        corner: fields
            .next()?
            .parse::<usize>()
            .ok()
            .filter(|&v| v < layout::CORNERS.len())?,
        size: fields
            .next()?
            .parse::<usize>()
            .ok()
            .filter(|&v| v < layout::WIDTHS.len())?,
        transparency: fields.next()?.parse::<u8>().ok().filter(|&v| v <= 100)?,
        // Older versions store just the first three fields.
        position: match fields.next() {
            None | Some("-") => None,
            Some(value) => {
                let (x, y) = value.split_once(',')?;
                Some((x.parse().ok()?, y.parse().ok()?))
            }
        },
        crop: match fields.next() {
            None => Crop::default(),
            Some(token) => Crop::decode(token)?,
        },
    })
}

fn encode_settings(s: Settings) -> String {
    let position = s
        .position
        .map_or_else(|| "-".to_string(), |(x, y)| format!("{x},{y}"));
    format!(
        "{} {} {} {} {}\n",
        s.corner,
        s.size,
        s.transparency,
        position,
        s.crop.encode()
    )
}

#[test]
fn custom_view_round_trips_and_old_settings_still_load() {
    let mut s = parse_settings("3 1 17").unwrap();
    assert_eq!(s.position, None);
    assert!(!s.crop.cropped());
    s.position = Some((0, 32147));
    s.crop.select((0.12, 0.3), (0.71, 0.84));
    s.crop.zoom_to(243, (0.2, 0.7));
    let restored = parse_settings(&encode_settings(s)).unwrap();
    assert_eq!(s.position, restored.position);
    assert_eq!(s.crop, restored.crop);
}

#[test]
fn preferences_reject_out_of_range_values() {
    assert_eq!(parse_settings("3 2 97\n").unwrap().transparency, 97);
    for input in ["", "1 2", "0 3 -1", "4 0 50", "1 4 75", "1 1 101"] {
        assert!(parse_settings(input).is_none());
    }
}

fn run() -> Result<(), &'static str> {
    let mut args = env::args_os().skip(1);
    let requested = if args.next().as_deref() == Some("--source-hwnd".as_ref()) {
        Some(
            args.next()
                .and_then(|n| n.to_str()?.parse::<usize>().ok())
                .ok_or("Pass a decimal window handle to --source-hwnd.")? as HWND,
        )
    } else {
        None
    };
    let config = env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Sideview"));
    let prefs = config
        .as_ref()
        .filter(|_| requested.is_none())
        .map(|dir| dir.join("settings.txt"));
    let initial = read_settings(prefs.as_ref()).unwrap_or_default();

    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let other = FindWindowW(ui::CLASS, null());
        // A caller supplying a specific source (such as the synthetic
        // preview test) needs its own window, even if Sideview is open.
        if requested.is_none() && !other.is_null() {
            ShowWindow(other, SW_RESTORE);
            SetForegroundWindow(other);
            return Ok(());
        }
        let instance = GetModuleHandleW(null());
        let overlay = Overlay::create(instance)?;
        let (hwnd, scale) = ui::create(instance, Some(window_proc))?;
        let hotkeys = Shortcuts::start(hwnd, config.as_ref().map(|dir| dir.join("keybinds.txt")));
        let app = App {
            drawing: drawing::Drawing::load(config.as_deref()),
            editor: Editor::default(),
            hwnd,
            hotkeys,
            overlay,
            dpi: Cell::new(scale),
            source: RefCell::new(source::initial(requested)),
            hover: Cell::new(null_mut()),
            settings: Cell::new(initial),
            status: Cell::new(Status::Idle),
            watch: RefCell::new(None),
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const app) as isize);
        SetWindowLongPtrW(app.overlay.hwnd, GWLP_USERDATA, (&raw const app) as isize);
        if let Err(e) = ui::controls(hwnd, app.dpi.get(), true) {
            DestroyWindow(hwnd);
            return Err(e);
        }
        SendMessageW(
            GetDlgItem(hwnd, ui::SLIDER as i32),
            TBM_SETPOS,
            1,
            initial.transparency as isize,
        );
        ui::refresh(&app);
        ShowWindow(hwnd, SW_SHOWNORMAL);
        if requested.is_some() {
            app.start();
        }
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => {
                    DestroyWindow(hwnd);
                    return Err("Windows couldn't deliver messages to Sideview.");
                }
                0 => break,
                _ if app.shortcut_input(&msg) || app.drawing_key(&msg) => {}
                _ if msg.message == WM_KEYDOWN
                    && msg.wParam == VK_ESCAPE as usize
                    && app.editor.mode.get() != Mode::Locked =>
                {
                    app.set_mode(Mode::Locked)
                }
                _ => {
                    if IsDialogMessageW(hwnd, &msg) == 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
        if let Some(path) = prefs {
            let s = app.settings.get();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
                let _ = fs::write(path, encode_settings(s));
            }
        }
    }
    Ok(())
}

fn main() {
    if let Err(message) = run() {
        unsafe {
            MessageBoxW(
                null_mut(),
                wide(message).as_ptr(),
                w!("Sideview"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}
