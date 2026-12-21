use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bind {
    pub mods: u32,
    pub key: u32,
}

// Stable action order in the preferences file, independent of Windows hotkey IDs.
pub const COUNT: usize = 8;
pub type Binds = [Option<Bind>; COUNT];
pub const DEFAULTS: Binds = [
    default_key(VK_F8),
    default_key(VK_F9),
    default_key(VK_F10),
    default_key(VK_F7),
    default_key(VK_F6),
    default_key(VK_F5),
    default_key(VK_F4),
    default_key(VK_F3),
];

const fn default_key(key: u16) -> Option<Bind> {
    Some(Bind {
        mods: MOD_CONTROL | MOD_SHIFT,
        key: key as u32,
    })
}

impl Bind {
    pub fn draw_shortcut(self) -> bool {
        (self.mods == MOD_CONTROL && matches!(self.key as u16, VK_Z | VK_Y | VK_DELETE))
            || (self.mods == (MOD_CONTROL | MOD_SHIFT) && self.key == VK_Z as u32)
    }
}

pub fn from_key(mods: u32, key: u32) -> Result<Bind, &'static str> {
    let bind = stored_key(mods, key)?;
    if bind.draw_shortcut() {
        return Err("That shortcut is reserved for drawing.");
    }
    Ok(bind)
}

// Keep existing bindings readable even when a chord is now reserved for drawing.
fn stored_key(mods: u32, key: u32) -> Result<Bind, &'static str> {
    if mods & !(MOD_CONTROL | MOD_ALT | MOD_SHIFT) != 0 {
        return Err("Use Ctrl, Alt or Shift as modifiers.");
    }
    let vk = u16::try_from(key).map_err(|_| "Choose another key.")?;
    if matches!(
        vk,
        VK_ESCAPE | VK_BACK | VK_TAB | VK_LWIN | VK_RWIN | VK_F12
    ) || (mods & MOD_ALT != 0 && matches!(vk, VK_F4 | VK_SPACE))
        || (vk == VK_DELETE && mods & MOD_ALT != 0 && mods & MOD_CONTROL != 0)
    {
        return Err("That shortcut is reserved. Try another.");
    }
    if key_name(vk).is_none() {
        return Err("Choose a letter, number, function or navigation key.");
    }
    // A global single-letter shortcut would swallow normal typing in other apps.
    if mods & (MOD_CONTROL | MOD_ALT) == 0
        && !matches!(
            vk,
            VK_F1..=VK_F24 | VK_PAUSE | VK_INSERT | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
        )
    {
        return Err("Hold Ctrl or Alt with this key.");
    }
    Ok(Bind { mods, key })
}

fn key_name(vk: u16) -> Option<String> {
    let name = match vk {
        VK_0..=VK_9 | VK_A..=VK_Z => return Some((vk as u8 as char).to_string()),
        VK_F1..=VK_F24 => return Some(format!("F{}", vk - VK_F1 + 1)),
        VK_NUMPAD0..=VK_NUMPAD9 => return Some(format!("Num {}", vk - VK_NUMPAD0)),
        VK_OEM_1..=VK_OEM_3 | VK_OEM_4..=VK_OEM_8 | VK_OEM_102 => {
            // Punctuation depends on the active keyboard layout. Ignore the dead-key flag.
            let code = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_CHAR) } & 0xffff;
            // A layout change must not invalidate the saved shortcuts.
            return Some(match char::from_u32(code) {
                Some(c) if !c.is_control() => c.to_string(),
                _ => format!("OEM {vk}"),
            });
        }
        VK_MULTIPLY => "Num *",
        VK_ADD => "Num +",
        VK_SUBTRACT => "Num -",
        VK_DECIMAL => "Num .",
        VK_DIVIDE => "Num /",
        VK_PAUSE => "Pause",
        VK_INSERT => "Insert",
        VK_DELETE => "Delete",
        VK_HOME => "Home",
        VK_END => "End",
        VK_PRIOR => "PgUp",
        VK_NEXT => "PgDn",
        VK_UP => "Up",
        VK_DOWN => "Down",
        VK_LEFT => "Left",
        VK_RIGHT => "Right",
        VK_SPACE => "Space",
        VK_RETURN => "Enter",
        _ => return None,
    };
    Some(name.to_owned())
}

pub fn label(bind: Option<Bind>) -> String {
    let Some(bind) = bind else {
        return "Unbound".into();
    };
    let mut text = String::new();
    for (flag, name) in [
        (MOD_CONTROL, "Ctrl"),
        (MOD_ALT, "Alt"),
        (MOD_SHIFT, "Shift"),
    ] {
        if bind.mods & flag != 0 {
            text.push_str(name);
            text.push_str(" + ");
        }
    }
    text.push_str(&key_name(bind.key as u16).unwrap_or_else(|| "?".into()));
    text
}

// Persist virtual keys, never their display names.
pub fn encode(binds: Binds) -> String {
    binds
        .map(|b| match b {
            Some(b) => format!("{}:{}", b.mods, b.key),
            None => "-".into(),
        })
        .join(",")
}

pub fn decode(text: &str) -> Option<Binds> {
    let mut fields = text.trim().split(',');
    let mut binds = [None; COUNT];
    for i in 0..binds.len() {
        let Some(field) = fields.next() else {
            // Earlier releases saved four or six slots. Keep the user's keys
            // and deliberately unbound slots, adding only unused new defaults.
            if !matches!(i, 4 | 6) {
                return None;
            }
            for j in i..COUNT {
                if !binds[..j].contains(&DEFAULTS[j]) {
                    binds[j] = DEFAULTS[j];
                }
            }
            return Some(binds);
        };
        if field == "-" {
            continue;
        }
        let (mods, key) = field.split_once(':')?;
        let bind = stored_key(mods.parse().ok()?, key.parse().ok()?).ok()?;
        if binds[..i].contains(&Some(bind)) {
            return None;
        }
        binds[i] = Some(bind);
    }
    fields.next().is_none().then_some(binds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_eight_actions() {
        assert_eq!(
            DEFAULTS.map(label),
            [
                "Ctrl + Shift + F8",
                "Ctrl + Shift + F9",
                "Ctrl + Shift + F10",
                "Ctrl + Shift + F7",
                "Ctrl + Shift + F6",
                "Ctrl + Shift + F5",
                "Ctrl + Shift + F4",
                "Ctrl + Shift + F3",
            ]
        );
        assert_eq!(decode(&encode(DEFAULTS)), Some(DEFAULTS));
    }

    #[test]
    fn custom_shortcuts_and_cleared_slots_round_trip() {
        let binds = [
            Some(from_key(0, VK_F2 as u32).unwrap()),
            None,
            Some(from_key(MOD_CONTROL | MOD_ALT, VK_K as u32).unwrap()),
            None,
            Some(from_key(0, VK_F3 as u32).unwrap()),
            None,
            Some(from_key(MOD_CONTROL, VK_W as u32).unwrap()),
            Some(from_key(0, VK_F11 as u32).unwrap()),
        ];
        assert_eq!(
            binds.map(label),
            [
                "F2",
                "Unbound",
                "Ctrl + Alt + K",
                "Unbound",
                "F3",
                "Unbound",
                "Ctrl + W",
                "F11",
            ]
        );
        assert_eq!(decode(&encode(binds)), Some(binds));
        assert_eq!(decode("-,-,-,-,-,-,-,-"), Some([None; COUNT]));
    }

    #[test]
    fn migrates_four_slots_without_overriding_existing_keys() {
        assert_eq!(decode("6:119,6:120,6:121,6:118"), Some(DEFAULTS));
        let mut expected = DEFAULTS;
        expected[..4].fill(None);
        assert_eq!(decode("-,-,-,-"), Some(expected));
        expected.swap(0, 4);
        assert_eq!(decode("6:117,-,-,-"), Some(expected));
        let old = decode("2:90,6:116,-,6:117").unwrap();
        assert!(old[0].unwrap().draw_shortcut());
        assert_eq!(old[1..6], [DEFAULTS[5], None, DEFAULTS[4], None, None]);
        assert_eq!(old[6..], DEFAULTS[6..]);
        assert_eq!(decode(&encode(old)), Some(old));
    }

    #[test]
    fn migrates_six_slots_without_overriding_zone_shortcuts() {
        assert_eq!(
            decode("6:119,6:120,6:121,6:118,6:117,6:116"),
            Some(DEFAULTS)
        );
        let mut expected = DEFAULTS;
        expected[..6].fill(None);
        assert_eq!(decode("-,-,-,-,-,-"), Some(expected));
        expected.swap(4, 6);
        assert_eq!(decode("-,-,-,-,6:115,-"), Some(expected));
        expected.swap(0, 7);
        assert_eq!(decode("6:114,-,-,-,6:115,-"), Some(expected));
        assert_eq!(decode(&encode(expected)), Some(expected));
    }

    #[test]
    fn rejects_typing_reserved_and_invalid_keys() {
        for (mods, key) in [
            (0, VK_A),
            (MOD_SHIFT, VK_0),
            (MOD_ALT, VK_F4),
            (MOD_ALT, VK_SPACE),
            (MOD_CONTROL | MOD_ALT, VK_DELETE),
            (MOD_CONTROL, VK_F12),
            (MOD_WIN, VK_K),
            (MOD_ALT, VK_TAB),
            (MOD_SHIFT, VK_ESCAPE),
            (MOD_CONTROL, VK_BACK),
            (MOD_CONTROL, VK_Z),
            (MOD_CONTROL | MOD_SHIFT, VK_Z),
            (MOD_CONTROL, VK_Y),
            (MOD_CONTROL, VK_DELETE),
            (MOD_ALT, VK_SHIFT),
        ] {
            assert!(from_key(mods, key as u32).is_err());
        }
        assert!(from_key(MOD_CONTROL, u32::MAX).is_err());
    }

    #[test]
    fn rejects_duplicate_and_malformed_settings() {
        for bad in [
            "",
            "-,-,-",
            "-,-,-,-,-",
            "-,-,-,-,-,-,-",
            "-,-,-,-,-,-,-,-,-",
            "6:119,-,-,6:119",
            "6:119,-,-,-,-,6:119",
            "-,-,-,-,-,-,6:115,6:115",
            "0:65,-,-,-",
            "x:76,-,-,-",
            "-,4:,-,-",
        ] {
            assert!(decode(bad).is_none());
        }
    }
}
