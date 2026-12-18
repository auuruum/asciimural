//! Setup stops one executable, not an installed profile (which another
//! build can also use). A session-local, manual-reset event wakes both
//! listeners without broadcasting Quit over IPC or inspecting other processes.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null;
use std::thread;

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};

fn event(name: Option<&str>) -> io::Result<OwnedHandle> {
    let wide = name.map(|s| s.encode_utf16().chain([0]).collect::<Vec<_>>());
    // SAFETY: null (private) or a live, terminated name, default token DACL.
    let handle = unsafe { CreateEventW(null(), 1, 0, wide.as_ref().map_or(null(), Vec::as_ptr)) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful CreateEventW returns an owned kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn stop_event(executable: &Path) -> io::Result<OwnedHandle> {
    let identity = Sha256::digest(executable.as_os_str().as_encoded_bytes());
    event(Some(&format!(r"Local\asciimural-stop-{identity:x}")))
}

fn signal(handle: &OwnedHandle) -> io::Result<()> {
    // SAFETY: the borrowed event handle remains live through SetEvent.
    if unsafe { SetEvent(handle.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Read the same Inno AppId as Setup. The incoming helper must not turn a
/// caller-supplied path into a stop request for some other installed build.
pub fn installed_directory() -> io::Result<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_NOEXPAND, RRF_RT_REG_SZ, RegGetValueW,
    };

    let key = windows_sys::w!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\asciimural.windows.x64_is1"
    );
    let mut buffer = vec![0u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: terminated names, writable buffer, byte count includes room
    // for the terminator. Accept only the unexpanded string written by Inno.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            windows_sys::w!("Inno Setup: App Path"),
            RRF_RT_REG_SZ | RRF_NOEXPAND,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let units = &buffer[..bytes as usize / 2];
    let path = units
        .strip_suffix(&[0])
        .filter(|s| !s.contains(&0))
        .ok_or_else(|| io::Error::other("invalid installation receipt"))?;
    Ok(OsString::from_wide(path).into())
}

/// Pass the canonical executable from the installed profile.
pub fn request_stop(executable: &Path) -> io::Result<()> {
    signal(&stop_event(executable)?)
}

/// Dropping a listener on normal exit cancels only its own wait.
pub struct Listener(OwnedHandle);

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = signal(&self.0);
    }
}

pub fn listen(executable: &Path, stop: impl FnOnce() + Send + 'static) -> io::Result<Listener> {
    let requested = stop_event(executable)?;
    let cancel = event(None)?;
    let cancelled = cancel.try_clone()?;
    thread::Builder::new()
        .name("setup-stop".into())
        .spawn(move || {
            let handles = [requested.as_raw_handle(), cancelled.as_raw_handle()];
            // SAFETY: both owned handles outlive the wait. No polling or timer.
            if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } == WAIT_OBJECT_0
            {
                stop();
            }
        })?;
    Ok(Listener(cancel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn both_roles_stop_but_another_copy_in_the_session_does_not() {
        let root = tempfile::tempdir().unwrap();
        let here = root.path().join("Zoë App/asciimural.exe");
        let other = root.path().join("other/asciimural.exe");
        let (send, receive) = mpsc::channel();
        let watch = |path: &Path, role| {
            let tx = send.clone();
            listen(path, move || {
                let _ = tx.send(role);
            })
            .unwrap()
        };
        let _manager = watch(&here, 1);
        let _daemon = watch(&here, 2);
        let _other = watch(&other, 3);
        request_stop(&here).unwrap();
        let next = || receive.recv_timeout(Duration::from_secs(3)).unwrap();
        let mut roles = [next(), next()];
        roles.sort();
        assert_eq!(roles, [1, 2]);
        request_stop(&other).unwrap();
        assert_eq!(next(), 3);
    }
}
