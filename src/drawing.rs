use crate::{
    App, Status,
    edit::Mode,
    ink::{Brush, Canvas, Event},
    ink_windows::{self as mouse, Input, Surface},
    link::{Link, Notice},
    overlay::display,
    ui::{self, draw::*},
    wide,
};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::{Path, PathBuf},
    ptr::null_mut,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{DataExchange::*, Memory::*},
    UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const TIMER: usize = 64;
const READY: &str = "Use Friends to save a teammate or send a one-time invite.";
const PAIRING: &str = "Paired  ·  Both of you can draw. Only marks are shared.";

fn now() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Activity {
    #[default]
    Off,
    Select,
    Draw,
}

// Values 0 and 1 match the old "follow preview" preference.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
#[repr(u8)]
pub enum ZoneMode {
    #[default]
    Manual = 0,
    Preview = 1,
    Monitor = 2,
}

type Point = (i32, i32);
type Zone = [i32; 4];

fn as_rect([left, top, right, bottom]: Zone) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}
fn box_of(a: Point, b: Point, screen: RECT) -> Option<Zone> {
    let left = a.0.min(b.0).max(screen.left);
    let top = a.1.min(b.1).max(screen.top);
    let right = a.0.max(b.0).min(screen.right);
    let bottom = a.1.max(b.1).min(screen.bottom);
    (right.saturating_sub(left) >= 20 && bottom.saturating_sub(top) >= 20)
        .then_some([left, top, right, bottom])
}
fn normalize(zone: RECT, p: Point) -> (f32, f32) {
    let axis = |v: i32, start: i32, end: i32| {
        ((v - start) as f32 / (end - start).max(1) as f32).clamp(0., 1.)
    };
    (
        axis(p.0, zone.left, zone.right),
        axis(p.1, zone.top, zone.bottom),
    )
}

#[derive(Default)]
struct Layer {
    canvas: Canvas,
    surface: Surface,
    dirty: bool,
    animating: bool,
    stamp: u64,
    received: u64,
}

impl Layer {
    fn apply(&mut self, e: Event, stamp: u64, received: u64) {
        self.stamp = stamp;
        self.received = received;
        self.canvas.apply(e, stamp);
        self.dirty = true;
    }
    fn receive(&mut self, bytes: &[u8], received: u64) -> bool {
        let Some((event, stamp)) = Event::from_packet(bytes) else {
            return false;
        };
        if stamp < self.stamp || stamp > i64::MAX as u64 {
            return false;
        }
        self.apply(event, stamp, received);
        true
    }
    fn paint(&mut self, zone: Option<RECT>, time: u64, panel: HWND) -> bool {
        // Hidden layers still receive edits, but have no backing bitmap or animation work.
        let Some(zone) = zone else {
            self.surface.hide();
            return false;
        };
        if self.animating || self.dirty {
            let at = self
                .stamp
                .saturating_add(time.saturating_sub(self.received));
            let state = self.canvas.frame_state(at);
            self.animating = state == Some(true);
            if state.is_some() {
                self.surface.render(&self.canvas, zone, at, panel);
            } else {
                self.surface.hide();
            }
            self.dirty = false;
        }
        self.animating
    }
}

#[derive(Default)]
pub struct Drawing {
    path: Option<PathBuf>,
    pub page: Cell<bool>,
    pub friends: ui::friends::Friends,
    pub brush: Cell<Brush>,
    pub hidden: Cell<bool>,
    pub solo: Cell<bool>,
    solo_hidden: Cell<bool>,
    pub zone_mode: Cell<ZoneMode>,
    manual: Cell<Option<Zone>>,
    preview: Cell<Option<Zone>>,
    pub activity: Cell<Activity>,
    pub input: Input,
    anchor: Cell<Option<Point>>,
    restore: Cell<bool>,
    restore_focus: Cell<bool>,
    panel_pinned: Cell<bool>,
    then_draw: Cell<bool>,
    last: Cell<Option<(Point, u64)>>,
    pub link: RefCell<Option<Link>>,
    pub connected: Cell<bool>,
    pub waiting: Cell<bool>,
    pub invite: RefCell<Option<String>>,
    pub lan: Cell<bool>,
    pub message: RefCell<String>,
    pub warning: Cell<bool>,
    local: RefCell<Layer>,
    peer: RefCell<Layer>,
    timer: Cell<bool>,
}

impl Drawing {
    #[cfg(test)]
    pub fn surfaces(&self) -> (HWND, HWND) {
        (
            self.local.borrow().surface.hwnd(),
            self.peer.borrow().surface.hwnd(),
        )
    }

    pub fn incoming_hidden(&self) -> bool {
        if self.solo.get() {
            self.solo_hidden.get()
        } else {
            self.hidden.get()
        }
    }

    pub fn load(config: Option<&Path>) -> Self {
        let d = Self {
            path: config.map(|dir| dir.join("drawing.txt")),
            message: RefCell::new(READY.into()),
            ..Default::default()
        };
        if let Some(text) = d.path.as_ref().and_then(|p| fs::read_to_string(p).ok()) {
            d.parse(&text, display());
        }
        d
    }
    fn parse(&self, text: &str, screen: RECT) {
        let mut parts = text.split_whitespace();
        if let Some(brush) = parts.next().and_then(Brush::decode) {
            self.brush.set(brush);
        }
        self.hidden.set(parts.next() == Some("1"));
        self.zone_mode.set(match parts.next() {
            Some("1") => ZoneMode::Preview,
            Some("2") => ZoneMode::Monitor,
            _ => ZoneMode::Manual,
        });
        let mut values = parts.map_while(|v| v.parse::<i32>().ok());
        if let [Some(l), Some(t), Some(r), Some(b)] = std::array::from_fn(|_| values.next()) {
            self.manual.set(box_of((l, t), (r, b), screen));
        }
    }
    fn encode(&self) -> String {
        let [l, t, r, b] = self.manual.get().unwrap_or_default();
        format!(
            "{} {} {} {l} {t} {r} {b}\n",
            self.brush.get().encode(),
            self.hidden.get() as u8,
            self.zone_mode.get() as u8
        )
    }
    fn save(&self) {
        if let Some(path) = &self.path
            && let Some(dir) = path.parent()
        {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(path, self.encode());
        }
    }
    pub fn zone(&self) -> Option<RECT> {
        match self.zone_mode.get() {
            ZoneMode::Manual => self.manual.get().map(as_rect),
            ZoneMode::Preview => self.preview.get().map(as_rect),
            ZoneMode::Monitor => Some(display()),
        }
    }
    fn covers_screen(&self) -> bool {
        let screen = display();
        self.zone().is_some_and(|r| {
            r.left == screen.left
                && r.top == screen.top
                && r.right == screen.right
                && r.bottom == screen.bottom
        })
    }
    fn reset_layers(&self) {
        self.last.set(None);
        self.local.take();
        self.peer.take();
    }
    pub(crate) fn config(&self) -> Result<&Path, &'static str> {
        self.path
            .as_deref()
            .and_then(Path::parent)
            .ok_or("No local folder for saving friends.")
    }
    pub(crate) fn say(&self, text: &str, warning: bool) {
        self.message.replace(text.into());
        self.warning.set(warning);
    }
    pub(crate) fn status(&self) {
        if self.solo.get() {
            let hint = if self.incoming_hidden() {
                "Test result hidden. Use Show incoming to see it again."
            } else if self.covers_screen() {
                "Draw anywhere at 1:1. Esc or right-click exits draw mode."
            } else {
                "Draw in a small zone to see a full-screen copy on this PC."
            };
            self.say(hint, false);
        } else if self.connected.get() {
            self.say(PAIRING, false);
        } else if self.link.borrow().is_none() {
            self.say(READY, false);
        } else if self.invite.borrow().is_some() {
            self.say(
                if self.lan.get() {
                    "LAN only  ·  Copy and send privately within 10 minutes."
                } else if self.friends.page.get() {
                    "Click Copy code and share it privately within 10 minutes."
                } else {
                    "Copy the private invite. Stay here until paired (10 min)."
                },
                false,
            );
        }
    }
}

impl App {
    pub fn panel_moved(&self) {
        let d = &self.drawing;
        d.input.refresh_panel();
        for layer in [&d.local, &d.peer] {
            if let Ok(mut layer) = layer.try_borrow_mut() {
                layer.surface.refresh_panel(self.hwnd);
            }
        }
    }

    fn pin_draw_panel(&self, visible: bool) {
        let d = &self.drawing;
        if d.panel_pinned.replace(visible) == visible {
            return;
        }
        unsafe {
            SetWindowPos(
                self.hwnd,
                if visible {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    fn request_frame(&self) {
        let d = &self.drawing;
        if !d.timer.get() {
            d.timer
                .set(unsafe { SetTimer(self.hwnd, TIMER, 16, None) } != 0);
        }
    }
    pub fn paint_ink(&self) {
        let d = &self.drawing;
        let time = now();
        // At 1:1, show just the received copy. Double painting would change
        // the apparent opacity and defeat the test of Hide incoming.
        let local_zone = if d.solo.get() && d.covers_screen() {
            None
        } else {
            d.zone()
        };
        let local = d.local.borrow_mut().paint(local_zone, time, self.hwnd);
        let peer = d
            .peer
            .borrow_mut()
            .paint((!d.incoming_hidden()).then(display), time, self.hwnd);
        if local || peer {
            self.request_frame();
        } else if d.timer.take() {
            unsafe {
                KillTimer(self.hwnd, TIMER);
            }
        }
    }
    fn draw_refresh(&self) {
        if self.drawing.page.get() {
            ui::refresh(self);
        }
    }
    fn transmit(&self, e: Event) {
        let d = &self.drawing;
        let t = now();
        d.local.borrow_mut().apply(e, t, t);
        self.request_frame();
        if d.solo.get() {
            // Exercise the same packet decoding, scaling and history as a
            // teammate's marks, with no endpoint, invite or network thread.
            let accepted = d.peer.borrow_mut().receive(&e.packet(t), t);
            debug_assert!(accepted);
        } else if d.connected.get() {
            let sent = d
                .link
                .borrow()
                .as_ref()
                .is_some_and(|link| link.send(e.packet(t)));
            if !sent {
                self.disconnect("Connection stalled. Create a fresh invite.", true);
            }
        }
    }
    fn finish_line(&self) {
        if self.drawing.last.take().is_some() {
            self.transmit(Event::End);
        }
    }
    fn history(&self, e: Event) {
        self.finish_line();
        self.transmit(e);
    }
    fn disconnect(&self, why: &str, warning: bool) {
        let d = &self.drawing;
        d.connected.set(false);
        d.waiting.set(false);
        d.link.take();
        d.invite.take();
        d.lan.set(false);
        d.reset_layers();
        d.say(why, warning);
        self.draw_refresh();
    }
    pub fn network_events(&self) {
        let d = &self.drawing;
        loop {
            // Release the RefCell borrow before any action that might close the link.
            let notice = d.link.borrow().as_ref().and_then(Link::poll);
            let Some(notice) = notice else { break };
            let lan = matches!(notice, Notice::InviteLan(_));
            d.waiting.set(matches!(notice, Notice::Waiting));
            match notice {
                Notice::Progress(message) => d.say(message, false),
                Notice::Waiting => d.say("Waiting for saved friend (10 minutes)…", false),
                Notice::Invite(code) | Notice::InviteLan(code) => {
                    d.invite.replace(Some(code));
                    d.lan.set(lan);
                    d.status();
                }
                Notice::Remember(profile) => {
                    if let Err(error) = ui::friends::remember(self, profile) {
                        return self.disconnect(error, true);
                    }
                }
                Notice::Connected => {
                    d.invite.take();
                    d.reset_layers();
                    d.connected.set(true);
                    d.status();
                    if d.friends.page.get() {
                        ui::friends::close(self);
                    }
                }
                Notice::Closed(message) => return self.disconnect(&message, true),
                Notice::Data(bytes) => {
                    if !d.connected.get() || !d.peer.borrow_mut().receive(&bytes, now()) {
                        return self.disconnect("Invalid drawing data. Disconnected.", true);
                    }
                    if !d.hidden.get() {
                        self.request_frame();
                    }
                    continue;
                }
            }
            self.draw_refresh();
        }
    }

    fn toggle_solo(&self) {
        let d = &self.drawing;
        if d.link.borrow().is_some() {
            d.say("Disconnect before starting a solo test.", true);
            return;
        }
        self.stop_input();
        d.reset_layers();
        d.solo_hidden.set(false);
        d.solo.set(!d.solo.get());
        d.status();
    }

    pub(crate) fn host_or_copy(&self) {
        let d = &self.drawing;
        let invite = d.invite.borrow().clone();
        if let Some(code) = invite {
            if copy_code(self.hwnd, &code) {
                d.say(
                    if d.friends.page.get() {
                        "Code copied. Send it to your friend privately."
                    } else if d.lan.get() {
                        "LAN invite copied. Send privately on the same network."
                    } else {
                        "Internet invite copied. Stay connected until they join."
                    },
                    false,
                );
            } else {
                d.say("Clipboard busy. Try copying the code again.", true);
            }
        } else if d.link.borrow().is_none() {
            d.say("Connecting to an internet relay…", false);
            d.link.replace(Some(Link::host(self.hwnd)));
        }
    }

    pub(crate) fn join_or_close(&self) {
        let d = &self.drawing;
        if d.link.borrow().is_some() {
            self.disconnect("Disconnected. You can draw locally.", false);
        } else if let Some(code) = read_code(self.hwnd) {
            d.say("Joining your teammate…", false);
            d.link.replace(Some(Link::join(self.hwnd, code)));
        } else {
            d.say(
                "Copy the full Sideview invite first, then click Join.",
                true,
            );
        }
    }
    pub fn stop_input(&self) {
        let d = &self.drawing;
        if d.activity.replace(Activity::Off) == Activity::Off {
            return;
        }
        self.finish_line();
        d.input.stop();
        self.pin_draw_panel(false);
        d.anchor.take();
        d.then_draw.set(false);
        if d.restore.take() {
            unsafe {
                if d.restore_focus.take() {
                    ShowWindow(self.hwnd, SW_SHOWNORMAL);
                    SetForegroundWindow(self.hwnd);
                } else {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
        self.draw_refresh();
    }
    fn begin_input(&self, select: bool) {
        let d = &self.drawing;
        let resume = d.activity.get() == Activity::Draw || d.then_draw.get();
        self.stop_input();
        if self.editor.mode.get() != Mode::Locked {
            self.set_mode(Mode::Locked);
        }
        let pick = select || d.zone().is_none();
        let region = if pick { display() } else { d.zone().unwrap() };
        if pick {
            d.then_draw.set(!select || resume);
        }
        // Only the temporary selection mask needs an unobstructed desktop.
        // In draw mode the panel stays usable, even in a 1:1 zone.
        if pick {
            unsafe {
                if IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 {
                    d.restore.set(true);
                    d.restore_focus.set(GetForegroundWindow() == self.hwnd);
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
        d.activity.set(if pick {
            Activity::Select
        } else {
            Activity::Draw
        });
        if !d.input.start(self.hwnd, region, pick) {
            d.say(
                "Couldn’t open the drawing surface. Try a smaller zone.",
                true,
            );
            self.stop_input();
        } else if !pick {
            self.pin_draw_panel(true);
        }
        self.draw_refresh();
    }
    pub fn preview_changed(&self) {
        let d = &self.drawing;
        let mut r = RECT::default();
        let zone = if self.status.get() == Status::Showing
            && self.settings.get().crop.zoom == 100
            && unsafe { GetWindowRect(self.overlay.hwnd, &mut r) } != 0
        {
            box_of((r.left, r.top), (r.right, r.bottom), display())
        } else {
            None
        };
        if d.preview.replace(zone) != zone && d.zone_mode.get() == ZoneMode::Preview {
            if d.activity.get() == Activity::Draw {
                self.stop_input();
            }
            d.local.borrow_mut().dirty = true;
            self.request_frame();
            self.draw_refresh();
        }
    }
    pub fn refresh_zones(&self) {
        let d = &self.drawing;
        if let Some([l, t, r, b]) = d.manual.get() {
            d.manual.set(box_of((l, t), (r, b), display()));
        }
        d.local.borrow_mut().dirty = true;
        d.peer.borrow_mut().dirty = true;
        self.request_frame();
        self.draw_refresh();
    }

    fn use_zone(&self, mode: ZoneMode) {
        let d = &self.drawing;
        let resume = d.activity.get() == Activity::Draw || d.then_draw.get();
        self.stop_input();
        d.zone_mode.set(mode);
        d.status();
        d.save();
        self.refresh_zones();
        if resume {
            self.begin_input(false);
        }
    }

    pub fn draw_input(&self, command: usize, lp: LPARAM) {
        let d = &self.drawing;
        if command == mouse::CANCEL {
            return self.stop_input();
        }
        let p = (lp as i16 as i32, (lp >> 16) as i16 as i32);
        if d.activity.get() == Activity::Select {
            match command {
                mouse::DOWN => d.anchor.set(Some(p)),
                mouse::UP => {
                    let selected = d.anchor.take().and_then(|a| box_of(a, p, display()));
                    if let Some(zone) = selected {
                        d.manual.set(Some(zone));
                        self.use_zone(ZoneMode::Manual);
                    } else {
                        self.stop_input();
                        d.say(
                            "Select a rectangle at least 20 pixels across and tall.",
                            true,
                        );
                        self.draw_refresh();
                    }
                }
                _ => {}
            }
            return;
        }
        if d.activity.get() != Activity::Draw {
            return;
        }
        let Some(zone) = d.zone() else { return };
        let (x, y) = normalize(zone, p);
        let t = now();
        match command {
            mouse::DOWN => {
                self.finish_line();
                d.last.set(Some((p, t)));
                self.transmit(Event::Begin(d.brush.get(), x, y));
            }
            mouse::MOVE | mouse::UP => {
                if let Some((last, stamp)) = d.last.get()
                    && last != p
                    && (command == mouse::UP || t.saturating_sub(stamp) >= 6)
                {
                    d.last.set(Some((p, t)));
                    self.transmit(Event::Point(x, y));
                }
                if command == mouse::UP {
                    self.finish_line();
                }
            }
            mouse::UNDO => self.history(Event::Undo),
            mouse::REDO => self.history(Event::Redo),
            mouse::CLEAR => self.history(Event::Clear),
            _ => {}
        }
    }
    pub fn drawing_key(&self, msg: &MSG) -> bool {
        if msg.message != WM_KEYDOWN
            || self.hotkeys.draft.get().is_some()
            || !self.drawing.page.get()
            || (msg.hwnd != self.hwnd && unsafe { IsChild(self.hwnd, msg.hwnd) } == 0)
        {
            return false;
        }
        if self.drawing.friends.page.get() {
            if msg.wParam as u16 == VK_ESCAPE {
                ui::friends::close(self);
                return true;
            }
            return false;
        }
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) < 0 };
        match msg.wParam as u16 {
            VK_ESCAPE if self.drawing.activity.get() != Activity::Off => self.stop_input(),
            VK_Z if ctrl && unsafe { GetKeyState(VK_SHIFT as i32) < 0 } => {
                self.history(Event::Redo)
            }
            VK_Z if ctrl => self.history(Event::Undo),
            VK_Y if ctrl => self.history(Event::Redo),
            VK_DELETE if ctrl => self.history(Event::Clear),
            _ => return false,
        }
        true
    }
    pub fn draw_slider(&self, id: usize, value: u32) {
        let d = &self.drawing;
        let mut brush = d.brush.get();
        match id {
            WIDTH => brush.width = value.clamp(1, 64) as u8,
            OPACITY => brush.opacity = value.clamp(1, 100) as u8,
            FADE => brush.fade_ms = value.min(60) * 500,
            _ => return,
        }
        if d.brush.replace(brush) != brush {
            unsafe {
                windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0);
            }
        }
    }
    pub fn draw_command(&self, id: usize) {
        let d = &self.drawing;
        if d.friends.page.get() && matches!(id, DRAW | SELECT | MONITOR) {
            ui::friends::close(self);
        }
        let mut b = d.brush.get();
        match id {
            ui::DRAWING | BACK => {
                if id == ui::DRAWING && self.editor.mode.get() != Mode::Locked {
                    self.set_mode(Mode::Locked);
                }
                if id == BACK {
                    self.stop_input();
                    d.save();
                }
                d.page.set(id == ui::DRAWING);
                ui::switch_page(self);
                return;
            }
            KEYS => {
                self.stop_input();
                return self.shortcut_command(ui::KEYBINDS);
            }
            HOST if !d.solo.get() => self.host_or_copy(),
            LAN if !d.solo.get() && d.link.borrow().is_none() => {
                d.say("Creating an invite for the same local network…", false);
                d.link.replace(Some(Link::lan(self.hwnd)));
            }
            JOIN if !d.solo.get() => self.join_or_close(),
            SOLO => self.toggle_solo(),
            SELECT => self.begin_input(true),
            MONITOR => self.use_zone(ZoneMode::Monitor),
            PREVIEW => {
                if d.preview.get().is_some() {
                    self.use_zone(ZoneMode::Preview);
                } else {
                    d.say(
                        "Show the preview at 100% zoom first, or select a zone.",
                        true,
                    );
                }
            }
            TIP => b.square = !b.square,
            COLOR => {
                self.stop_input();
                let mut custom = [0xffffff; 16];
                let mut chooser = CHOOSECOLORW {
                    lStructSize: size_of::<CHOOSECOLORW>() as u32,
                    hwndOwner: self.hwnd,
                    rgbResult: ui::rgb(b.color),
                    lpCustColors: custom.as_mut_ptr(),
                    Flags: CC_FULLOPEN | CC_RGBINIT,
                    ..Default::default()
                };
                if unsafe { ChooseColorW(&mut chooser) } != 0 {
                    b.color = ui::rgb(chooser.rgbResult);
                }
            }
            UNDO => self.history(Event::Undo),
            REDO => self.history(Event::Redo),
            ERASE => self.history(Event::Clear),
            DRAW => {
                if d.activity.get() != Activity::Off {
                    self.stop_input();
                } else {
                    self.begin_input(false);
                }
            }
            INCOMING => {
                if d.solo.get() {
                    d.solo_hidden.set(!d.solo_hidden.get());
                    d.status();
                } else {
                    d.hidden.set(!d.hidden.get());
                    d.save();
                }
                d.peer.borrow_mut().dirty = true;
                self.paint_ink();
            }
            _ if (TOOL..TOOL + TOOLS.len()).contains(&id) => b.tool = TOOLS[id - TOOL].0,
            _ if (SWATCH..COLOR).contains(&id) => b.color = PALETTE[id - SWATCH],
            _ => return,
        }
        d.brush.set(b);
        self.draw_refresh();
    }
    pub fn shutdown_drawing(&self) {
        let d = &self.drawing;
        d.input.stop();
        d.link.take();
        d.reset_layers();
        if d.timer.take() {
            unsafe {
                KillTimer(self.hwnd, TIMER);
            }
        }
        d.save();
    }
}

const UNICODE_TEXT: u32 = 13;

fn copy_code(owner: HWND, code: &str) -> bool {
    let text = wide(code);
    unsafe {
        if OpenClipboard(owner) == 0 {
            return false;
        }
        let block = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
        let dst = if block.is_null() {
            null_mut()
        } else {
            GlobalLock(block).cast::<u16>()
        };
        if !dst.is_null() {
            dst.copy_from_nonoverlapping(text.as_ptr(), text.len());
            GlobalUnlock(block);
        }
        let ok = !dst.is_null()
            && EmptyClipboard() != 0
            && !SetClipboardData(UNICODE_TEXT, block).is_null();
        if !ok && !block.is_null() {
            GlobalFree(block);
        }
        CloseClipboard();
        ok
    }
}

pub(crate) fn read_code(owner: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(owner) == 0 {
            return None;
        }
        let block = GetClipboardData(UNICODE_TEXT);
        let mut result = None;
        if !block.is_null() {
            let len = (GlobalSize(block) / 2).min(515);
            let src = GlobalLock(block).cast::<u16>();
            if !src.is_null() {
                let units = std::slice::from_raw_parts(src, len);
                if let Some(end) = units.iter().position(|&v| v == 0)
                    && let Ok(code) = String::from_utf16(&units[..end])
                    && let Some(code) = crate::link::clipboard_code(&code)
                {
                    result = Some(code.to_string());
                }
                GlobalUnlock(block);
            }
        }
        CloseClipboard();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_and_brush_survive_relaunch() {
        let d = Drawing::default();
        let screen = as_rect([0, 0, 1920, 1080]);
        d.manual.set(box_of((1720, 450), (1080, 90), screen));
        d.brush.set(Brush {
            opacity: 75,
            fade_ms: 2000,
            square: true,
            ..Default::default()
        });
        d.hidden.set(true);
        let restored = Drawing::default();
        restored.parse(&d.encode(), screen);
        assert_eq!(d.encode(), restored.encode());
        let zone = restored.zone().unwrap();
        assert_eq!(normalize(zone, (1400, 180)), (0.5, 0.25));
        assert_eq!(normalize(zone, (0, 1080)), (0., 1.));
        assert!(box_of((0, 0), (5, 50), screen).is_none());
        assert!(box_of((0, 0), (i32::MIN, i32::MIN), screen).is_none());
    }

    #[test]
    fn monitor_mode_tracks_display_and_legacy_zone_preferences_survive() {
        let d = Drawing::default();
        let old = format!("{} 1 1 12 24 172 114", Brush::default().encode());
        d.parse(&old, display());
        assert_eq!(d.zone_mode.get(), ZoneMode::Preview);
        assert!(d.incoming_hidden());
        assert_eq!(d.manual.get(), Some([12, 24, 172, 114]));
        d.zone_mode.set(ZoneMode::Monitor);
        let saved = d.encode();
        d.solo.set(true);
        assert!(!d.incoming_hidden());
        assert_eq!(saved, d.encode());
        let restored = Drawing::default();
        restored.parse(&saved, display());
        assert_eq!(restored.zone_mode.get(), ZoneMode::Monitor);
        assert!(!restored.solo.get());
        assert!(restored.incoming_hidden());
        assert!(restored.covers_screen());
        assert_eq!(restored.manual.get(), d.manual.get());
    }

    #[test]
    fn delayed_points_share_sender_timing_and_undo_order() {
        let mut remote = Layer::default();
        let pen = Brush::default();
        for (event, stamp) in [
            (Event::Begin(pen, 0.5, 0.1), 10),
            (Event::End, 20),
            (
                Event::Begin(
                    Brush {
                        fade_ms: 2000,
                        ..pen
                    },
                    0.1,
                    0.7,
                ),
                100,
            ),
            (Event::Point(0.8, 0.7), 1600),
            (Event::End, 1610),
        ] {
            // A burst of packets delivered together after a network delay.
            assert!(remote.receive(&event.packet(stamp), 9000));
        }
        assert_eq!(remote.canvas.frame_state(3599), Some(true));
        assert_eq!(remote.canvas.frame_state(3600), Some(false));
        assert!(!remote.receive(&Event::Clear.packet(400), 9010));
        assert!(!remote.receive(&[1, 2], 9010));
        assert!(remote.receive(&Event::Undo.packet(3600), 11000));
        assert!(remote.canvas.is_empty());
        assert!(remote.receive(&Event::Redo.packet(3610), 11010));
        assert_eq!(remote.canvas.frame_state(3610), Some(false));
    }
}
