//! Background threads that wake the daemon: the config file changing, and
//! the computer switching between battery and mains power.

use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use asciimural_platform::{Waker, power};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::{Msg, control::Work};

/// Editors save in several steps; changes this close together reload once.
const SETTLE: Duration = Duration::from_millis(150);
/// How often the power source is checked.
const POWER_EVERY: Duration = Duration::from_secs(10);

/// Watches the folder holding `path` (editors often replace the file, which
/// a watch on the file itself would miss). Keep the returned watcher alive.
pub fn config(path: &Path, tx: Sender<Work>) -> notify::Result<RecommendedWatcher> {
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let name = path.file_name().map(|n| n.to_os_string());
    let (events_tx, events) = mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher = notify::recommended_watcher(events_tx)?;
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;
    thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            let concerns = |e: &notify::Result<notify::Event>| match e {
                Ok(e) => {
                    !matches!(e.kind, EventKind::Access(_))
                        && e.paths.iter().any(|p| p.file_name() == name.as_deref())
                }
                Err(_) => false,
            };
            while let Ok(event) = events.recv() {
                if !concerns(&event) {
                    continue;
                }
                let mut deadline = Instant::now() + SETTLE;
                while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                    match events.recv_timeout(remaining) {
                        Ok(event) if concerns(&event) => deadline = Instant::now() + SETTLE,
                        Ok(_) => (),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                if tx.send(Work::Reload).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| notify::Error::generic(&e.to_string()))?;
    Ok(watcher)
}

/// Checks the power source every few seconds and reports changes.
pub fn power(mut last: bool, tx: Sender<Msg>, waker: Waker) -> Sender<()> {
    let (stop, closed) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("power-watch".into())
        .spawn(move || {
            while closed.recv_timeout(POWER_EVERY) == Err(mpsc::RecvTimeoutError::Timeout) {
                let now = power::on_battery();
                if now != last {
                    last = now;
                    if tx.send(Msg::Battery(now)).is_err() {
                        break;
                    }
                    waker.wake();
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("can't watch the power source: {e}");
    }
    stop
}
