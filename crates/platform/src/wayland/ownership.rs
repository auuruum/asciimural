use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;

use wayland_client::Connection;

use crate::Error;

pub(super) fn reserve(conn: &Connection) -> Result<File, Error> {
    let failed = |e| Error::Failed(format!("can't reserve the Wayland desktop: {e}"));
    let compositor = compositor_pid(conn).map_err(failed)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    // A scratch IPC directory or an alternate name for the same compositor
    // must not change who can draw on the desktop.
    let dir = PathBuf::from(format!("/tmp/asciimural-wallpaper-{uid}"));
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(failed(e)),
    }
    let meta = fs::symlink_metadata(&dir).map_err(failed)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(Error::Failed(format!(
            "{} must be a private directory owned by this user (mode 0700)",
            dir.display()
        )));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(format!("{compositor}.lock")))
        .map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(Error::Failed(
            "Wayland desktop lock is not a regular file".into(),
        ));
    }
    // Don't remove the file: another process may already have it open. The
    // close (including a crash) releases the kernel lock.
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::DesktopOwned),
        Err(TryLockError::Error(e)) => Err(failed(e)),
    }
}

#[cfg(target_os = "linux")]
fn compositor_pid(conn: &Connection) -> io::Result<libc::pid_t> {
    use std::mem::{MaybeUninit, size_of};
    use std::os::fd::{AsFd, AsRawFd};

    let mut credentials = MaybeUninit::<libc::ucred>::uninit();
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the live Wayland connection lends the socket FD; both output
    // buffers are writable for the supplied sizes.
    let result = unsafe {
        libc::getsockopt(
            conn.as_fd().as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if size as usize != size_of::<libc::ucred>() {
        return Err(io::Error::other(
            "Wayland peer credentials have an unexpected size",
        ));
    }
    // SAFETY: getsockopt populated the full ucred.
    Ok(unsafe { credentials.assume_init() }.pid)
}

#[cfg(not(target_os = "linux"))]
fn compositor_pid(_: &Connection) -> io::Result<libc::pid_t> {
    // Be conservative on Unix targets without Linux's peer PID API.
    Ok(0)
}
