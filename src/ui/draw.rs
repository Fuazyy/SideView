use super::*;
use crate::{
    drawing::{Activity, ZoneMode},
    ink::Tool,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
pub const BACK: usize = 100;
pub const KEYS: usize = 101;
pub const HOST: usize = 102;
pub const JOIN: usize = 103;
pub const SELECT: usize = 104;
pub const PREVIEW: usize = 105;
pub const TIP: usize = 106;
pub const MONITOR: usize = 107;
pub const SOLO: usize = 108;
pub const LAN: usize = 109;
pub const TOOL: usize = 110;
pub const SWATCH: usize = 120;
pub const COLOR: usize = 128;
pub const UNDO: usize = 130;
pub const REDO: usize = 131;
pub const ERASE: usize = 132;
pub const DRAW: usize = 133;
pub const INCOMING: usize = 134;
pub const WIDTH: usize = 135;
pub const OPACITY: usize = 136;
pub const FADE: usize = 137;
pub const FRIENDS: usize = 138;

pub const TOOLS: [(Tool, &str); 7] = [
    (Tool::Pen, "Pen"),
    (Tool::Highlighter, "Highlight"),
    (Tool::Line, "Line"),
    (Tool::Arrow, "Arrow"),
    (Tool::Rect, "Box"),
    (Tool::Ellipse, "Oval"),
    (Tool::Eraser, "Eraser"),
];
pub const PALETTE: [u32; 8] = [
    0xff4c63, 0xff9933, 0xffe14b, 0x40df99, 0x43d6ff, 0x8c99ff, 0xef89ff, 0xffffff,
];

pub(super) fn controls(
    button: impl Fn(usize, &str, i32, i32, i32, i32) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    button(BACK, "‹  Back", 24, 15, 60, 31)?;
    button(FRIENDS, "Friends", 294, 15, 72, 31)?;
    button(KEYS, "Keybinds", 374, 15, 82, 31)?;
    button(HOST, "Internet invite", 24, 61, 119, 35)?;
    button(LAN, "LAN", 150, 61, 50, 35)?;
    button(JOIN, "Join from clipboard", 207, 61, 154, 35)?;
    button(SOLO, "Solo test", 368, 61, 88, 35)?;
    button(SELECT, "Select zone", 24, 137, 99, 34)?;
    button(PREVIEW, "Use preview", 129, 137, 105, 34)?;
    button(MONITOR, "Monitor 1:1", 240, 137, 98, 34)?;
    button(TIP, "Round tip", 340, 197, 116, 27)?;
    let mut x = 24;
    for (i, (_, name)) in TOOLS.iter().enumerate() {
        let width = [47, 85, 47, 62, 46, 51, 64][i];
        button(TOOL + i, name, x, 232, width, 33)?;
        x += 5 + width;
    }
    for (i, color) in PALETTE.iter().enumerate() {
        button(
            SWATCH + i,
            &format!("Color #{color:06X}"),
            24 + 39 * i as i32,
            274,
            32,
            30,
        )?;
    }
    button(COLOR, "Custom color", 340, 274, 116, 30)?;
    button(UNDO, "Undo", 24, 414, 130, 32)?;
    button(REDO, "Redo", 162, 414, 130, 32)?;
    button(ERASE, "Clear mine", 300, 414, 156, 32)?;
    button(DRAW, "Start drawing", 24, 506, 208, 40)?;
    button(INCOMING, "Hide incoming", 242, 506, 214, 40)?;
    Ok(())
}

fn names(app: &App) -> [(usize, &'static str); 6] {
    let d = &app.drawing;
    let busy = d.link.borrow().is_some();
    [
        (
            SOLO,
            if d.solo.get() {
                "Stop test"
            } else {
                "Solo test"
            },
        ),
        (
            HOST,
            if d.connected.get() {
                "Connected"
            } else if d.invite.borrow().is_some() {
                "Copy invite"
            } else if busy {
                "Connecting…"
            } else {
                "Internet invite"
            },
        ),
        (
            JOIN,
            if busy {
                "Disconnect"
            } else {
                "Join from clipboard"
            },
        ),
        (
            TIP,
            if d.brush.get().square {
                "Square tip"
            } else {
                "Round tip"
            },
        ),
        (
            DRAW,
            match d.activity.get() {
                Activity::Select => "Cancel selection",
                Activity::Draw => "Stop drawing",
                _ => "Start drawing",
            },
        ),
        (
            INCOMING,
            if d.incoming_hidden() {
                "Show incoming"
            } else {
                "Hide incoming"
            },
        ),
    ]
}

pub(super) fn sync(app: &App) {
    let b = app.drawing.brush.get();
    unsafe {
        let offline = app.drawing.link.borrow().is_none();
        let live = !app.drawing.solo.get();
        for (id, enabled) in [
            (SOLO, offline),
            (HOST, live),
            (LAN, offline && live),
            (JOIN, live),
        ] {
            EnableWindow(GetDlgItem(app.hwnd, id as i32), enabled as i32);
        }
        for (id, label) in names(app) {
            SetWindowTextW(GetDlgItem(app.hwnd, id as i32), wide(label).as_ptr());
        }
        for (id, pos) in [
            (WIDTH, b.width as isize),
            (OPACITY, b.opacity as isize),
            (FADE, b.fade_ms as isize / 500),
        ] {
            let h = GetDlgItem(app.hwnd, id as i32);
            if SendMessageW(h, crate::TBM_GETPOS, 0, 0) != pos {
                SendMessageW(h, TBM_SETPOS, 1, pos);
            }
        }
    }
}

pub(super) fn paint(c: &Canvas, app: &App) {
    let d = &app.drawing;
    let b = d.brush.get();
    c.label(c.rect([94, 14, 121, 32]), "Live drawing", -18, TEXT, 0);
    let (status, color) = if d.solo.get() {
        ("Solo", GREEN)
    } else if d.connected.get() {
        ("Paired", GREEN)
    } else if d.invite.borrow().is_some() {
        if d.lan.get() {
            ("LAN only", WARN)
        } else {
            ("Internet", GREEN)
        }
    } else if d.link.borrow().is_some() {
        ("Waiting", WARN)
    } else {
        ("Local", MUTED)
    };
    c.label(
        c.rect([206, 15, 78, 31]),
        &format!("● {status}"),
        -12,
        color,
        DT_RIGHT,
    );
    c.label(
        c.rect([24, 99, 432, 26]),
        &d.message.borrow(),
        14,
        if d.warning.get() { WARN } else { MUTED },
        0,
    );
    c.line((24, 129), (456, 129), EDGE);
    let zone = match d.zone() {
        Some(r) => format!("{} × {}", r.right - r.left, r.bottom - r.top),
        None if d.zone_mode.get() == ZoneMode::Preview => "Preview off".into(),
        None => "No zone yet".into(),
    };
    c.label(
        c.rect([340, 137, 116, 34]),
        &zone,
        -14,
        if d.zone().is_some() { TEXT } else { WARN },
        DT_RIGHT,
    );
    c.label(
        c.rect([24, 172, 432, 22]),
        if d.zone_mode.get() == ZoneMode::Monitor {
            "Full primary monitor. Press Esc or right-click to stop drawing."
        } else if d.solo.get() {
            "The small drawing is yours. Hide incoming toggles the large copy."
        } else {
            "Match the full game picture. Leave out borders and black bars."
        },
        13,
        MUTED,
        0,
    );
    c.label(c.rect([24, 198, 256, 26]), "BRUSH", -13, MUTED, 0);
    for (x, title, value) in [
        (24, "SIZE", format!("{} px", b.width)),
        (254, "OPACITY", format!("{}%", b.opacity)),
    ] {
        c.label(c.rect([x, 312, 108, 22]), title, -13, MUTED, 0);
        c.label(c.rect([x + 114, 312, 88, 22]), &value, -14, TEXT, DT_RIGHT);
    }
    c.label(c.rect([24, 374, 100, 26]), "AUTO-FADE", -13, MUTED, 0);
    let fade = if b.fade_ms == 0 {
        "Off".to_string()
    } else {
        format!("{:.1} sec", b.fade_ms as f32 / 1000.)
    };
    c.label(c.rect([360, 374, 96, 26]), &fade, -14, TEXT, DT_RIGHT);
    c.label(
        c.rect([24, 451, 432, 32]),
        "Ctrl+Z  Undo     Ctrl+Y  Redo     Ctrl+Delete  Clear     Esc  Exit",
        13,
        MUTED,
        DT_CENTER,
    );
    c.fill(c.rect([0, 489, 480, 75]), FOOTER);
}

pub(super) fn button(
    c: &Canvas,
    app: &App,
    item: &DRAWITEMSTRUCT,
    normal: u32,
    primary: u32,
    focus: bool,
) {
    let id = item.CtlID as usize;
    let rect = item.rcItem;
    let d = &app.drawing;
    let b = d.brush.get();
    let stroke = |base| if focus { 0x66c0ff } else { base };
    if (SWATCH..COLOR).contains(&id) {
        let color = PALETTE[id - SWATCH];
        let mut inner = rect;
        if b.color == color || focus || normal != PANEL {
            let ring = if b.color == color { TEXT } else { 0x8691ff };
            c.panel(rect, 8, ring, ring);
            unsafe {
                InflateRect(&mut inner, -c.p(2), -c.p(2));
            }
            c.panel(inner, 6, BG, BG);
        }
        inner = rect;
        unsafe {
            InflateRect(&mut inner, -c.p(4), -c.p(4));
        }
        c.panel(inner, 4, color, color);
        return;
    }
    let (label, chosen) = match id {
        BACK => ("‹  Back", false),
        KEYS => ("Keybinds", false),
        FRIENDS => ("Friends", false),
        LAN => ("LAN", false),
        SELECT => (
            "Select zone",
            d.activity.get() == Activity::Select
                || (d.zone_mode.get() == ZoneMode::Manual && d.zone().is_some()),
        ),
        PREVIEW => ("Use preview", d.zone_mode.get() == ZoneMode::Preview),
        MONITOR => ("Monitor 1:1", d.zone_mode.get() == ZoneMode::Monitor),
        COLOR => ("Custom", !PALETTE.contains(&b.color)),
        UNDO => ("Undo", false),
        REDO => ("Redo", false),
        ERASE => ("Clear mine", false),
        _ if (TOOL..TOOL + TOOLS.len()).contains(&id) => {
            let (tool, name) = TOOLS[id - TOOL];
            (name, b.tool == tool)
        }
        _ => (
            names(app)
                .into_iter()
                .find(|(n, _)| *n == id)
                .map_or("", |(_, name)| name),
            id == DRAW
                || (id == HOST && !d.connected.get())
                || (id == INCOMING && d.incoming_hidden()),
        ),
    };
    let disabled = item.itemState & ODS_DISABLED != 0;
    let fill = if disabled {
        EDGE
    } else if (id == HOST && d.connected.get()) || (id == SOLO && d.solo.get()) {
        0x22764e
    } else if chosen {
        primary
    } else {
        normal
    };
    c.panel(rect, 5, fill, stroke(fill));
    let mut area = rect;
    if id == COLOR {
        c.panel(c.rect([10, 7, 16, 16]), 4, b.color, b.color);
        area.left += c.p(22);
    }
    c.label(
        area,
        label,
        if matches!(id, DRAW | INCOMING) {
            -15
        } else if matches!(id, HOST | LAN | JOIN | SOLO) || (TOOL..SWATCH).contains(&id) {
            -13
        } else {
            -14
        },
        if disabled { MUTED } else { 0xffffff },
        DT_CENTER,
    );
}
