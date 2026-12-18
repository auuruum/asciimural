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
