use std::fs::{self, DirBuilder, OpenOptions, TryLockError};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use interprocess::local_socket::{ConnectOptions, GenericFilePath, ToFsName};

use super::*;

pub(super) use default_directory as portable_runtime_base;

fn uid() -> u32 {
    // SAFETY: geteuid has no arguments or preconditions.
    unsafe { libc::geteuid() }
}

pub(super) fn default_directory() -> io::Result<PathBuf> {
    if let Some(base) = directories::BaseDirs::new()
        && let Some(runtime) = base.runtime_dir()
    {
        return Ok(runtime.join("asciimural"));
    }
    Ok(PathBuf::from(format!("/tmp/asciimural-{}", uid())))
}

pub(super) fn portable_directory(base: &Path, name: &str) -> PathBuf {
    // SAFETY: sockaddr_un contains only integer fields. Read the platform's
    // path capacity (macOS has a shorter one than Linux).
    const CAPACITY: usize = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }
        .sun_path
        .len();
    let candidate = base.with_file_name(name);
    if candidate
        .join("ipc.sock")
        .as_os_str()
        .as_encoded_bytes()
        .len()
        < CAPACITY
    {
        candidate
    } else {
        // Preserve the override in the hash; only shorten the on-disk path.
        Path::new("/tmp").join(format!("{name}-{}", uid()))
    }
}

pub(super) fn private_directory(path: &Path) -> io::Result<()> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_dir() || info.uid() != uid() || info.mode() & 0o077 != 0 {
        return Err(denied(&format!(
            "{} must be a private directory owned by this user (mode 0700)",
            path.display()
        )));
    }
    Ok(())
}

fn socket(path: &Path) -> io::Result<()> {
    let info = fs::symlink_metadata(path)?;
    if !info.file_type().is_socket() || info.uid() != uid() {
        return Err(denied(&format!(
            "{} is not a socket owned by this user",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn open_lock_file(dir: &Path, name: &str) -> io::Result<fs::File> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    private_directory(dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(name))?;
    if !lock.metadata()?.is_file() {
        return Err(denied("IPC lock is not a regular file"));
    }
    Ok(lock)
}

pub(super) async fn bind(endpoint: &Endpoint) -> io::Result<Listener> {
    let dir = &endpoint.directory;
    let lock = open_lock_file(dir, "daemon.lock")?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(TryLockError::WouldBlock) => return Err(occupied()),
        Err(TryLockError::Error(e)) => return Err(e),
    }

    let path = dir.join("ipc.sock");
    match socket(&path) {
        Ok(()) => match tokio::time::timeout(CONNECT_TIMEOUT, connect(endpoint)).await {
            Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(&path)?,
            // Do not reclaim an endpoint with a live listener, even if it is
            // busy or does not speak our protocol.
            _ => return Err(occupied()),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let inner = ListenerOptions::new()
        .name(path.to_fs_name::<GenericFilePath>()?)
        .create_tokio()?;
    Ok(Listener { inner, _lock: lock })
}

pub(super) async fn connect(endpoint: &Endpoint) -> io::Result<LocalStream> {
    private_directory(&endpoint.directory)?;
    let path = endpoint.directory.join("ipc.sock");
    socket(&path)?;
    let stream = ConnectOptions::new()
        .name(path.to_fs_name::<GenericFilePath>()?)
        .connect_tokio()
        .await?;
    authorize(&stream)?;
    Ok(stream)
}

pub(super) fn authorize(stream: &LocalStream) -> io::Result<()> {
    if stream.peer_creds()?.euid() != Some(uid()) {
        return Err(denied("IPC peer is not this user"));
    }
    Ok(())
}
