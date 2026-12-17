//! Background threads that wake the daemon: the config file changing, and
//! the computer switching between battery and mains power.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use asciimural_platform::{Waker, power};
use notify::event::ModifyKind;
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

/// How long after the last write to a wallpaper file it reloads.
const WALLPAPER_SETTLE: Duration = Duration::from_millis(200);

/// What the wallpaper watcher thread matches events against.
#[derive(Default)]
struct Watched {
    /// A path that events name (a configured file, or the target of a
    /// symlinked one) → the configured files it reloads.
    files: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    /// Existing ancestors of folders that couldn't be watched yet: any
    /// change in them retries the watch.
    ancestors: BTreeSet<PathBuf>,
    /// The folders holding `files`.
    dirs: BTreeSet<PathBuf>,
    /// Those that were removed, renamed or replaced: their watch may still
    /// follow the old folder.
    replaced: BTreeSet<PathBuf>,
}

/// Something the watcher thread waits to settle.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Settling {
    File(PathBuf),
    Retry,
}

/// Watches the `.asc` files on screen, so saving one shows the change.
pub struct Wallpapers {
    watcher: RecommendedWatcher,
    /// Folders registered with the watcher.
    watching: BTreeSet<PathBuf>,
    /// Folders wanted but not watched yet (missing, or the watch failed).
    missing: BTreeSet<PathBuf>,
    shared: Arc<Mutex<Watched>>,
}

impl Wallpapers {
    /// Sends [`Work::WallpaperFile`] for each file that changed, once its
    /// own writes settle, and [`Work::RetryWatch`] when a folder that
    /// couldn't be watched may have appeared.
    pub fn start(tx: Sender<Work>) -> notify::Result<Wallpapers> {
        let shared = Arc::new(Mutex::new(Watched::default()));
        let (events_tx, events) = mpsc::channel::<notify::Result<notify::Event>>();
        let watcher = notify::recommended_watcher(events_tx)?;
        let watched = shared.clone();
        thread::Builder::new()
            .name("wallpaper-watch".into())
            .spawn(move || {
                let changed = |e: notify::Result<notify::Event>| -> Vec<Settling> {
                    let Ok(e) = e else { return Vec::new() };
                    if matches!(e.kind, EventKind::Access(_)) {
                        return Vec::new();
                    }
                    let moved = matches!(
                        e.kind,
                        EventKind::Create(_)
                            | EventKind::Remove(_)
                            | EventKind::Modify(ModifyKind::Name(_))
                    );
                    let mut w = watched.lock().unwrap();
                    let mut out = Vec::new();
                    for p in e.paths {
                        if moved && w.dirs.contains(&p) {
                            w.replaced.insert(p.clone());
                            out.push(Settling::Retry);
                        }
                        if let Some(files) = w.files.get(&p) {
                            out.extend(files.iter().cloned().map(Settling::File));
                        }
                        if p.parent().is_some_and(|d| w.ancestors.contains(d)) {
                            out.push(Settling::Retry);
                        }
                    }
                    out
                };
                // Each file settles on its own: a file saved over and over
                // doesn't hold back another one.
                let mut pending: BTreeMap<Settling, Instant> = BTreeMap::new();
                loop {
                    let next = pending.values().min().copied();
                    let event = match next {
                        None => events
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                        Some(due) => {
                            events.recv_timeout(due.saturating_duration_since(Instant::now()))
                        }
                    };
                    match event {
                        Ok(event) => {
                            let now = Instant::now();
                            for what in changed(event) {
                                pending.insert(what, now + WALLPAPER_SETTLE);
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    let now = Instant::now();
                    let due: Vec<Settling> = pending
                        .iter()
                        .filter(|&(_, &at)| at <= now)
                        .map(|(what, _)| what.clone())
                        .collect();
                    for what in due {
                        pending.remove(&what);
                        let work = match what {
                            Settling::File(path) => Work::WallpaperFile(path),
                            Settling::Retry => Work::RetryWatch,
                        };
                        if tx.send(work).is_err() {
                            return;
                        }
                    }
                }
            })
            .map_err(|e| notify::Error::generic(&e.to_string()))?;
        Ok(Wallpapers {
            watcher,
            watching: BTreeSet::new(),
            missing: BTreeSet::new(),
            shared,
        })
    }

    /// Watches exactly these files: their folders, since editors replace
    /// files when they save, and for a symlink the folder of its target as
    /// well. Folders that can't be watched yet, or not any more, are
    /// retried when their nearest existing ancestor changes. Returns the
    /// files whose folder became watched only now, after an earlier failure
    /// or because it was replaced: they may have changed unseen.
    pub fn set(&mut self, files: BTreeSet<PathBuf>) -> Vec<PathBuf> {
        let mut names: BTreeMap<PathBuf, BTreeSet<PathBuf>> = BTreeMap::new();
        for file in &files {
            names.entry(file.clone()).or_default().insert(file.clone());
            // A link whose target is missing right now, perhaps in the
            // middle of a save, still says where the target will be.
            let target = std::fs::canonicalize(file).or_else(|_| {
                let target = std::fs::read_link(file)?;
                Ok::<_, std::io::Error>(file.parent().unwrap_or(file).join(target))
            });
            if let Ok(target) = target
                && &target != file
            {
                names.entry(target).or_default().insert(file.clone());
            }
        }
        let dirs: BTreeSet<PathBuf> = names
            .keys()
            .filter_map(|f| f.parent().map(Path::to_path_buf))
            .collect();
        let replaced = std::mem::take(&mut self.shared.lock().unwrap().replaced);
        for dir in replaced {
            if self.watching.remove(&dir) {
                // Already gone with the folder on some systems.
                let _ = self.watcher.unwatch(&dir);
                self.missing.insert(dir);
            }
        }
        let mut missing = BTreeSet::new();
        let mut ancestors = BTreeSet::new();
        let mut recovered = Vec::new();
        let mut wanted = BTreeSet::new();
        for dir in &dirs {
            if self.watching.contains(dir) || self.watch(dir) {
                wanted.insert(dir.clone());
                // Windows doesn't report a watched folder's own renames;
                // the folder above it does.
                if cfg!(windows)
                    && let Some(above) = dir.parent()
                    && (self.watching.contains(above) || self.watch(above))
                {
                    wanted.insert(above.to_path_buf());
                }
                if self.missing.contains(dir) {
                    recovered.extend(
                        names
                            .iter()
                            .filter(|(name, _)| name.parent() == Some(dir))
                            .flat_map(|(_, configured)| configured.iter().cloned()),
                    );
                }
                continue;
            }
            missing.insert(dir.clone());
            if let Some(ancestor) = dir.ancestors().skip(1).find(|a| a.is_dir()) {
                let ancestor = ancestor.to_path_buf();
                if self.watching.contains(&ancestor) || self.watch(&ancestor) {
                    wanted.insert(ancestor.clone());
                    ancestors.insert(ancestor);
                }
            }
        }
        for gone in self.watching.difference(&wanted) {
            let _ = self.watcher.unwatch(gone);
        }
        self.watching = wanted;
        self.missing = missing;
        let mut shared = self.shared.lock().unwrap();
        shared.files = names;
        shared.ancestors = ancestors;
        shared.dirs = dirs;
        recovered.sort();
        recovered.dedup();
        recovered
    }

    fn watch(&mut self, dir: &Path) -> bool {
        match self.watcher.watch(dir, RecursiveMode::NonRecursive) {
            Ok(()) => {
                self.watching.insert(dir.to_path_buf());
                true
            }
            Err(e) => {
                if !self.missing.contains(dir) {
                    log::warn!("can't watch {} for changes yet: {e}", dir.display());
                }
                false
            }
        }
    }
}

/// Checks the power source every few seconds and reports changes.
pub fn power(mut last: bool, tx: Sender<Msg>, waker: Waker) -> Sender<()> {
    let (stop, closed) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("power-watch".into())
        .spawn(move || {
            while closed.recv_timeout(POWER_EVERY) == Err(mpsc::RecvTimeoutError::Timeout) {
                if let Some(now) = power::battery_state()
                    && now != last
                {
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
