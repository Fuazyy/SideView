use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Dwm::*,
    System::Threading::GetCurrentProcessId,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

use crate::wide;

#[derive(Clone)]
pub struct Source {
    pub hwnd: HWND,
    pid: u32,
    tid: u32,
    pub title: String,
}

impl Source {
    #[cfg(test)]
    pub fn test_window(hwnd: HWND) -> Self {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        Self {
            hwnd,
            tid,
            pid,
            title: "Test stream".into(),
        }
    }

    pub fn valid(&self) -> bool {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(self.hwnd, &mut pid) };
        pid == self.pid && tid == self.tid
    }

    pub fn size(&self) -> Option<(i32, i32)> {
        unsafe {
            let mut rc = RECT::default();
            if IsWindowVisible(self.hwnd) == 0
                || IsIconic(self.hwnd) != 0
                || GetClientRect(self.hwnd, &mut rc) == 0
                || rc.right <= 0
                || rc.bottom <= 0
            {
                None
            } else {
                Some((rc.right, rc.bottom))
            }
        }
    }

    fn priority(&self) -> u8 {
        let name = self.title.to_lowercase();
        if name.contains("discord") {
            if name.contains("popout") || name.contains("pop out") || name.contains("pop-out") {
                0
            } else if name == "discord" {
                1
            } else {
                2
            }
        } else {
            3
        }
    }
}

unsafe extern "system" fn collect(hwnd: HWND, context: LPARAM) -> i32 {
    unsafe {
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        if tid == 0
            || pid == GetCurrentProcessId()
            || hwnd == GetShellWindow()
            || IsWindowVisible(hwnd) == 0
        {
            return 1;
        }
        let mut buf = [0u16; 512];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len == 0 {
            return 1;
        }
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]).replace(['\r', '\n', '\t'], " ");
        // EnumWindows calls us synchronously with the list owned by sources().
        let list = &mut *(context as *mut Vec<Source>);
        list.push(Source {
            hwnd,
            tid,
            pid,
            title,
        });
        1
    }
}

fn sources() -> Vec<Source> {
    let mut list = Vec::<Source>::new();
    unsafe {
        EnumWindows(Some(collect), (&raw mut list) as LPARAM);
    }
    list.sort_by_key(Source::priority);
    list
}

pub fn initial(requested: Option<HWND>) -> Option<Source> {
    sources().into_iter().find(|s| match requested {
        Some(hwnd) => hwnd == s.hwnd,
        // Keep loose matches (e.g. a web page about Discord) in the menu only.
        None => s.priority() <= 1 && s.size().is_some(),
    })
}

// Re-enumerate on every open. No timer, persistent title list or process handles.
pub fn choose(parent: HWND, button: HWND, current: Option<HWND>) -> Option<Source> {
    let list = sources();
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        if list.is_empty() {
            AppendMenuW(menu, MF_GRAYED, 0, wide("No other windows open").as_ptr());
        }
        let mut discord_group = false;
        for (i, s) in list.iter().enumerate() {
            if discord_group && s.priority() == 3 {
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
            }
            discord_group = s.priority() < 3;
            let mut name: String = s.title.chars().take(66).collect();
            if name.len() < s.title.len() {
                name.push('…');
            }
            let dims = match s.size() {
                Some((w, h)) => format!("{w} × {h}"),
                None => "Minimized".to_string(),
            };
            let label = format!("{}\t{dims}", name.replace('&', "&&"));
            let checked = if Some(s.hwnd) == current {
                MF_CHECKED
            } else {
                0
            };
            AppendMenuW(menu, MF_STRING | checked, i + 1, wide(&label).as_ptr());
        }
        let mut rc = RECT::default();
        GetWindowRect(button, &mut rc);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            rc.left,
            rc.bottom,
            0,
            parent,
            null(),
        );
        DestroyMenu(menu);
        id.checked_sub(1)
            .and_then(|idx| list.get(idx as usize))
            .cloned()
    }
}

pub const REFRESH: u32 = WM_APP + 1;
pub const CLOSED: u32 = WM_APP + 2;
pub const SETTLED: usize = 1;
pub const FALLBACK: usize = 2;

// Out-of-context events are dispatched on the thread that installed the hook.
// Only observe the chosen window's UI thread, never keys or pixels.
thread_local! {
    static WATCH: Cell<(HWND, HWND)> = const { Cell::new((null_mut(), null_mut())) };
}

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let (parent, source) = WATCH.get();
    if hwnd != source || parent.is_null() || object != OBJID_WINDOW || child != 0 {
        return;
    }
    unsafe {
        if event == EVENT_OBJECT_DESTROY {
            PostMessageW(parent, CLOSED, hwnd as usize, 0);
        } else {
            PostMessageW(parent, REFRESH, hwnd as usize, 0);
            if matches!(event, EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND) {
                // Windows may emit the event before the animation has completed.
                SetTimer(parent, SETTLED, 300, None);
            }
        }
    }
}

pub struct Watch {
    parent: HWND,
    hooks: [HWINEVENTHOOK; 3],
}

impl Watch {
    pub fn new(parent: HWND, source: &Source) -> Self {
        WATCH.set((parent, source.hwnd));
        let hooks = [
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        ]
        .map(|(first, last)| unsafe {
            SetWinEventHook(
                first,
                last,
                null_mut(),
                Some(on_event),
                source.pid,
                source.tid,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        });
        if hooks.iter().any(|h| h.is_null()) {
            // Some desktops deny WinEvents. Fall back to checking geometry once per second.
            unsafe {
                SetTimer(parent, FALLBACK, 1000, None);
            }
        }
        Self { parent, hooks }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        WATCH.set((null_mut(), null_mut()));
        unsafe {
            KillTimer(self.parent, SETTLED);
            KillTimer(self.parent, FALLBACK);
            for hook in self.hooks {
                if !hook.is_null() {
                    UnhookWinEvent(hook);
                }
            }
        }
    }
}
