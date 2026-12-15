//! Endpoint discovery and the platform-specific access checks.

use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use interprocess::local_socket::{ListenerOptions, tokio::prelude::*};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[cfg(unix)]
#[path = "endpoint/unix.rs"]
mod os;
#[cfg(windows)]
#[path = "endpoint/windows.rs"]
mod os;

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const APP_QUIT: &str = "app.quit";
const APP_PROCESS: &str = "app.pid";
const APP_ACTIVATE: &str = "app.activate";
type LocalStream = interprocess::local_socket::tokio::Stream;

pub struct Stream(LocalStream);

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(windows)]
impl Drop for Stream {
    fn drop(&mut self) {
        use interprocess::local_socket::tokio::Stream::NamedPipe;
        let NamedPipe(pipe) = &self.0;
        // Never keep a pipe instance alive indefinitely for a slow or dead
        // peer. The server keeps terminal replies open for a bounded grace period.
        pipe.inner().assume_flushed();
    }
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    directory: PathBuf,
}

pub(crate) fn for_profile(
    data: Option<&Path>,
    override_dir: Option<PathBuf>,
) -> io::Result<Endpoint> {
    let directory = match (data, override_dir) {
        (None, None) => os::default_directory()?,
        (None, Some(dir)) => dir,
        (Some(data), None) => portable_sibling(&os::portable_runtime_base()?, data),
        (Some(data), Some(dir)) => {
            // A shared scratch override must not connect portable copies to
            // each other or to an installed profile.
            let base = Endpoint::in_directory(dir)?;
            portable_sibling(&base.directory, data)
        }
    };
    Endpoint::in_directory(directory)
}

/// Keep Unix socket paths short even when the executable's path is long.
fn portable_sibling(base: &Path, data: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for path in [base, data] {
        let bytes = path.as_os_str().as_encoded_bytes();
        hash.update(bytes.len().to_le_bytes());
        hash.update(bytes);
    }
    let digest = hash.finalize();
    let mut name = String::from("am-p-");
    for byte in &digest[..16] {
        use std::fmt::Write;
        write!(&mut name, "{byte:02x}").expect("writing to a String");
    }
    os::portable_directory(base, &name)
}

impl Endpoint {
    pub fn in_directory(directory: PathBuf) -> io::Result<Self> {
        if !directory.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "IPC runtime directory must be absolute",
            ));
        }
        Ok(Self { directory })
    }

    /// Reserves the app window independently of the daemon. Returns `None`
    /// if another app already holds the reservation.
    pub fn try_lock_app(&self) -> io::Result<Option<AppLock>> {
        let file = os::open_lock_file(&self.directory, "app.lock")?;
        match file.try_lock() {
            Ok(()) => {
                // A second launch must not clear Quit for the running window.
                // Anything but a file isn't a marker, so leave it alone.
                let marker = self.directory.join(APP_QUIT);
                if marker.is_file() {
                    match std::fs::remove_file(&marker) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(Some(AppLock {
                    _file: file,
                    directory: self.directory.clone(),
                    published: std::cell::Cell::new(None),
                }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// The process holding the app lock, as it published itself. A record
    /// can outlive a killed app: check the start time before trusting the
    /// PID, because the OS reuses PIDs.
    pub fn app_identity(&self) -> io::Result<Option<AppIdentity>> {
        match std::fs::read_to_string(self.directory.join(APP_PROCESS)) {
            Ok(text) => Ok(AppIdentity::parse(&text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Native file watchers use this private directory for app signals.
    pub fn app_signals_directory(&self) -> &Path {
        &self.directory
    }

    /// Queue a profile-local activation, even while the manager creates its
    /// window. An empty token still requests restore/focus on Windows/macOS/X11.
    pub fn signal_app_activation(&self, token: &str) -> io::Result<()> {
        use std::io::{Seek, Write};
        if token.len() > 4096 || token.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid activation token",
            ));
        }
        let mut file = os::open_lock_file(&self.directory, APP_ACTIVATE)?;
        file.lock()?;
        file.rewind()?;
        file.set_len(0)?;
        file.write_all(b"1")?;
        file.write_all(token.as_bytes())
    }

    /// Consume coalesced launcher requests. The app lock holder calls this;
    /// consuming the request never contacts the daemon.
    pub fn take_app_activation(&self) -> io::Result<Option<String>> {
        use std::io::{Read, Seek};
        let mut file = os::open_lock_file(&self.directory, APP_ACTIVATE)?;
        file.lock()?;
        if file.metadata()?.len() == 0 {
            return Ok(None);
        }
        file.rewind()?;
        let mut text = String::new();
        (&mut file).take(4098).read_to_string(&mut text)?;
        file.set_len(0)?;
        if text.len() > 4097 || !text.starts_with('1') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid activation request",
            ));
        }
        Ok(Some(text[1..].to_owned()))
    }

    /// Leave the tray's terminal event for an app between subscriptions.
    /// The next window clears it when it takes the app lock.
    pub fn signal_app_quit(&self) -> io::Result<()> {
        os::open_lock_file(&self.directory, APP_QUIT).map(drop)
    }

    /// Check after each subscription attempt, even if a new daemon answered.
    pub fn app_quit_requested(&self) -> bool {
        #[cfg(unix)]
        if os::private_directory(&self.directory).is_err() {
            return false;
        }
        self.directory.join(APP_QUIT).is_file()
    }

    /// Binds the endpoint and holds exclusive ownership until the listener drops.
    /// Call from a Tokio runtime with I/O and time enabled.
    pub async fn bind(&self) -> io::Result<Listener> {
        os::bind(self).await
    }

    /// Opens a raw connection. Most callers should use [`crate::Client`].
    pub async fn connect(&self) -> io::Result<Stream> {
        os::connect(self).await.map(Stream)
    }
}

/// Keep this guard alive until the app exits. The file stays in place, but the
/// OS releases its lock when the handle closes, even if the app is killed.
pub struct AppLock {
    _file: File,
    directory: PathBuf,
    published: std::cell::Cell<Option<AppIdentity>>,
}

impl AppLock {
    /// Tells `asciimural resources` which process is the app, so it never
    /// has to scan other processes' command lines. Removed on drop.
    pub fn publish(&self, identity: AppIdentity) -> io::Result<()> {
        let staged = self.directory.join("app.pid.new");
        std::fs::write(&staged, identity.to_string())?;
        std::fs::rename(&staged, self.directory.join(APP_PROCESS))?;
        self.published.set(Some(identity));
        Ok(())
    }
}

impl Drop for AppLock {
    fn drop(&mut self) {
        let Some(mine) = self.published.get() else {
            return;
        };
        let path = self.directory.join(APP_PROCESS);
        // Only this lock's holder writes the record, but stay conservative.
        let current = std::fs::read_to_string(&path).ok();
        if current.as_deref().and_then(AppIdentity::parse) == Some(mine) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A process and its OS start time (opaque, from
/// `asciimural_platform::process::Process::started`), when known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppIdentity {
    pub pid: u32,
    pub started: Option<u64>,
}

impl AppIdentity {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split_whitespace();
        let pid = parts.next()?.parse().ok()?;
        let started = match parts.next()? {
            "-" => None,
            n => Some(n.parse().ok()?),
        };
        parts.next().is_none().then_some(Self { pid, started })
    }
}

impl std::fmt::Display for AppIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.started {
            Some(started) => writeln!(f, "{} {started}", self.pid),
            None => writeln!(f, "{} -", self.pid),
        }
    }
}

pub struct Listener {
    inner: interprocess::local_socket::tokio::Listener,
    // The listener must drop (and reclaim its socket) before releasing the lock.
    #[cfg(unix)]
    _lock: std::fs::File,
}

impl Listener {
    pub async fn accept(&self) -> io::Result<Stream> {
        loop {
            let stream = self.inner.accept().await?;
            if os::authorize(&stream).is_ok() {
                return Ok(Stream(stream));
            }
        }
    }
}

fn denied(detail: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, detail)
}

fn occupied() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrInUse,
        "an asciimural daemon already owns this endpoint",
    )
}
