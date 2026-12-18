//! Disk-backed settings and library. Used on the control thread, not by
//! the compositor. Hand edits and IPC changes use the same config parser.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use asciimural_core::asc::MAX_FILE_BYTES;
use asciimural_core::config::GpuPreference;
use asciimural_core::{Config, Wallpaper, builtin};
use asciimural_ipc::{ErrorCode, Failure, LibraryEntry};
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

pub(crate) const MAX_SETTINGS: usize = 128 * 1024;
pub(crate) const MAX_LIBRARY_ENTRIES: usize = 512;

pub(crate) struct Settings {
    pub path: PathBuf,
    pub config: Config,
    pub text: String,
    pub disk_error: Option<String>,
    own_write: Option<SystemTime>,
}

impl Settings {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        if !path.try_exists()? {
            fs::create_dir_all(parent(&path))?;
            match OpenOptions::new().create_new(true).write(true).open(&path) {
                Ok(mut file) => file.write_all(Config::STARTER.as_bytes())?,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
        }
        let path = path.canonicalize()?;
        let mut settings = Self {
            path,
            config: Config::default(),
            text: Config::STARTER.into(),
            disk_error: None,
            own_write: None,
        };
        settings.reload();
        Ok(settings)
    }

    /// Returns true if this event needs to be applied or reported. Our own
    /// atomic rename has already been applied; a later hand save of unchanged
    /// text still reloads wallpaper files.
    pub fn reload(&mut self) -> bool {
        let previous_write = self.own_write.take();
        let read = read_disk(&self.path, MAX_SETTINGS);
        if previous_write.is_some()
            && read.as_ref().is_ok_and(|text| text == &self.text)
            && modified(&self.path) == previous_write
        {
            return false;
        }
        match read.and_then(|text| parse(&self.path, &text).map(|config| (text, config))) {
            Ok((text, config)) => {
                self.text = text;
                self.config = config;
                self.disk_error = None;
            }
            Err(e) => {
                log::error!("{e}; keeping the last good settings");
                self.disk_error = Some(e);
            }
        }
        true
    }

    pub fn editable(&self) -> Result<String, Failure> {
        let text = read_disk(&self.path, MAX_SETTINGS).map_err(conflict)?;
        Config::parse(&text).map_err(|e| conflict(format!("{}: {e}", self.path.display())))?;
        Ok(text)
    }

    pub fn save(&mut self, before: &str, text: String) -> Result<(), Failure> {
        let config =
            parse(&self.path, &text).map_err(|e| Failure::new(ErrorCode::InvalidSettings, e))?;
        let write = || -> io::Result<tempfile::NamedTempFile> {
            let mut file = tempfile::NamedTempFile::new_in(parent(&self.path))?;
            file.write_all(text.as_bytes())?;
            file.as_file().sync_all()?;
            Ok(file)
        };
        let io_error = |e| Failure::new(ErrorCode::Io, format!("{}: {e}", self.path.display()));
        let file = write().map_err(io_error)?;
        if self.editable()? != before {
            return Err(conflict("the file changed before it could be saved"));
        }
        file.persist(&self.path).map_err(|e| io_error(e.error))?;
        self.own_write = modified(&self.path);
        self.config = config;
        self.text = text;
        self.disk_error = None;
        Ok(())
    }
}

pub(crate) fn conflict(detail: impl std::fmt::Display) -> Failure {
    Failure::new(
        ErrorCode::SettingsConflict,
        format!("settings changed or are unreadable: {detail}; review config.toml and try again"),
    )
}

fn parse(path: &Path, text: &str) -> Result<Config, String> {
    if text.len() > MAX_SETTINGS {
        return Err(format!(
            "{}: settings exceed {MAX_SETTINGS} bytes",
            path.display()
        ));
    }
    let parsed = Config::parse(text).map_err(|e| format!("{}: {e}", path.display()))?;
    for w in &parsed.warnings {
        log::warn!("{}: {w}", path.display());
    }
    Ok(parsed.config)
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

pub(crate) fn read_disk(path: &Path, limit: usize) -> Result<String, String> {
    let err = |e: io::Error| format!("{}: {e}", path.display());
    if !path.metadata().map_err(err)?.is_file() {
        return Err(format!("{}: expected a regular file", path.display()));
    }
    let mut text = String::new();
    File::open(path)
        .map_err(err)?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)
        .map_err(err)?;
    if text.len() > limit {
        return Err(format!("{}: file exceeds {limit} bytes", path.display()));
    }
    Ok(text)
}

/// Patch only the wallpaper keys, preserving comments and newer settings
/// elsewhere in the document (including inline or dotted screen tables).
pub fn set_wallpaper(
    text: &str,
    spec: &str,
    screen: Option<&str>,
    connected: impl Fn(&str) -> bool,
) -> Result<String, Failure> {
    let mut doc: DocumentMut = text.parse().map_err(conflict)?;
    let screens = table(doc.as_table_mut(), "screens")?;
    if screen.is_none() {
        for (name, entry) in screens.iter_mut() {
            // A Windows output can be absent while undocked or mirrored.
            // Keep its assignment even in a config shared with another OS.
            let output = name
                .get()
                .strip_prefix("W-")
                .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()));
            if name.get() != "default"
                && (!output || connected(name.get()))
                && let Some(entry) = entry.as_table_like_mut()
            {
                entry.remove("wallpaper");
            }
        }
    }
    let target = table(screens, screen.unwrap_or("default"))?;
    let mut value = Value::from(spec);
    if let Some(old) = target.get("wallpaper").and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    target.insert("wallpaper", Item::Value(value));
    Ok(doc.to_string())
}

fn table<'a>(parent: &'a mut dyn TableLike, key: &str) -> Result<&'a mut dyn TableLike, Failure> {
    parent
        .entry(key)
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| conflict(format!("{key} must be a table")))
}

/// The GPU setting in the file `config`, for commands that work without the
/// daemon. Like there, a missing or broken file means the default.
pub fn saved_gpu(config: &Path) -> GpuPreference {
    match read_disk(config, MAX_SETTINGS) {
        Ok(text) => match parse(config, &text) {
            Ok(config) => config.gpu,
            Err(e) => {
                log::warn!("{e}; using any GPU");
                GpuPreference::Auto
            }
        },
        Err(_) => GpuPreference::Auto,
    }
}

/// Loads a `wallpaper` setting: a built-in name or an `.asc` path.
pub fn load_wallpaper(spec: &str) -> Result<Wallpaper, String> {
    load_source(spec).map(|s| s.wallpaper)
}

/// A wallpaper as loaded, with the file text it came from.
pub struct Source {
    pub wallpaper: Wallpaper,
    /// The file's text; `None` for a built-in.
    pub text: Option<Arc<str>>,
}

impl Source {
    /// The [`revision`] of the file text; `None` for a built-in.
    pub fn revision(&self) -> Option<String> {
        self.text.as_deref().map(revision)
    }
}

/// Like [`load_wallpaper`], keeping the file text.
pub fn load_source(spec: &str) -> Result<Source, String> {
    match wallpaper_path(spec)? {
        Some(path) => {
            let (wallpaper, text) = read_wallpaper(&path)?;
            Ok(Source {
                wallpaper,
                text: Some(text.into()),
            })
        }
        None => builtin::get(spec)
            .map(|wallpaper| Source {
                wallpaper,
                text: None,
            })
            .ok_or_else(|| {
                format!(
                    "no wallpaper called {spec:?}; use `asciimural list` or give an .asc file path"
                )
            }),
    }
}

/// Names one version of a wallpaper file's text (64-bit FNV-1a, in hex):
/// stable across builds, so a client can tell the daemon which version it
/// checked.
pub fn revision(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The file a `wallpaper` setting names, with `~/` expanded; `None` for a
/// built-in.
pub fn wallpaper_path(spec: &str) -> Result<Option<PathBuf>, String> {
    if !looks_like_path(spec) {
        return Ok(None);
    }
    Ok(Some(match spec.strip_prefix("~/") {
        Some(rest) => directories::BaseDirs::new()
            .ok_or("can't find the home directory")?
            .home_dir()
            .join(rest),
        None => PathBuf::from(spec),
    }))
}

/// Whether two `wallpaper` settings name the same built-in or file path.
pub(crate) fn same_wallpaper(a: &str, b: &str) -> bool {
    let path = |spec| wallpaper_path(spec).ok().flatten();
    a == b || path(a).is_some_and(|a| path(b) == Some(a))
}

/// The text of the file `spec` names, as it is on disk now.
pub(crate) fn wallpaper_text(spec: &str) -> Option<String> {
    read_disk(&wallpaper_path(spec).ok()??, MAX_FILE_BYTES).ok()
}

pub(crate) fn looks_like_path(spec: &str) -> bool {
    spec.contains(['/', '\\'])
        || Path::new(spec)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("asc"))
}

pub(crate) fn read_wallpaper(path: &Path) -> Result<(Wallpaper, String), String> {
    let text = read_disk(path, MAX_FILE_BYTES)?;
    let parsed = Wallpaper::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    for w in &parsed.warnings {
        log::warn!("{}: {w}", path.display());
    }
    Ok((parsed.wallpaper, text))
}

/// Sorted, bounded scan shared by listing and import.
pub(crate) fn library_paths(dir: &Path) -> Result<Vec<PathBuf>, Failure> {
    let io_error = |e| {
        Failure::new(
            ErrorCode::Io,
            format!("wallpaper library {}: {e}", dir.display()),
        )
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_error(e)),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(io_error)?.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("asc"))
            && path.is_file()
        {
            paths.push(path);
            if paths.len() > MAX_LIBRARY_ENTRIES {
                return Err(Failure::new(
                    ErrorCode::Io,
                    format!("wallpaper library has more than {MAX_LIBRARY_ENTRIES} .asc files"),
                ));
            }
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

/// The built-ins followed by the valid `.asc` files in `dir`.
pub fn library(dir: &Path) -> Result<Vec<LibraryEntry>, Failure> {
    let mut wallpapers: Vec<_> = builtin::names()
        .map(|name| LibraryEntry {
            name: name.into(),
            wallpaper: name.into(),
            builtin: true,
        })
        .collect();
    let paths = library_paths(dir)?;
    for path in paths {
        let Some(spec) = path.to_str() else {
            log::warn!("{}: skipping non-UTF-8 library path", path.display());
            continue;
        };
        match read_wallpaper(&path) {
            Ok((w, _)) => wallpapers.push(LibraryEntry {
                name: w.meta.name,
                wallpaper: spec.into(),
                builtin: false,
            }),
            Err(e) => log::warn!("skipping invalid library wallpaper: {e}"),
        }
    }
    Ok(wallpapers)
}

pub fn resolve(spec: String, dir: &Path) -> Result<String, Failure> {
    if builtin::names().any(|name| name == spec) {
        return Ok(spec);
    }
    if looks_like_path(&spec) {
        if spec.starts_with("~/") || Path::new(&spec).is_absolute() {
            return Ok(spec);
        }
        return Err(Failure::new(
            ErrorCode::InvalidWallpaper,
            "IPC file selections must be absolute paths or start with ~/",
        ));
    }
    let list = library(dir)?;
    let mut matching = list.into_iter().filter(|w| !w.builtin && w.name == spec);
    match (matching.next(), matching.next()) {
        (Some(entry), None) => Ok(entry.wallpaper),
        (Some(_), Some(_)) => Err(Failure::new(
            ErrorCode::InvalidWallpaper,
            format!("more than one wallpaper is named {spec:?}; give its file path"),
        )),
        _ => Err(Failure::new(
            ErrorCode::InvalidWallpaper,
            format!(
                "no wallpaper called {spec:?}; use `asciimural list` or give an .asc file path"
            ),
        )),
    }
}
