//! Saved friends belong to the current Windows user. Keep both identity
//! material and passwords out of the ordinary Sideview preference files.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    ptr::{null, null_mut},
    slice, str,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

pub const LIMIT: usize = 12;
const FILE: &str = "friends.dat";
const HEADER: &[u8] = b"Sideview friends\0\x01";
const NAME_MAX: usize = 32;
const PASSWORD_MAX: usize = 128;
const RELAY_MAX: usize = 128;
const MAX_FILE: usize = 64 * 1024;
const INVALID: &str = "Saved friends file is invalid or damaged.";
const READ_ERROR: &str = "Unable to read saved friends.";
const WRITE_ERROR: &str = "Unable to save friends. Check folder permissions.";

#[derive(Clone)]
pub struct Profile {
    pub name: String,
    pub secret: [u8; 32],
    pub peer: [u8; 32],
    pub password: String,
    pub relay: String,
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.password.zeroize();
        self.name.zeroize();
        self.peer.zeroize();
        self.relay.zeroize();
    }
}

pub fn validate(name: &str, password: &str) -> Result<(), &'static str> {
    if name.contains('\0') || !(1..=NAME_MAX).contains(&name.trim().chars().count()) {
        return Err("Use 1 to 32 characters for the friend name.");
    }
    if password.contains('\0') || !(8..=PASSWORD_MAX).contains(&password.chars().count()) {
        return Err("Use 8 to 128 characters for the password.");
    }
    Ok(())
}

fn valid_relay(relay: &str) -> bool {
    (1..=RELAY_MAX).contains(&relay.len()) && relay.bytes().all(|b| b.is_ascii_graphic())
}

// A version tag, one record count, then two fixed-width keys and three
// length-prefixed UTF-8 strings per friend. Password whitespace is significant.
fn encode(profiles: &[Profile]) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    if profiles.len() > LIMIT {
        return Err("You can save up to 12 friends.");
    }
    // Reserve the worst case once so growth never leaves a plaintext allocation.
    let capacity =
        HEADER.len() + 1 + profiles.len() * (64 + 6 + 4 * (NAME_MAX + PASSWORD_MAX) + RELAY_MAX);
    let mut data = Zeroizing::new(Vec::with_capacity(capacity));
    data.extend_from_slice(HEADER);
    data.push(profiles.len() as u8);
    for profile in profiles {
        validate(&profile.name, &profile.password)?;
        if !valid_relay(&profile.relay) {
            return Err("Invalid saved relay.");
        }
        data.extend_from_slice(&profile.secret);
        data.extend_from_slice(&profile.peer);
        for field in [
            profile.name.trim(),
            profile.relay.as_str(),
            profile.password.as_str(),
        ] {
            data.extend_from_slice(&(field.len() as u16).to_be_bytes());
            data.extend_from_slice(field.as_bytes());
        }
    }
    Ok(data)
}

fn text(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let (size, bytes) = bytes.split_first_chunk::<2>()?;
    let (field, rest) = bytes.split_at_checked(u16::from_be_bytes(*size) as usize)?;
    Some((str::from_utf8(field).ok()?, rest))
}

fn decode(data: &[u8]) -> Option<Vec<Profile>> {
    let (&count, mut bytes) = data.strip_prefix(HEADER)?.split_first()?;
    if count as usize > LIMIT {
        return None;
    }
    let mut profiles = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (secret, remaining) = bytes.split_first_chunk::<32>()?;
        let (peer, remaining) = remaining.split_first_chunk::<32>()?;
        let (name, remaining) = text(remaining)?;
        let (relay, remaining) = text(remaining)?;
        if !valid_relay(relay) {
            return None;
        }
        let (password, remaining) = text(remaining)?;
        validate(name, password).ok()?;
        profiles.push(Profile {
            name: name.trim().to_owned(),
            password: password.to_owned(),
            secret: *secret,
            peer: *peer,
            relay: relay.to_owned(),
        });
        bytes = remaining;
    }
    bytes.is_empty().then_some(profiles)
}

enum Operation {
    Protect,
    Unprotect,
}

fn dpapi(bytes: &[u8], op: Operation) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(|_| INVALID)?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Both APIs read the input blob synchronously. Do not request machine
    // scope, interactive prompts, optional entropy or plaintext descriptions.
    unsafe {
        let ok = match op {
            Operation::Protect => CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
            Operation::Unprotect => CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(match op {
                Operation::Protect => "Windows could not protect saved friends.",
                Operation::Unprotect => "Windows could not unlock saved friends on this account.",
            });
        }
        // DPAPI returns a caller-owned LocalAlloc buffer. Erase that copy
        // before freeing it, and erase the Rust copy automatically on drop.
        let buffer = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(buffer.to_vec());
        buffer.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

pub fn load(config: &Path) -> Result<Vec<Profile>, &'static str> {
    let file = match File::open(config.join(FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(READ_ERROR),
    };
    let mut protected = Vec::new();
    file.take(MAX_FILE as u64 + 1)
        .read_to_end(&mut protected)
        .map_err(|_| READ_ERROR)?;
    if protected.is_empty() || protected.len() > MAX_FILE {
        return Err(INVALID);
    }
    let data = dpapi(&protected, Operation::Unprotect)?;
    decode(&data).ok_or(INVALID)
}

pub fn save(config: &Path, profiles: &[Profile]) -> Result<(), &'static str> {
    let data = encode(profiles)?;
    let protected = dpapi(&data, Operation::Protect)?;
    drop(data);
    fs::create_dir_all(config).map_err(|_| WRITE_ERROR)?;
    let temporary = config.join(format!("friends-{:016x}.tmp", rand::random::<u64>()));
    let mut file = File::create_new(&temporary).map_err(|_| WRITE_ERROR)?;
    // Only encrypted bytes ever reach disk. Preserve the previous file until
    // the complete replacement is flushed and ready for a same-directory rename.
    let written = file.write_all(&protected).and_then(|_| file.sync_all());
    drop(file);
    if written
        .and_then(|_| fs::rename(&temporary, config.join(FILE)))
        .is_err()
    {
        let _ = fs::remove_file(temporary);
        return Err(WRITE_ERROR);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Profile {
        Profile {
            name: "  Teammate 🎯  ".into(),
            secret: [42; 32],
            peer: [57; 32],
            password: "  🦀 sharing 🎨  ".into(),
            relay: "https://use1-1.relay.n0.iroh.link./".into(),
        }
    }

    #[test]
    fn validation_counts_characters_and_rejects_invalid_fields() {
        assert!(validate(&"🙂".repeat(32), &"🐾".repeat(128)).is_ok());
        assert!(validate("a", "12345678").is_ok());
        for name in ["   ", "a\0b", &"x".repeat(33)] {
            assert!(validate(name, "12345678").is_err());
        }
        for password in ["1234567", "12345678\0", &"x".repeat(129)] {
            assert!(validate("a", password).is_err());
        }
        assert!(encode(&vec![sample(); LIMIT + 1]).is_err());
        for relay in ["", "not a URL", "a\0b", "🐾", &"x".repeat(129)] {
            assert!(!valid_relay(relay));
        }
        assert!(valid_relay(&"x".repeat(128)));
    }

    #[test]
    fn rejects_truncation_trailing_bytes_and_malformed_records() {
        let mut data = encode(&[sample()]).unwrap();
        for end in 0..data.len() {
            assert!(decode(&data[..end]).is_none());
        }
        data.push(0);
        assert!(decode(&data).is_none());
        data.pop();
        data[HEADER.len()] = u8::MAX;
        assert!(decode(&data).is_none());
        data[HEADER.len()] = 1;
        *data.last_mut().unwrap() = 0xff;
        assert!(decode(&data).is_none());
    }

    #[test]
    fn dpapi_reopen_rename_and_forget() {
        let dir = Path::new("target").join(format!("friends-test-{:016x}", rand::random::<u64>()));
        assert!(load(&dir).unwrap().is_empty());
        let one = sample();
        let mut two = sample();
        two.name = "Bob".into();
        two.peer = [7; 32];
        save(&dir, &[one.clone(), two]).unwrap();
        let file = dir.join(FILE);
        let raw = fs::read(&file).unwrap();
        for private in [
            one.password.as_bytes(),
            one.name.trim().as_bytes(),
            &one.secret,
        ] {
            assert!(!raw.windows(private.len()).any(|part| part == private));
        }
        let mut items = load(&dir).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, one.name.trim());
        assert!(items[0].password == one.password);
        assert!(items[0].secret == one.secret);
        assert_eq!(items[0].relay, one.relay);
        assert_eq!(items[1].peer, [7; 32]);
        items.pop();
        items[0].name = "New name".into();
        save(&dir, &items).unwrap();
        items[0].password.clear();
        assert!(save(&dir, &items).is_err());
        let items = load(&dir).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "New name");
        assert!(items[0].password == one.password);
        save(&dir, &[]).unwrap();
        assert!(load(&dir).unwrap().is_empty());
        fs::write(&file, b"invalid").unwrap();
        assert!(load(&dir).is_err());
        fs::remove_file(&file).unwrap();
        // An existing directory at the destination forces rename to fail.
        // The temporary file must have been cleaned up.
        fs::create_dir(&file).unwrap();
        assert!(save(&dir, &[one]).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
