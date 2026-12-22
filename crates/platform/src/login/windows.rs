//! HKCU adapter. Reads never create keys; mutations affect one owned value.
use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use super::{RunEntry, RunStore, State, WindowsStartup};

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "asciimural";
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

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

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the successfully opened key.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(path: &str, write: bool) -> io::Result<Option<Self>> {
        let mut key = null_mut();
        let path = wide(path);
        // SAFETY: strings are terminated, output points to a live handle slot.
        // Only an explicit write request may create the per-user key.
        let code = unsafe {
            if write {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    path.as_ptr(),
                    0,
                    null(),
                    0,
                    KEY_QUERY_VALUE | KEY_SET_VALUE,
                    null(),
                    &mut key,
                    null_mut(),
                )
            } else {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    path.as_ptr(),
                    0,
                    KEY_QUERY_VALUE,
                    &mut key,
                )
            }
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code)?;
        Ok(Some(Self(key)))
    }
}

struct Registry;

/// Bound reads even when a foreign process stores a malformed or huge value.
fn read(path: &str) -> io::Result<Option<(u32, Vec<u8>)>> {
    let Some(key) = Key::open(path, false)? else {
        return Ok(None);
    };
    let mut buffer = [0u8; 1024];
    let mut size = buffer.len() as u32;
    let mut kind = 0;
    // SAFETY: the writable buffer is exactly size bytes; type/size outputs are
    // valid. RegQueryValueExW does not promise a terminated string: decode below.
    let code = unsafe {
        RegQueryValueExW(
            key.0,
            wide(RUN_VALUE).as_ptr(),
            null(),
            &mut kind,
            buffer.as_mut_ptr(),
            &mut size,
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if code == ERROR_MORE_DATA {
        return Ok(Some((0, Vec::new())));
    }
    check(code)?;
    Ok(Some((kind, buffer[..size as usize].to_vec())))
}

impl RunStore for Registry {
    fn read(&self) -> io::Result<Option<RunEntry>> {
        let Some((kind, bytes)) = read(RUN_KEY)? else {
            return Ok(None);
        };
        if kind != REG_SZ || bytes.len() < 2 || bytes.len() % 2 != 0 {
            return Ok(Some(RunEntry::Other));
        }
        let mut units: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if units.pop() != Some(0) || units.contains(&0) {
            return Ok(Some(RunEntry::Other));
        }
        Ok(Some(match String::from_utf16(&units) {
            Ok(command) => RunEntry::Command(command),
            Err(_) => RunEntry::Other,
        }))
    }

    fn write(&mut self, command: &str) -> io::Result<()> {
        let key =
            Key::open(RUN_KEY, true)?.ok_or_else(|| io::Error::other("Run key is unavailable"))?;
        let value = wide(command);
        // SAFETY: value includes its UTF-16 terminator and byte count; key is
        // open for writes. No other value or key is modified.
        check(unsafe {
            RegSetValueExW(
                key.0,
                wide(RUN_VALUE).as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        })
    }

    fn remove(&mut self) -> io::Result<()> {
        // Open, do not create, for removal. Keep an absent key absent.
        let mut key = null_mut();
        // SAFETY: key output is valid; path and name are terminated.
        let code = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        check(code)?;
        let key = Key(key);
        // SAFETY: this handle is open for writes; only our value is removed.
        let code = unsafe { RegDeleteValueW(key.0, wide(RUN_VALUE).as_ptr()) };
        if code == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            check(code)
        }
    }

    fn blocked(&self) -> io::Result<bool> {
        let Some((kind, bytes)) = read(APPROVED_KEY)? else {
            return Ok(false);
        };
        // Explorer's private StartupApproved format: enabled flags 2 and 6,
        // followed by a timestamp. Unknown/malformed data is not approval.
        // Never write this value or bypass a Windows/Task Manager decision.
        Ok(kind != REG_BINARY
            || bytes.len() != 12
            || !matches!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), 2 | 6))
    }
}

/// Serialize cooperating Settings/tray/installer mutations in this session.
/// The OS handle stays on this thread until ReleaseMutex.
struct Mutation(std::os::windows::io::OwnedHandle);
impl Mutation {
    fn lock() -> io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        // SAFETY: default user DACL, non-inheritable handle, terminated name.
        let handle =
            unsafe { CreateMutexW(null(), 0, wide(r"Local\asciimural-login-startup").as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful CreateMutexW returns an owned kernel handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: live mutex handle. Bounded: never stall Settings indefinitely.
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), 1000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            _ => Err(io::Error::other(
                "Login startup is busy or unavailable. Try again.",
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

impl WindowsStartup {
    /// Read actual per-user state without creating keys or changing approval.
    pub fn system_state(&self) -> io::Result<State> {
        self.state(&Registry)
    }

    /// Explicit opt-in/out, serialized with other callers of this integration.
    pub fn set_system(&self, on: bool) -> io::Result<()> {
        if self.portable {
            return self.set(&mut Registry, on);
        }
        let _mutation = Mutation::lock()?;
        self.set(&mut Registry, on)
    }
}
