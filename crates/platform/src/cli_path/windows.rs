//! The registry behind [`Environment`]. Reads never create keys or expand
//! values; writes touch only the per-user `Path` value and asciimural's own
//! record key.

use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
    REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

use super::{Environment, Owned, State, UserPath};

const USER_KEY: &str = "Environment";
const MACHINE_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const RECORD_KEY: &str = r"Software\asciimural\CliPath";
const PATH: &str = "Path";
/// Values longer than this aren't a PATH anyone typed.
const MAX_BYTES: usize = 1 << 20;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

/// The folder to put on PATH, or why it can't be.
pub(super) fn folder(exe: &Path) -> io::Result<Result<String, State>> {
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("no executable folder"))?;
    Ok(dir
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| State::Unavailable("This copy's folder name isn't valid Unicode.".into())))
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the successfully opened key.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(root: HKEY, path: &str, access: u32) -> io::Result<Option<Self>> {
        let mut key = null_mut();
        // SAFETY: terminated path; output points to a live handle slot.
        let code = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, access, &mut key) };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code)?;
        Ok(Some(Self(key)))
    }

    fn create(root: HKEY, path: &str) -> io::Result<Self> {
        let mut key = null_mut();
        // SAFETY: terminated path, default security, live output slot.
        check(unsafe {
            RegCreateKeyExW(
                root,
                wide(path).as_ptr(),
                0,
                null(),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                null(),
                &mut key,
                null_mut(),
            )
        })?;
        Ok(Self(key))
    }

    /// The raw value, its whole length however long, never expanded.
    fn read(&self, name: &str) -> io::Result<Option<(u32, Vec<u8>)>> {
        let name = wide(name);
        let mut buffer = vec![0u8; 4096];
        loop {
            let mut size = buffer.len() as u32;
            let mut kind = 0;
            // SAFETY: the buffer is writable for `size` bytes and the outputs
            // are valid. RegQueryValueExW doesn't promise a terminator.
            let code = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    null(),
                    &mut kind,
                    buffer.as_mut_ptr(),
                    &mut size,
                )
            };
            match code {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA if (size as usize) <= MAX_BYTES => {
                    buffer.resize(size as usize + 2, 0);
                }
                ERROR_MORE_DATA => return Ok(Some((0, Vec::new()))),
                _ => {
                    check(code)?;
                    buffer.truncate(size as usize);
                    return Ok(Some((kind, buffer)));
                }
            }
        }
    }

    fn write(&self, name: &str, kind: u32, bytes: &[u8]) -> io::Result<()> {
        // SAFETY: the key is open for writes and the byte count matches.
        check(unsafe {
            RegSetValueExW(
                self.0,
                wide(name).as_ptr(),
                0,
                kind,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        })
    }
}

/// Text from a string value: one terminator allowed, nothing else odd.
fn text(bytes: &[u8]) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    if units.contains(&0) {
        return None;
    }
    String::from_utf16(&units).ok()
}

fn string_bytes(text: &str) -> Vec<u8> {
    wide(text).into_iter().flat_map(u16::to_le_bytes).collect()
}

/// The real per-user environment, or a scratch copy of its layout for tests.
pub struct Registry {
    root: String,
    machine: Option<String>,
    process: Option<String>,
}

impl Registry {
    pub fn user() -> Self {
        Self {
            root: String::new(),
            machine: Some(MACHINE_KEY.into()),
            process: None,
        }
    }

    /// Everything under `HKCU\<root>`: `Environment`, the record, and the
    /// machine `Path` in `Machine`. Never announces changes.
    pub fn scratch(root: &str, process_path: &str) -> Self {
        Self {
            root: root.into(),
            machine: None,
            process: Some(process_path.into()),
        }
    }

    fn user_key(&self, path: &str) -> String {
        if self.root.is_empty() {
            path.into()
        } else {
            format!(r"{}\{path}", self.root)
        }
    }
}

impl Environment for Registry {
    fn user_path(&self) -> io::Result<UserPath> {
        let Some(key) = Key::open(HKEY_CURRENT_USER, &self.user_key(USER_KEY), KEY_QUERY_VALUE)?
        else {
            return Ok(UserPath::Missing);
        };
        Ok(match key.read(PATH)? {
            None => UserPath::Missing,
            Some((kind @ (REG_SZ | REG_EXPAND_SZ), bytes)) => match text(&bytes) {
                Some(text) => UserPath::Text {
                    expand: kind == REG_EXPAND_SZ,
                    text,
                },
                None => UserPath::Unusual,
            },
            Some(_) => UserPath::Unusual,
        })
    }

    fn write_user_path(&mut self, value: Option<(bool, &str)>) -> io::Result<()> {
        let path = self.user_key(USER_KEY);
        match value {
            Some((expand, text)) => Key::create(HKEY_CURRENT_USER, &path)?.write(
                PATH,
                if expand { REG_EXPAND_SZ } else { REG_SZ },
                &string_bytes(text),
            ),
            None => {
                let Some(key) = Key::open(HKEY_CURRENT_USER, &path, KEY_SET_VALUE)? else {
                    return Ok(());
                };
                // SAFETY: open for writes; only the Path value is removed.
                let code = unsafe { RegDeleteValueW(key.0, wide(PATH).as_ptr()) };
                if code == ERROR_FILE_NOT_FOUND {
                    Ok(())
                } else {
                    check(code)
                }
            }
        }
    }

    fn machine_path(&self) -> io::Result<String> {
        let (root, path) = match &self.machine {
            Some(path) => (HKEY_LOCAL_MACHINE, path.clone()),
            None => (HKEY_CURRENT_USER, self.user_key("Machine")),
        };
        let Some(key) = Key::open(root, &path, KEY_QUERY_VALUE)? else {
            return Ok(String::new());
        };
        Ok(match key.read(PATH)? {
            Some((REG_SZ | REG_EXPAND_SZ, bytes)) => text(&bytes).unwrap_or_default(),
            _ => String::new(),
        })
    }

    fn owned(&self) -> io::Result<Option<Owned>> {
        let Some(key) = Key::open(
            HKEY_CURRENT_USER,
            &self.user_key(RECORD_KEY),
            KEY_QUERY_VALUE,
        )?
        else {
            return Ok(None);
        };
        let segment = match key.read("Segment")? {
            Some((REG_SZ, bytes)) => text(&bytes),
            None => return Ok(None),
            Some(_) => None,
        }
        .ok_or_else(|| io::Error::other("asciimural's PATH record is damaged"))?;
        let created = match key.read("Created")? {
            Some((REG_DWORD, bytes)) if bytes.len() == 4 => bytes != [0; 4],
            _ => false,
        };
        Ok(Some(Owned { segment, created }))
    }

    fn write_owned(&mut self, owned: Option<&Owned>) -> io::Result<()> {
        let path = self.user_key(RECORD_KEY);
        match owned {
            Some(owned) => {
                let key = Key::create(HKEY_CURRENT_USER, &path)?;
                key.write("Segment", REG_SZ, &string_bytes(&owned.segment))?;
                key.write(
                    "Created",
                    REG_DWORD,
                    &u32::from(owned.created).to_le_bytes(),
                )
            }
            None => {
                // SAFETY: terminated path; deletes only asciimural's own key.
                let code = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&path).as_ptr()) };
                if code == ERROR_FILE_NOT_FOUND {
                    Ok(())
                } else {
                    check(code)
                }
            }
        }
    }

    fn expand(&self, text: &str) -> String {
        let source = wide(text);
        let mut buffer = vec![0u16; text.len() + 1];
        loop {
            // SAFETY: terminated source; the output holds `len` units.
            let needed = unsafe {
                ExpandEnvironmentStringsW(source.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
            } as usize;
            if needed == 0 {
                return text.to_owned();
            }
            if needed <= buffer.len() {
                return String::from_utf16_lossy(&buffer[..needed - 1]);
            }
            buffer.resize(needed, 0);
        }
    }

    fn process_path(&self) -> String {
        self.process.clone().unwrap_or_else(|| {
            std::env::var_os("PATH")
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    }

    fn has_exe(&self, folder: &str) -> bool {
        Path::new(folder.trim_matches('"'))
            .join("asciimural.exe")
            .is_file()
    }

    fn announce(&mut self) {
        if self.process.is_some() {
            return;
        }
        let name = wide("Environment");
        let mut result = 0;
        // SAFETY: terminated string that outlives the bounded call; hung
        // windows are skipped.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                name.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                &mut result,
            )
        };
    }
}

/// Serialize cooperating Settings, CLI and installer changes in this session.
pub(super) struct Mutation(std::os::windows::io::OwnedHandle);

impl Mutation {
    pub(super) fn lock() -> io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        // SAFETY: default user DACL, non-inheritable handle, terminated name.
        let handle =
            unsafe { CreateMutexW(null(), 0, wide(r"Local\asciimural-cli-path").as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful CreateMutexW returns an owned kernel handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: live mutex handle. Bounded, so Settings never stalls.
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), 1000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            _ => Err(io::Error::other(
                "The terminal command is being changed elsewhere. Try again.",
            )),
        }
    }
}

impl Drop for Mutation {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: the current thread owns the mutex after a successful wait.
        unsafe { windows_sys::Win32::System::Threading::ReleaseMutex(self.0.as_raw_handle()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_path::WindowsCli;

    /// A scratch key under HKCU, deleted afterwards. The user's real
    /// environment is never opened for writing.
    struct Scratch(String);

    impl Scratch {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self(format!(
                r"Software\asciimural-tests\cli-path-{}-{nanos}",
                std::process::id()
            ))
        }

        fn registry(&self) -> Registry {
            Registry::scratch(&self.0, r"C:\Windows")
        }

        fn raw(&self, kind: u32, bytes: &[u8]) {
            Key::create(HKEY_CURRENT_USER, &format!(r"{}\{USER_KEY}", self.0))
                .unwrap()
                .write(PATH, kind, bytes)
                .unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Registry::RegDeleteTreeW;
            // SAFETY: terminated path to the scratch key only.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) };
        }
    }

    #[test]
    fn value_types_and_long_unicode_values_round_trip() {
        let scratch = Scratch::new();
        let folder = r"C:\Users\Zoë\AppData\Local\Programs\asciimural 日本";
        let cli = WindowsCli::new(folder);
        let long = format!(r"%USERPROFILE%\bin;;{};", "é".repeat(20_000));
        for (kind, expand) in [(REG_EXPAND_SZ, true), (REG_SZ, false)] {
            scratch.raw(kind, &string_bytes(&long));
            let mut registry = scratch.registry();
            assert_eq!(
                registry.user_path().unwrap(),
                UserPath::Text {
                    expand,
                    text: long.clone()
                }
            );
            cli.set(&mut registry, true).unwrap();
            assert!(cli.state(&registry).unwrap().owned());
            cli.set(&mut registry, false).unwrap();
            assert_eq!(
                registry.user_path().unwrap(),
                UserPath::Text {
                    expand,
                    text: long.clone()
                }
            );
            assert_eq!(registry.owned().unwrap(), None);
        }
    }

    #[test]
    fn missing_and_unusual_values_are_read_without_creating_anything() {
        let scratch = Scratch::new();
        let mut registry = scratch.registry();
        assert_eq!(registry.user_path().unwrap(), UserPath::Missing);
        assert!(
            Key::open(HKEY_CURRENT_USER, &scratch.0, KEY_QUERY_VALUE)
                .unwrap()
                .is_none()
        );
        let cli = WindowsCli::new(r"C:\Programs\asciimural");
        cli.set(&mut registry, true).unwrap();
        cli.set(&mut registry, false).unwrap();
        assert_eq!(registry.user_path().unwrap(), UserPath::Missing);
        scratch.raw(REG_DWORD, &[1, 0, 0, 0]);
        assert_eq!(registry.user_path().unwrap(), UserPath::Unusual);
        assert!(cli.set(&mut registry, true).is_err());
    }
}
