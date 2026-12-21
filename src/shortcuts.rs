use crate::{
    App,
    bind::{self, Bind, Binds, COUNT, DEFAULTS},
    ui,
};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const ACTIONS: [&str; COUNT] = [
    "Show / hide overlay",
    "Cycle corners",
    "Cycle widths",
    "Edit / lock overlay",
    "Draw mode",
    "Incoming drawings",
    "Select zone",
    "Full monitor 1:1",
];

#[derive(Default)]
pub struct Shortcuts {
    path: Option<PathBuf>,
    pub current: Cell<Binds>,
    // Zero indicates that no Windows hotkey is registered for this action.
    ids: Cell<[i32; COUNT]>,
    pub draft: Cell<Option<Binds>>,
    pub recording: Cell<Option<usize>>,
    pub error: RefCell<String>,
}

fn load(path: Option<&Path>) -> Binds {
    path.and_then(|p| fs::read_to_string(p).ok())
        .and_then(|text| bind::decode(text.trim()))
        .unwrap_or(DEFAULTS)
}

fn write(path: &Path, binds: Binds) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bind::encode(binds))?;
    fs::rename(temporary, path)
}

fn register(hwnd: HWND, id: i32, b: Bind) -> bool {
    unsafe { RegisterHotKey(hwnd, id, b.mods | MOD_NOREPEAT, b.key) != 0 }
}

fn release_except(hwnd: HWND, ids: [i32; COUNT], keep: [i32; COUNT]) {
    for id in ids {
        if id != 0 && !keep.contains(&id) {
            unsafe {
                UnregisterHotKey(hwnd, id);
            }
        }
    }
}

impl Shortcuts {
    #[cfg(test)]
    pub fn layout_fixture() -> Self {
        // Model available keys in UI previews without taking global shortcuts.
        Self {
            current: Cell::new(DEFAULTS),
            ids: Cell::new(std::array::from_fn(|i| i as i32 + 1)),
            ..Default::default()
        }
    }

    pub fn start(hwnd: HWND, path: Option<PathBuf>) -> Self {
        let binds = load(path.as_deref());
        let ids = std::array::from_fn(|i| {
            let id = i as i32 + 1;
            if binds[i].is_some_and(|b| register(hwnd, id, b)) {
                id
            } else {
                0
            }
        });
        Self {
            path,
            current: Cell::new(binds),
            ids: Cell::new(ids),
            ..Default::default()
        }
    }

    pub fn shutdown(&self, hwnd: HWND) {
        release_except(hwnd, self.ids.take(), [0; COUNT]);
    }

    pub fn missing(&self, i: usize) -> bool {
        self.current.get()[i].is_some() && self.ids.get()[i] == 0
    }

    pub fn action(&self, id: usize) -> Option<usize> {
        self.ids
            .get()
            .iter()
            .position(|&n| n != 0 && n as usize == id)
    }

    fn assign(&self, index: usize, b: Option<Bind>) {
        let Some(mut draft) = self.draft.get() else {
            return;
        };
        if b.is_some()
            && let Some(other) = (0..COUNT).find(|&j| j != index && draft[j] == b)
        {
            self.error
                .replace(format!("Already assigned to {}.", ACTIONS[other]));
            return;
        }
        draft[index] = b;
        self.draft.set(Some(draft));
        self.recording.set(None);
        self.error.borrow_mut().clear();
    }

    // Reserve new combinations before releasing any current ones. Reuse an
    // existing registration when a shortcut moves to another action.
    fn commit(&self, hwnd: HWND, draft: Binds) -> Result<(), String> {
        let old = self.ids.get();
        let active = self.current.get();
        let mut next = [0; COUNT];
        for (i, binding) in draft.iter().enumerate() {
            let Some(b) = *binding else { continue };
            if let Some(j) = (0..COUNT).find(|&j| old[j] != 0 && active[j] == Some(b)) {
                next[i] = old[j];
                continue;
            }
            // Allow a full second set while staging a replacement.
            let id = (1..=2 * COUNT as i32)
                .find(|id| !old.contains(id) && !next.contains(id))
                .unwrap();
            if register(hwnd, id, b) {
                next[i] = id;
            } else if active[i] != Some(b) {
                release_except(hwnd, next, old);
                return Err(format!(
                    "{} is unavailable. Choose another shortcut.",
                    bind::label(Some(b))
                ));
            }
        }
        let saved = self
            .path
            .as_deref()
            .is_some_and(|p| write(p, draft).is_ok());
        if !saved {
            release_except(hwnd, next, old);
            return Err("Couldn't save keybinds. Your current shortcuts still work.".into());
        }
        self.current.set(draft);
        self.ids.set(next);
        release_except(hwnd, old, next);
        Ok(())
    }
}

impl App {
    pub fn shortcut_command(&self, id: usize) {
        let keys = &self.hotkeys;
        let previous = keys.recording.take();
        keys.error.borrow_mut().clear();
        if id == ui::KEYBINDS {
            keys.draft.set(Some(keys.current.get()));
            ui::switch_page(self);
            return;
        }
        let Some(draft) = keys.draft.get() else {
            return;
        };
        match id {
            ui::SAVE_KEYS | ui::CANCEL_KEYS => {
                if id == ui::SAVE_KEYS
                    && let Err(message) = keys.commit(self.hwnd, draft)
                {
                    keys.error.replace(message);
                    ui::refresh(self);
                    return;
                }
                keys.draft.set(None);
                ui::switch_page(self);
                return;
            }
            ui::DEFAULT_KEYS => keys.draft.set(Some(DEFAULTS)),
            _ if (ui::RECORD..ui::RECORD + COUNT).contains(&id) => {
                let i = id - ui::RECORD;
                if previous != Some(i) {
                    keys.recording.set(Some(i));
                }
            }
            _ if (ui::CLEAR..ui::CLEAR + COUNT).contains(&id) => keys.assign(id - ui::CLEAR, None),
            _ => return,
        }
        ui::refresh(self);
    }

    pub fn stop_recording(&self) {
        if self.hotkeys.recording.take().is_some() {
            self.hotkeys.error.borrow_mut().clear();
            ui::refresh(self);
        }
    }

    fn record(&self, key: u32, mods: u32) {
        let Some(i) = self.hotkeys.recording.get() else {
            return;
        };
        match bind::from_key(mods, key) {
            Ok(b) => self.hotkeys.assign(i, Some(b)),
            Err(message) => {
                self.hotkeys.error.replace(message.into());
            }
        }
        ui::refresh(self);
    }

    // An already registered chord comes through WM_HOTKEY rather than
    // WM_KEYDOWN. During capture, consume it instead of triggering the action.
    pub fn registered_key(&self, id: usize) {
        let Some(i) = self.hotkeys.action(id) else {
            return;
        };
        let Some(b) = self.hotkeys.current.get()[i] else {
            return;
        };
        let input = self.drawing.input.hwnd();
        if self.hotkeys.recording.get().is_some() {
            self.record(b.key, b.mods);
        } else if b.draw_shortcut() && !input.is_null() && unsafe { GetForegroundWindow() } == input
        {
            // A legacy global binding may use a newly reserved chord. Let
            // the focused drawing window handle it as a local shortcut.
            unsafe {
                SendMessageW(input, WM_KEYDOWN, b.key as usize, 0);
            }
        } else {
            self.hotkey(i + 1);
        }
    }

    // Called by the normal UI message loop. Never install a keyboard hook.
    pub fn shortcut_input(&self, msg: &MSG) -> bool {
        if self.hotkeys.draft.get().is_none() || !matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN)
        {
            return false;
        }
        if msg.hwnd != self.hwnd && unsafe { IsChild(self.hwnd, msg.hwnd) } == 0 {
            return false;
        }
        let key = msg.wParam as u16;
        if key == VK_ESCAPE {
            if self.hotkeys.recording.get().is_some() {
                self.stop_recording();
            } else {
                self.shortcut_command(ui::CANCEL_KEYS);
            }
            return true;
        }
        let Some(i) = self.hotkeys.recording.get() else {
            return false;
        };
        if key == VK_TAB {
            self.stop_recording();
            return false;
        }
        if msg.lParam & (1 << 30) != 0
            || matches!(key, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN)
        {
            return true;
        }
        if key == VK_BACK {
            self.hotkeys.assign(i, None);
            ui::refresh(self);
            return true;
        }
        let down = |vk: u16| unsafe { GetKeyState(vk as i32) < 0 };
        let mut mods = 0;
        for (vk, flag) in [
            (VK_CONTROL, MOD_CONTROL),
            (VK_SHIFT, MOD_SHIFT),
            (VK_MENU, MOD_ALT),
            (VK_LWIN, MOD_WIN),
            (VK_RWIN, MOD_WIN),
        ] {
            if down(vk) {
                mods |= flag;
            }
        }
        self.record(key as u32, mods);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Editor, Overlay, Settings, Status, window_proc};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

    #[test]
    fn duplicate_keeps_the_previous_assignment() {
        let keys = Shortcuts::default();
        keys.draft.set(Some(DEFAULTS));
        keys.recording.set(Some(1));
        keys.assign(1, DEFAULTS[0]);
        assert_eq!(keys.draft.get(), Some(DEFAULTS));
        assert_eq!(keys.recording.get(), Some(1));
        assert!(keys.error.borrow().contains(ACTIONS[0]));
        keys.assign(1, None);
        assert_eq!(keys.draft.get().unwrap()[1], None);
        assert!(keys.error.borrow().is_empty());
        keys.assign(1, DEFAULTS[5]);
        assert_eq!(keys.draft.get().unwrap()[1], None);
        assert!(keys.error.borrow().contains(ACTIONS[5]));
    }

    #[test]
    fn preferences_survive_replacement_and_fall_back_if_damaged() {
        let path = PathBuf::from(format!("target/shortcut-file-{}.txt", std::process::id()));
        assert_eq!(load(None), DEFAULTS);
        write(&path, DEFAULTS).unwrap();
        let custom = [
            None,
            DEFAULTS[3],
            DEFAULTS[0],
            None,
            DEFAULTS[1],
            None,
            DEFAULTS[7],
            DEFAULTS[6],
        ];
        write(&path, custom).unwrap();
        assert_eq!(load(Some(&path)), custom);
        fs::write(&path, "incorrect format").unwrap();
        assert_eq!(load(Some(&path)), DEFAULTS);
        fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore = "Windows integration test using temporary Ctrl+Alt+Shift+F13 through F24 registrations"]
    fn rebind_save_and_relaunch() {
        let path = PathBuf::from(format!("target/shortcut-window-{}.txt", std::process::id()));
        let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
        let chord = |key: u16| bind::from_key(mods, key as u32).unwrap();
        let initial = [
            VK_F13, VK_F14, VK_F15, VK_F16, VK_F21, VK_F22, VK_F23, VK_F24,
        ]
        .map(|key| Some(chord(key)));
        write(&path, initial).unwrap();
        unsafe {
            let instance = GetModuleHandleW(null());
            let (hwnd, dpi) = ui::create(instance, Some(window_proc)).unwrap();
            let app = App {
                hwnd,
                dpi: Cell::new(dpi),
                overlay: Overlay::create(instance).unwrap(),
                settings: Cell::new(Settings::default()),
                editor: Editor::default(),
                source: RefCell::new(None),
                watch: RefCell::new(None),
                hover: Cell::new(null_mut()),
                status: Cell::new(Status::Idle),
                hotkeys: Shortcuts::start(hwnd, Some(path.clone())),
                drawing: crate::drawing::Drawing::default(),
            };
            let keys = &app.hotkeys;
            assert_eq!(keys.ids.get(), [1, 2, 3, 4, 5, 6, 7, 8]);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const app) as isize);
            ui::controls(hwnd, dpi, true).unwrap();
            let click = |id| {
                SendMessageW(GetDlgItem(hwnd, id as i32), BM_CLICK, 0, 0);
            };
            click(ui::KEYBINDS);
            assert_eq!(keys.draft.get(), Some(initial));
            let input = |key: u16| {
                app.shortcut_input(&MSG {
                    hwnd: GetDlgItem(hwnd, ui::RECORD as i32),
                    message: WM_KEYDOWN,
                    wParam: key as usize,
                    ..Default::default()
                })
            };
            click(ui::RECORD);
            assert!(input(VK_ESCAPE));
            assert!(keys.recording.get().is_none());
            assert_eq!(keys.draft.get(), Some(initial));
            click(ui::RECORD);
            assert!(input(VK_BACK));
            assert_eq!(keys.draft.get().unwrap()[0], None);
            assert!(input(VK_ESCAPE));
            assert!(keys.draft.get().is_none());
            click(ui::KEYBINDS);
            click(ui::RECORD);
            app.registered_key(2);
            assert_eq!(keys.draft.get(), Some(initial));
            assert_eq!(app.settings.get().corner, Settings::default().corner);
            assert!(!keys.error.borrow().is_empty());
            app.record(VK_F17 as u32, mods);
            click(ui::CLEAR + 3);
            click(ui::CLEAR + 6);
            click(ui::CLEAR + 7);
            click(ui::RECORD + 4);
            app.record(VK_F23 as u32, mods);
            click(ui::CLEAR + 5);
            // Move two active keys to the zone actions via WM_HOTKEY capture.
            click(ui::RECORD + 6);
            app.registered_key(5);
            click(ui::RECORD + 7);
            app.registered_key(6);
            click(ui::SAVE_KEYS);
            let saved = [
                Some(chord(VK_F17)),
                initial[1],
                initial[2],
                None,
                Some(chord(VK_F23)),
                None,
                initial[4],
                initial[5],
            ];
            assert_eq!(keys.current.get(), saved);
            assert_eq!(load(Some(&path)), saved);
            assert!(keys.draft.get().is_none());
            assert_eq!(keys.action(1), None);
            assert_eq!(keys.action(keys.ids.get()[4] as usize), Some(4));
            assert_eq!(keys.ids.get()[5], 0);
            assert_eq!(keys.action(5), Some(6));
            assert_eq!(keys.action(6), Some(7));
            assert_eq!(keys.action(8), None);
            click(ui::KEYBINDS);
            click(ui::DEFAULT_KEYS);
            assert_eq!(keys.draft.get(), Some(DEFAULTS));
            click(ui::CANCEL_KEYS);
            assert_eq!(keys.current.get(), saved);
            // Force a collision after staging the first new key.
            let taken = chord(VK_F18);
            assert!(register(hwnd, 80, taken));
            let mut candidate = [None; COUNT];
            candidate[0] = Some(chord(VK_F19));
            candidate[1] = Some(taken);
            let old_ids = keys.ids.get();
            assert!(keys.commit(hwnd, candidate).is_err());
            assert_eq!(keys.ids.get(), old_ids);
            assert_eq!(load(Some(&path)), saved);
            assert!(register(hwnd, 81, chord(VK_F19)));
            UnregisterHotKey(hwnd, 81);
            UnregisterHotKey(hwnd, 80);
            // An unwritable preferences path must also roll back all new keys.
            let no_file = Shortcuts::default();
            let mut replacement = [None; COUNT];
            replacement[7] = Some(chord(VK_F20));
            assert!(no_file.commit(hwnd, replacement).is_err());
            assert!(register(hwnd, 82, chord(VK_F20)));
            UnregisterHotKey(hwnd, 82);
            let mut swapped = saved;
            swapped.swap(0, 1);
            keys.commit(hwnd, swapped).unwrap();
            assert_eq!(keys.action(old_ids[0] as usize), Some(1));
            let corner = app.settings.get().corner;
            SendMessageW(hwnd, WM_HOTKEY, old_ids[0] as usize, 0);
            assert_eq!(app.settings.get().corner, (corner + 1) % 4);
            DestroyWindow(hwnd);
            let (next, _) = ui::create(instance, Some(window_proc)).unwrap();
            let restored = Shortcuts::start(next, Some(path.clone()));
            assert_eq!(restored.current.get(), swapped);
            assert_eq!(restored.ids.get(), [1, 2, 3, 0, 5, 0, 7, 8]);
            restored.shutdown(next);
            DestroyWindow(next);
        }
        fs::remove_file(path).unwrap();
    }
}
