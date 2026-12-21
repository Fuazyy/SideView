//! The list holds display names only. Decrypt identities when starting a
//! connection and clear the native password field when leaving the form.
use super::*;
use crate::{
    drawing::read_code,
    link::Link,
    profiles::{self, Profile},
};
use std::cell::{Cell, RefCell};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use zeroize::Zeroizing;

pub const BACK: usize = 140;
pub const PREV: usize = 141;
pub const NEXT: usize = 142;
pub const HOST: usize = 143;
pub const JOIN: usize = 144;
pub const FORGET: usize = 145;
pub const NAME: usize = 146;
pub const PASSWORD: usize = 147;
pub const CREATE: usize = 148;
pub const PAIR: usize = 149;
pub const LAST: usize = PAIR;
const HINT: &str = "Save a friend once, then reconnect with Host and Join.";

#[derive(Default)]
pub struct Friends {
    pub page: Cell<bool>,
    names: RefCell<Vec<String>>,
    selected: Cell<usize>,
    confirm: Cell<bool>,
}

impl Friends {
    fn update(&self, profiles: &[Profile], focus: Option<&str>) {
        let mut names = self.names.borrow_mut();
        *names = profiles.iter().map(|p| p.name.clone()).collect();
        let index = focus
            .and_then(|name| names.iter().position(|s| s == name))
            .unwrap_or_else(|| self.selected.get().min(names.len().saturating_sub(1)));
        self.selected.set(index);
        self.confirm.set(false);
    }
}

pub(super) fn controls(
    hwnd: HWND,
    dpi: u32,
    create: bool,
    button: impl Fn(usize, &str, i32, i32, i32, i32) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    button(BACK, "‹  Back", 24, 15, 72, 31)?;
    button(PREV, "‹", 24, 125, 38, 37)?;
    button(NEXT, "›", 418, 125, 38, 37)?;
    button(HOST, "Host", 24, 174, 136, 36)?;
    button(JOIN, "Join", 170, 174, 136, 36)?;
    button(FORGET, "Forget", 316, 174, 140, 36)?;
    for (id, y, limit) in [(NAME, 331, 65), (PASSWORD, 404, 257)] {
        let (x, y, w, h) = (px(35, dpi), px(y, dpi), px(410, dpi), px(22, dpi));
        unsafe {
            if create {
                let style = WS_CHILD
                    | WS_TABSTOP
                    | ES_AUTOHSCROLL as u32
                    | if id == PASSWORD {
                        ES_PASSWORD as u32
                    } else {
                        0
                    };
                let edit = CreateWindowExW(
                    0,
                    w!("EDIT"),
                    w!(""),
                    style,
                    x,
                    y,
                    w,
                    h,
                    hwnd,
                    id as HMENU,
                    null_mut(),
                    null(),
                );
                if edit.is_null() {
                    return Err("Windows couldn't create friend settings.");
                }
                SendMessageW(
                    edit,
                    WM_SETFONT,
                    GetStockObject(DEFAULT_GUI_FONT) as usize,
                    0,
                );
                // Allow a spare unit so an overlong paste fails validation.
                SendMessageW(edit, EM_SETLIMITTEXT, limit, 0);
            } else {
                MoveWindow(GetDlgItem(hwnd, id as i32), x, y, w, h, 1);
            }
        }
    }
    button(CREATE, "Create code", 24, 451, 210, 39)?;
    button(PAIR, "Join with code", 246, 451, 210, 39)?;
    Ok(())
}

pub fn is_edit(hwnd: HWND) -> bool {
    matches!(unsafe { GetDlgCtrlID(hwnd) } as usize, NAME | PASSWORD)
}
pub fn edit_color(dc: HDC) -> LRESULT {
    unsafe {
        SetTextColor(dc, rgb(TEXT));
        SetBkColor(dc, rgb(SCREEN));
        SetDCBrushColor(dc, rgb(SCREEN));
        GetStockObject(DC_BRUSH) as LRESULT
    }
}

fn field(app: &App, id: usize) -> Result<Zeroizing<String>, &'static str> {
    unsafe {
        let mut buf = Zeroizing::new([0u16; 259]);
        let n = GetWindowTextW(
            GetDlgItem(app.hwnd, id as i32),
            buf.as_mut_ptr(),
            buf.len() as i32,
        );
        String::from_utf16(&buf[..n as usize])
            .map(Zeroizing::new)
            .map_err(|_| "Check the name and password length.")
    }
}

fn clear(app: &App, id: usize) {
    unsafe {
        SetWindowTextW(GetDlgItem(app.hwnd, id as i32), w!(""));
    }
}

pub fn close(app: &App) {
    let d = &app.drawing;
    clear(app, PASSWORD);
    clear(app, NAME);
    d.friends.page.set(false);
    d.friends.confirm.set(false);
    d.status();
    switch_page(app);
}

fn check_new(list: &[Profile], name: &str) -> Result<(), &'static str> {
    if list.len() >= profiles::LIMIT {
        return Err("Forget a saved friend to make room for another.");
    }
    if list
        .iter()
        .any(|p| p.name.to_lowercase() == name.to_lowercase())
    {
        return Err("This name is already saved. Choose a different name.");
    }
    Ok(())
}

pub fn remember(app: &App, profile: Profile) -> Result<(), &'static str> {
    let d = &app.drawing;
    let dir = d.config()?;
    let mut list = profiles::load(dir)?;
    check_new(&list, &profile.name)?;
    list.push(profile);
    profiles::save(dir, &list)?;
    d.friends
        .update(&list, list.last().map(|p| p.name.as_str()));
    Ok(())
}

fn act(app: &App, id: usize) -> Result<(), &'static str> {
    let d = &app.drawing;
    let f = &d.friends;
    let confirmed = f.confirm.take();
    if id == draw::FRIENDS {
        app.stop_input();
        f.page.set(true);
        if d.solo.get() {
            d.say("Stop Solo test in Live drawing to connect.", true);
        } else if d.link.borrow().is_none() {
            d.say(HINT, false);
        }
        let result = d.config().and_then(profiles::load);
        f.update(result.as_deref().unwrap_or_default(), None);
        switch_page(app);
        return result.map(|_| ());
    }
    if !f.page.get() {
        return Ok(());
    }
    if id == BACK {
        close(app);
        return Ok(());
    }
    if d.link.borrow().is_some() {
        if id == PAIR {
            app.join_or_close();
        } else if id == CREATE && d.invite.borrow().is_some() {
            app.host_or_copy();
        }
        return Ok(());
    }
    if d.solo.get() {
        return Ok(());
    }
    let index = f.selected.get();
    if matches!(id, PREV | NEXT) {
        let n = f.names.borrow().len();
        if n > 0 {
            f.selected
                .set((index + if id == PREV { n - 1 } else { 1 }) % n);
        }
        d.say(HINT, false);
        return Ok(());
    }
    let dir = d.config()?;
    let mut list = profiles::load(dir)?;
    let link = match id {
        CREATE | PAIR => {
            let name = field(app, NAME)?.trim().to_owned();
            let password = field(app, PASSWORD)?;
            profiles::validate(&name, &password)?;
            check_new(&list, &name)?;
            let code = if id == PAIR {
                Some(read_code(app.hwnd).ok_or("Copy the full friend setup code first.")?)
            } else {
                None
            };
            Link::setup(app.hwnd, name, password, code)
        }
        HOST | JOIN | FORGET => {
            let name = f
                .names
                .borrow()
                .get(index)
                .cloned()
                .ok_or("Choose a saved friend first.")?;
            let pos = list
                .iter()
                .position(|p| p.name == name)
                .ok_or("Reopen Friends to refresh this list.")?;
            let profile = list.remove(pos);
            if id == FORGET {
                if !confirmed {
                    f.confirm.set(true);
                    d.say(
                        "Click Forget again to remove this friend from this PC.",
                        true,
                    );
                    return Ok(());
                }
                profiles::save(dir, &list)?;
                f.update(&list, None);
                d.say("Friend removed. Use a new code to pair again.", false);
                return Ok(());
            }
            Link::reconnect(app.hwnd, profile, id == HOST)
        }
        _ => return Ok(()),
    };
    clear(app, PASSWORD);
    d.say("Connecting to the internet relay…", false);
    d.link.replace(Some(link));
    Ok(())
}

pub fn command(app: &App, id: usize) {
    if let Err(error) = act(app, id) {
        app.drawing.say(error, true);
    }
    refresh(app);
}

pub(super) fn sync(app: &App) {
    let d = &app.drawing;
    let n = d.friends.names.borrow().len();
    let busy = d.link.borrow().is_some();
    let free = !busy && !d.solo.get();
    let copy = d.invite.borrow().is_some();
    unsafe {
        for id in PREV..=LAST {
            let hwnd = GetDlgItem(app.hwnd, id as i32);
            let enabled = match id {
                PREV | NEXT => free && n > 1,
                HOST | JOIN | FORGET => free && n > 0,
                CREATE => copy || free,
                PAIR => busy || free,
                _ => free,
            };
            EnableWindow(hwnd, enabled as i32);
            let label = match id {
                CREATE => {
                    if copy {
                        "Copy code"
                    } else {
                        "Create code"
                    }
                }
                PAIR => {
                    if busy {
                        "Disconnect"
                    } else {
                        "Join with code"
                    }
                }
                FORGET => {
                    if d.friends.confirm.get() {
                        "Forget again"
                    } else {
                        "Forget"
                    }
                }
                _ => continue,
            };
            SetWindowTextW(hwnd, wide(label).as_ptr());
        }
    }
}

pub(super) fn paint(c: &Canvas, app: &App) {
    let d = &app.drawing;
    let f = &d.friends;
    let names = f.names.borrow();
    let index = f.selected.get();
    c.label(c.rect([110, 14, 210, 32]), "Friends", -21, TEXT, 0);
    let (state, color) = if d.connected.get() {
        ("Paired", GREEN)
    } else if d.waiting.get() || d.invite.borrow().is_some() {
        ("Waiting", WARN)
    } else if d.link.borrow().is_some() {
        ("Connecting", WARN)
    } else {
        ("Local", MUTED)
    };
    c.label(
        c.rect([329, 15, 127, 31]),
        &format!("●  {state}"),
        -13,
        color,
        DT_RIGHT,
    );
    c.label(
        c.rect([24, 51, 432, 26]),
        &d.message.borrow(),
        14,
        if d.warning.get() { WARN } else { MUTED },
        0,
    );
    c.line((24, 84), (456, 84), EDGE);
    c.label(c.rect([24, 94, 320, 24]), "SAVED FRIENDS", -13, MUTED, 0);
    if !names.is_empty() {
        c.label(
            c.rect([329, 94, 127, 24]),
            &format!("{} of {}", index + 1, names.len()),
            13,
            MUTED,
            DT_RIGHT,
        );
    }
    c.panel(c.rect([71, 125, 338, 37]), 6, FOOTER, FOOTER);
    c.label(
        c.rect([79, 125, 322, 37]),
        names.get(index).map_or("No saved friends", String::as_str),
        -15,
        if names.is_empty() { MUTED } else { TEXT },
        DT_CENTER,
    );
    c.label(
        c.rect([24, 216, 432, 24]),
        "One of you clicks Host. Once it says Waiting, the other clicks Join.",
        13,
        MUTED,
        0,
    );
    c.line((24, 248), (456, 248), EDGE);
    c.label(c.rect([24, 256, 432, 29]), "Add a friend", -18, TEXT, 0);
    c.label(c.rect([24, 291, 432, 25]), "NAME ON THIS PC", -13, MUTED, 0);
    c.label(c.rect([24, 364, 200, 25]), "SHARED PASSWORD", -13, MUTED, 0);
    c.label(
        c.rect([246, 364, 210, 25]),
        "8–128 characters",
        13,
        MUTED,
        DT_RIGHT,
    );
    for y in [321, 394] {
        c.panel(c.rect([24, y, 432, 37]), 5, SCREEN, SCREEN);
    }
    c.label(
        c.rect([24, 501, 432, 22]),
        "Both enter the same unique password. Share the setup code",
        14,
        MUTED,
        0,
    );
    c.label(
        c.rect([24, 523, 432, 22]),
        "privately once. Your friend copies it and clicks Join with code.",
        14,
        MUTED,
        0,
    );
}

pub(super) fn button(c: &Canvas, item: &DRAWITEMSTRUCT, normal: u32, primary: u32, focus: bool) {
    let mut buf = [0u16; 32];
    let n = unsafe { GetWindowTextW(item.hwndItem, buf.as_mut_ptr(), buf.len() as i32) };
    let id = item.CtlID as usize;
    let disabled = item.itemState & ODS_DISABLED != 0;
    let fill = if disabled {
        EDGE
    } else if matches!(id, HOST | CREATE) {
        primary
    } else {
        normal
    };
    c.panel(item.rcItem, 5, fill, if focus { 0x66c0ff } else { fill });
    let color = if disabled {
        MUTED
    } else if id == FORGET {
        0xffb0b6
    } else {
        TEXT
    };
    c.label(
        item.rcItem,
        &String::from_utf16_lossy(&buf[..n as usize]),
        if matches!(id, PREV | NEXT) { -21 } else { -14 },
        color,
        DT_CENTER,
    );
}
