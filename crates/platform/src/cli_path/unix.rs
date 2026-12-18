//! Linux and macOS: a link named `asciimural` in the user's own bin
//! folder. If no such folder is on PATH, the user's shell also gets a few
//! marked lines that put it there. What was made is recorded in the
//! installed profile, and only what is still exactly as made is removed.

use std::ffi::{CStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Reach, State};

const NAME: &str = "asciimural";
/// The first line of everything added to a shell startup file.
const MARKER: &str =
    "# Added by asciimural so terminals find it. `asciimural path remove` takes it out.";
/// Startup files larger than this aren't ordinary hand-written ones.
const MAX_STARTUP: u64 = 1 << 20;

/// What was made, so that exactly that can be undone.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    version: u32,
    /// The executable that the setup runs.
    target: PathBuf,
    /// The bin folder used.
    dir: PathBuf,
    /// Folders made for it, outermost first.
    made_dirs: Vec<PathBuf>,
    /// Whether `dir/asciimural` was made.
    link: bool,
    shell: Option<Edit>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Edit {
    file: PathBuf,
    /// Exactly the text added.
    text: String,
    made_file: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Intact,
    /// Removed by someone else: no longer ours.
    Missing,
    /// Changed by someone else: left alone.
    Altered,
}

/// What turning it on will do.
struct Plan {
    dir: PathBuf,
    make: Vec<PathBuf>,
    link: bool,
    shell: Option<ShellPlan>,
}

struct ShellPlan {
    file: PathBuf,
    text: String,
    made_file: bool,
    make: Vec<PathBuf>,
}

/// Who has `dir/asciimural`.
enum Name {
    Free,
    ThisCopy,
    Taken,
}

pub struct Unix {
    exe: PathBuf,
    home: PathBuf,
    path: OsString,
    bin_home: Option<PathBuf>,
    config_home: PathBuf,
    zdotdir: Option<PathBuf>,
    shell: Option<String>,
    macos: bool,
    record: PathBuf,
}

impl Unix {
    /// Read the environment of this process and the user's login shell.
    pub fn from_env(exe: &Path, record: PathBuf) -> io::Result<Self> {
        let absolute = |key: &str| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = absolute("HOME").ok_or_else(|| io::Error::other("HOME isn't set"))?;
        Ok(Self {
            exe: exe.canonicalize()?,
            path: std::env::var_os("PATH").unwrap_or_default(),
            bin_home: absolute("XDG_BIN_HOME"),
            config_home: absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            zdotdir: absolute("ZDOTDIR"),
            shell: login_shell(),
            macos: cfg!(target_os = "macos"),
            record,
            home,
        })
    }

    pub fn state(&self) -> io::Result<State> {
        match self.read_record() {
            Ok(Some(record)) => {
                if let Some(state) = self.recorded(&record) {
                    return Ok(state);
                }
            }
            Ok(None) => {}
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                return Ok(State::Changed(format!(
                    "asciimural's record of its changes ({}) is damaged, so it changes nothing. Undo the setup by hand, then delete that file.",
                    self.show(&self.record)
                )));
            }
            Err(e) => return Err(e),
        }
        if self.first_on_path().is_some_and(|p| self.is_exe(&p)) {
            return Ok(State::Present);
        }
        Ok(match self.plan()? {
            Ok(plan) => State::Off(self.describe(&plan)),
            Err(reason) => State::Unavailable(reason),
        })
    }

    /// Turn it on or off. Returns what happened, in one sentence.
    pub fn set(&self, on: bool) -> io::Result<String> {
        let state = self.state()?;
        match (state, on) {
            (State::On(_) | State::Present, true) => Ok(self.state()?.hint()),
            (State::Off(_), true) => self.add(),
            (State::On(_) | State::Stale, false) => {
                let record = self.read_record()?.ok_or_else(|| {
                    io::Error::other("the setup disappeared; nothing was changed")
                })?;
                self.take_back(&record)?;
                remove_if_present(&self.record)?;
                Ok("Removed what asciimural added for terminals.".into())
            }
            (State::Off(_) | State::Present | State::Unavailable(_), false) => {
                // Forget a record whose changes were all undone by hand.
                if let Ok(Some(record)) = self.read_record() {
                    for dir in record.made_dirs.iter().rev() {
                        let _ = fs::remove_dir(dir);
                    }
                    remove_if_present(&self.record)?;
                }
                Ok("Nothing to remove: asciimural hasn't set this up.".into())
            }
            (state, _) => Err(io::Error::other(state.hint())),
        }
    }

    fn add(&self) -> io::Result<String> {
        let plan = match self.plan()? {
            Ok(plan) => plan,
            Err(reason) => return Err(io::Error::other(reason)),
        };
        let mut record = Record {
            version: 1,
            target: self.exe.clone(),
            dir: plan.dir.clone(),
            made_dirs: Vec::new(),
            link: false,
            shell: None,
        };
        if let Err(e) = self.apply(&plan, &mut record) {
            // Undo this attempt only; keep the original error.
            let _ = self.take_back(&record);
            let _ = remove_if_present(&self.record);
            return Err(e);
        }
        Ok(self.state()?.hint())
    }

    /// Each change is noted in `record` as soon as it exists, then saved.
    fn apply(&self, plan: &Plan, record: &mut Record) -> io::Result<()> {
        self.make_dirs(&plan.make, record)?;
        if plan.link {
            symlink(&self.exe, plan.dir.join(NAME))?;
            record.link = true;
            self.save(record)?;
        }
        if let Some(shell) = &plan.shell {
            self.make_dirs(&shell.make, record)?;
            let mut file = if shell.made_file {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o644)
                    .open(&shell.file)?
            } else {
                startup_file(&shell.file).map_err(io::Error::other)?;
                OpenOptions::new().append(true).open(&shell.file)?
            };
            if let Err(e) = file
                .write_all(shell.text.as_bytes())
                .and_then(|()| file.sync_all())
            {
                if shell.made_file {
                    let _ = fs::remove_file(&shell.file);
                }
                return Err(e);
            }
            record.shell = Some(Edit {
                file: shell.file.clone(),
                text: shell.text.clone(),
                made_file: shell.made_file,
            });
            self.save(record)?;
        }
        Ok(())
    }

    fn make_dirs(&self, dirs: &[PathBuf], record: &mut Record) -> io::Result<()> {
        for dir in dirs {
            match fs::DirBuilder::new().mode(0o755).create(dir) {
                Ok(()) => {
                    record.made_dirs.push(dir.clone());
                    self.save(record)?;
                }
                // Someone else made it meanwhile: not ours.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Remove what in `record` is still exactly as made.
    fn take_back(&self, record: &Record) -> io::Result<()> {
        if let Some(edit) = &record.shell
            && edit_item(edit) == Item::Intact
        {
            take_out(edit)?;
        }
        if record.link && link_item(record) == Item::Intact {
            fs::remove_file(record.dir.join(NAME))?;
        }
        for dir in record.made_dirs.iter().rev() {
            // Only empty folders go; anything put there since stays.
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }

    fn read_record(&self) -> io::Result<Option<Record>> {
        let text = match fs::read_to_string(&self.record) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let record: Record = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if record.version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unknown record version",
            ));
        }
        Ok(Some(record))
    }

    fn save(&self, record: &Record) -> io::Result<()> {
        let dir = self
            .record
            .parent()
            .ok_or_else(|| io::Error::other("no folder for the record"))?;
        fs::create_dir_all(dir)?;
        let text = serde_json::to_string_pretty(record).map_err(io::Error::other)?;
        let temp = self.record.with_extension("json.new");
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &self.record)
    }

    /// The state of a record, or `None` when nothing in it is ours anymore.
    fn recorded(&self, record: &Record) -> Option<State> {
        let link = record.link.then(|| link_item(record));
        let shell = record.shell.as_ref().map(edit_item);
        if link == Some(Item::Altered) {
            return Some(State::Changed(format!(
                "{} was replaced after asciimural made it, so it's left alone. Remove it to manage this again.",
                self.show(&record.dir.join(NAME))
            )));
        }
        if let (Some(Item::Altered), Some(edit)) = (shell, &record.shell) {
            return Some(State::Changed(format!(
                "asciimural's lines in {} were changed, so they're left alone. Restore or delete them to manage this again.",
                self.show(&edit.file)
            )));
        }
        if link != Some(Item::Intact) && shell != Some(Item::Intact) {
            return None;
        }
        if record.target != self.exe {
            return Some(if record.target.exists() {
                State::Foreign(self.show(&record.target))
            } else {
                State::Stale
            });
        }
        Some(State::On(match self.first_on_path() {
            Some(p) if self.is_exe(&p) => Reach::Ready,
            Some(p) => Reach::Shadowed(p.display().to_string()),
            None => match (&record.shell, shell) {
                (Some(edit), Some(Item::Intact)) => Reach::NewTerminal(format!(
                    "Added to PATH in {}. Open a new terminal to use it.",
                    self.show(&edit.file)
                )),
                _ => Reach::NewTerminal(format!(
                    "Set up in {}, which isn't on PATH here. Open a new terminal, or add that folder to PATH.",
                    self.show(&record.dir)
                )),
            },
        }))
    }

    /// What turning it on would do, or why it can't be done safely.
    fn plan(&self) -> io::Result<Result<Plan, String>> {
        let mut candidates = Vec::new();
        for dir in [
            self.bin_home.clone(),
            Some(self.home.join(".local/bin")),
            Some(self.home.join("bin")),
        ]
        .into_iter()
        .flatten()
        {
            if !candidates.contains(&dir) {
                candidates.push(dir);
            }
        }
        for dir in &candidates {
            if !self.on_path(dir) || !self.safe_dir(dir) {
                continue;
            }
            return Ok(match self.name(dir) {
                Name::Free => Ok(Plan {
                    dir: dir.clone(),
                    make: Vec::new(),
                    link: true,
                    shell: None,
                }),
                Name::ThisCopy => Err(format!(
                    "{} already runs this copy, but another asciimural comes first on PATH.",
                    self.show(&dir.join(NAME))
                )),
                Name::Taken => Err(self.taken(dir)),
            });
        }
        // No bin folder of the user's is on PATH: use one and add it via the shell.
        let dir = candidates[0].clone();
        let Some(text) = dir.to_str().filter(|s| !s.contains([':', '\n', '\r'])) else {
            return Ok(Err(format!(
                "{} can't be put on PATH: its name isn't plain text or has a colon or line break.",
                self.show(&dir)
            )));
        };
        let make = missing(&dir);
        if make.is_empty() && !self.safe_dir(&dir) {
            return Ok(Err(format!(
                "{} isn't a folder only you can change, so asciimural won't use it.",
                self.show(&dir)
            )));
        }
        let link = match self.name(&dir) {
            Name::Free => true,
            Name::ThisCopy => false,
            Name::Taken => return Ok(Err(self.taken(&dir))),
        };
        let shell = match self.shell_plan(text) {
            Ok(shell) => shell,
            Err(reason) => return Ok(Err(reason)),
        };
        Ok(Ok(Plan {
            dir,
            make,
            link,
            shell: Some(shell),
        }))
    }

    fn shell_plan(&self, dir: &str) -> Result<ShellPlan, String> {
        let shown = self.show(Path::new(dir));
        let shell = self.shell.as_deref().ok_or_else(|| {
            format!(
                "Can't tell which shell you use. Add {shown} to PATH in its startup file yourself."
            )
        })?;
        if shell == "fish" {
            let file = self.config_home.join("fish/conf.d/asciimural.fish");
            if fs::symlink_metadata(&file).is_ok() {
                return Err(format!(
                    "{} already exists and asciimural didn't make it.",
                    self.show(&file)
                ));
            }
            let quoted = fish_quote(dir);
            return Ok(ShellPlan {
                make: missing(file.parent().expect("conf.d")),
                text: format!(
                    "{MARKER}\nif not contains -- {quoted} $PATH\n    set -gx PATH $PATH {quoted}\nend\n"
                ),
                made_file: true,
                file,
            });
        }
        let file = match shell {
            "zsh" => self.zdotdir.as_ref().unwrap_or(&self.home).join(".zshenv"),
            "bash" if self.macos => {
                let file = self.home.join(".bash_profile");
                // A new .bash_profile would stop login bash reading these.
                for other in [".bash_login", ".profile"] {
                    if fs::symlink_metadata(&file).is_err()
                        && fs::symlink_metadata(self.home.join(other)).is_ok()
                    {
                        return Err(format!(
                            "Making ~/.bash_profile would stop bash reading ~/{other}. Add {shown} to PATH there yourself."
                        ));
                    }
                }
                file
            }
            "bash" => self.home.join(".bashrc"),
            other => {
                return Err(format!(
                    "asciimural can't set up {other} by itself. Add {shown} to PATH in its startup file yourself."
                ));
            }
        };
        let quoted = sh_quote(dir);
        let line = format!(
            "case \":${{PATH}}:\" in *:{quoted}:*) ;; *) export PATH=\"${{PATH:+${{PATH}}:}}\"{quoted} ;; esac"
        );
        let (made_file, separator) = match startup_file(&file) {
            Ok(None) => {
                if !file.parent().is_some_and(Path::is_dir) {
                    return Err(format!("{} has no folder to go in.", self.show(&file)));
                }
                (true, "")
            }
            Ok(Some(text)) if text.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()) => {
                return Err(format!(
                    "{} already has asciimural lines it has no record of. Remove them first.",
                    self.show(&file)
                ));
            }
            Ok(Some(text)) if text.is_empty() => (false, ""),
            Ok(Some(text)) if text.ends_with(b"\n") => (false, "\n"),
            Ok(Some(_)) => (false, "\n\n"),
            Err(reason) => {
                return Err(format!(
                    "{} {reason}, so asciimural won't edit it. Add {shown} to PATH there yourself.",
                    self.show(&file)
                ));
            }
        };
        Ok(ShellPlan {
            file,
            text: format!("{separator}{MARKER}\n{line}\n"),
            made_file,
            make: Vec::new(),
        })
    }

    fn describe(&self, plan: &Plan) -> String {
        let dir = self.show(&plan.dir);
        match (&plan.shell, plan.link) {
            (None, _) => format!(
                "Turning this on adds a link named asciimural to {dir}, which is on your PATH."
            ),
            (Some(shell), true) => format!(
                "Turning this on adds a link named asciimural to {dir} and puts that folder on PATH in {}.",
                self.show(&shell.file)
            ),
            (Some(shell), false) => format!(
                "Turning this on puts {dir}, which already links to this copy, on PATH in {}.",
                self.show(&shell.file)
            ),
        }
    }

    fn taken(&self, dir: &Path) -> String {
        format!(
            "{} already exists and isn't this copy. Remove or rename it first.",
            self.show(&dir.join(NAME))
        )
    }

    fn name(&self, dir: &Path) -> Name {
        let path = dir.join(NAME);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Name::Free,
            _ if self.is_exe(&path) => Name::ThisCopy,
            _ => Name::Taken,
        }
    }

    fn is_exe(&self, path: &Path) -> bool {
        path.canonicalize().is_ok_and(|p| p == self.exe)
    }

    /// The `asciimural` this process would run.
    fn first_on_path(&self) -> Option<PathBuf> {
        std::env::split_paths(&self.path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(NAME))
            .find(|p| {
                fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
    }

    fn on_path(&self, dir: &Path) -> bool {
        let Ok(dir) = dir.canonicalize() else {
            return false;
        };
        std::env::split_paths(&self.path)
            .filter(|p| p.is_absolute())
            .any(|p| p.canonicalize().is_ok_and(|p| p == dir))
    }

    /// A folder of the user's that other users can't write to. Group write
    /// is fine for the user's own primary group (user private groups).
    fn safe_dir(&self, dir: &Path) -> bool {
        // SAFETY: getgid has no preconditions.
        let gid = unsafe { libc::getgid() };
        fs::metadata(dir).is_ok_and(|m| {
            m.is_dir()
                && m.uid() == uid()
                && m.mode() & 0o002 == 0
                && (m.mode() & 0o020 == 0 || m.gid() == gid)
        })
    }

    /// `~/…` for the user's own files.
    fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The folders to make for `dir`, outermost first.
fn missing(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = dir
        .ancestors()
        .take_while(|d| fs::symlink_metadata(d).is_err())
        .map(Path::to_path_buf)
        .collect();
    out.reverse();
    out
}

/// The contents of a startup file safe to edit, `None` if there is none,
/// or why it isn't safe.
fn startup_file(file: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    let meta = match fs::symlink_metadata(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("can't be read"),
        Ok(meta) => meta,
    };
    if meta.file_type().is_symlink() {
        return Err("is a link to another file");
    }
    if !meta.is_file() {
        return Err("isn't a plain file");
    }
    if meta.nlink() > 1 {
        return Err("has other names (hard links)");
    }
    if meta.uid() != uid() {
        return Err("belongs to another user");
    }
    if meta.len() > MAX_STARTUP {
        return Err("is unusually large");
    }
    fs::read(file).map(Some).map_err(|_| "can't be read")
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

fn link_item(record: &Record) -> Item {
    let path = record.dir.join(NAME);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Item::Missing,
        Ok(meta)
            if meta.file_type().is_symlink()
                && fs::read_link(&path).is_ok_and(|t| t == record.target) =>
        {
            Item::Intact
        }
        _ => Item::Altered,
    }
}

fn edit_item(edit: &Edit) -> Item {
    match startup_file(&edit.file) {
        Ok(None) => Item::Missing,
        Ok(Some(text)) => match count(&text, edit.text.as_bytes()) {
            1 => Item::Intact,
            0 if count(&text, MARKER.as_bytes()) == 0 => Item::Missing,
            _ => Item::Altered,
        },
        Err(_) => Item::Altered,
    }
}

/// Remove the one copy of `edit.text`, replacing the file only if nobody
/// changed it meanwhile.
fn take_out(edit: &Edit) -> io::Result<()> {
    let before = startup_file(&edit.file)
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("the startup file disappeared"))?;
    let needle = edit.text.as_bytes();
    let at = before
        .windows(needle.len())
        .position(|w| w == needle)
        .ok_or_else(|| io::Error::other("asciimural's lines disappeared"))?;
    let after = [&before[..at], &before[at + needle.len()..]].concat();
    if edit.made_file && after.is_empty() {
        return fs::remove_file(&edit.file);
    }
    let name = edit
        .file
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?;
    let mut temp_name = OsString::from(".");
    temp_name.push(name);
    temp_name.push(".asciimural-new");
    let temp = edit.file.with_file_name(temp_name);
    let mode = fs::metadata(&edit.file)?.permissions().mode();
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)?;
    let written = file
        .write_all(&after)
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(mode)))
        .and_then(|()| file.sync_all());
    let unchanged = startup_file(&edit.file).is_ok_and(|now| now.as_ref() == Some(&before));
    match written {
        Ok(()) if unchanged => fs::rename(&temp, &edit.file),
        Ok(()) => {
            let _ = fs::remove_file(&temp);
            Err(io::Error::other(
                "the startup file changed while asciimural was editing it; try again",
            ))
        }
        Err(e) => {
            let _ = fs::remove_file(&temp);
            Err(e)
        }
    }
}

/// A single-quoted POSIX shell word.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A single-quoted fish word.
fn fish_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', r"\\").replace('\'', r"\'"))
}

/// The name of the user's login shell, such as `zsh`.
fn login_shell() -> Option<String> {
    let path = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(passwd_shell)?;
    Some(path.file_name()?.to_str()?.to_owned())
}

fn passwd_shell() -> Option<PathBuf> {
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: passwd is plain data that getpwuid_r fills in.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the stated buffer length, and the
    // strings in `entry` point into `buffer`, which outlives their use.
    let code = unsafe {
        libc::getpwuid_r(
            uid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if code != 0 || found.is_null() || entry.pw_shell.is_null() {
        return None;
    }
    // SAFETY: a successful lookup leaves a terminated string in `buffer`.
    let shell = unsafe { CStr::from_ptr(entry.pw_shell) };
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(shell.to_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_path::Reach;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct Home {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        exe: PathBuf,
    }

    fn home() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("root café 日本");
        let home = root.join("home Zoë");
        fs::create_dir_all(&home).unwrap();
        let exe = executable(&root.join("opt it's/asciimural"));
        Home {
            _tmp: tmp,
            root,
            home,
            exe,
        }
    }

    fn executable(path: &Path) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\necho asciimural\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        path.to_path_buf()
    }

    fn dir(path: &Path) -> PathBuf {
        fs::create_dir_all(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        path.to_path_buf()
    }

    fn unix(h: &Home, exe: &Path, on_path: &[&Path], shell: Option<&str>) -> Unix {
        Unix {
            exe: exe.to_path_buf(),
            home: h.home.clone(),
            path: std::env::join_paths(on_path).unwrap(),
            bin_home: None,
            config_home: h.home.join(".config"),
            zdotdir: None,
            shell: shell.map(Into::into),
            macos: false,
            record: h.home.join(".local/share/asciimural/cli-path.json"),
        }
    }

    fn link(h: &Home) -> PathBuf {
        h.home.join(".local/bin/asciimural")
    }

    fn assert_off(u: &Unix) -> String {
        match u.state().unwrap() {
            State::Off(plan) => plan,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_link_in_a_folder_already_on_path_is_added_and_removed() {
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        let plan = assert_off(&u);
        assert!(plan.contains("~/.local/bin"), "{plan}");
        u.set(true).unwrap();
        assert_eq!(fs::read_link(link(&h)).unwrap(), h.exe);
        assert_eq!(u.state().unwrap(), State::On(Reach::Ready));
        u.set(true).unwrap();
        u.set(false).unwrap();
        assert!(fs::symlink_metadata(link(&h)).is_err());
        assert!(bin.is_dir(), "a folder that existed is kept");
        assert!(!h.home.join(".bashrc").exists());
        assert!(!u.record.exists());
        assert_off(&u);
        u.set(false).unwrap();
    }

    #[test]
    fn pre_existing_links_to_this_copy_are_never_claimed() {
        // On PATH already: nothing to do, nothing to remove.
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        symlink(&h.exe, link(&h)).unwrap();
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        assert_eq!(u.state().unwrap(), State::Present);
        u.set(true).unwrap();
        u.set(false).unwrap();
        assert_eq!(fs::read_link(link(&h)).unwrap(), h.exe);
        assert!(!u.record.exists());

        // Not on PATH: only the shell lines are added, and only they are removed.
        let rc = h.home.join(".bashrc");
        fs::write(&rc, "alias ll='ls -l'\n").unwrap();
        let u = unix(&h, &h.exe, &[], Some("bash"));
        let plan = assert_off(&u);
        assert!(
            plan.contains("~/.bashrc") && !plan.contains("adds a link"),
            "{plan}"
        );
        u.set(true).unwrap();
        assert!(fs::read_to_string(&rc).unwrap().contains("asciimural"));
        u.set(false).unwrap();
        assert_eq!(fs::read_to_string(&rc).unwrap(), "alias ll='ls -l'\n");
        assert_eq!(fs::read_link(link(&h)).unwrap(), h.exe);
    }

    #[test]
    fn externally_replaced_links_are_left_alone() {
        let h = home();
        let other = executable(&h.root.join("other/asciimural"));
        let replacements: [fn(&Path, &Path); 2] = [
            |l, other| symlink(other, l).unwrap(),
            |l, _| fs::write(l, "mine").unwrap(),
        ];
        for replace in replacements {
            let bin = dir(&h.home.join(".local/bin"));
            let u = unix(&h, &h.exe, &[&bin], Some("bash"));
            u.set(true).unwrap();
            fs::remove_file(link(&h)).unwrap();
            replace(&link(&h), &other);
            let state = u.state().unwrap();
            assert!(matches!(state, State::Changed(_)), "{state:?}");
            assert!(state.owned() && !state.changeable());
            assert!(u.set(false).is_err());
            assert!(u.set(true).is_err());
            assert!(fs::symlink_metadata(link(&h)).is_ok());
            fs::remove_file(link(&h)).unwrap();
            // Removed by the user: released, so it can be set up again.
            assert_off(&u);
            fs::remove_file(&u.record).ok();
        }
    }

    #[test]
    fn shell_lines_are_appended_and_only_they_are_removed() {
        let h = home();
        let rc = h.home.join(".bashrc");
        let original = "alias ll='ls -l'\n# café 日本";
        fs::write(&rc, original).unwrap();
        let u = unix(&h, &h.exe, &[], Some("bash"));
        let plan = assert_off(&u);
        assert!(
            plan.contains("adds a link") && plan.contains("~/.bashrc"),
            "{plan}"
        );
        u.set(true).unwrap();
        let added = fs::read_to_string(&rc).unwrap();
        assert!(added.starts_with(original) && added.len() > original.len());
        assert_eq!(fs::read_link(link(&h)).unwrap(), h.exe);
        match u.state().unwrap() {
            State::On(Reach::NewTerminal(what)) => assert!(what.contains("~/.bashrc"), "{what}"),
            other => panic!("{other:?}"),
        }
        // The user edits around our lines.
        fs::write(&rc, format!("# top\n{added}export EDITOR=vi\n")).unwrap();
        u.set(false).unwrap();
        assert_eq!(
            fs::read_to_string(&rc).unwrap(),
            format!("# top\n{original}export EDITOR=vi\n")
        );
        assert!(
            !h.home.join(".local/bin").exists(),
            "made for this, so removed"
        );
    }

    #[test]
    fn edited_or_duplicated_shell_lines_are_left_alone() {
        let h = home();
        let rc = h.home.join(".bashrc");
        let edits: [fn(&str) -> String; 2] = [
            |s| s.replace("export PATH", "export  PATH"),
            |s| format!("{s}{s}"),
        ];
        for edit in edits {
            fs::write(&rc, "# mine\n").unwrap();
            let u = unix(&h, &h.exe, &[], Some("bash"));
            u.set(true).unwrap();
            let edited = edit(&fs::read_to_string(&rc).unwrap());
            fs::write(&rc, &edited).unwrap();
            assert!(matches!(u.state().unwrap(), State::Changed(_)));
            assert!(u.set(false).is_err());
            assert_eq!(fs::read_to_string(&rc).unwrap(), edited);
            assert_eq!(fs::read_link(link(&h)).unwrap(), h.exe);
            fs::remove_file(link(&h)).unwrap();
            fs::remove_file(&u.record).unwrap();
        }
    }

    #[test]
    fn unsafe_startup_files_and_unknown_shells_are_refused() {
        let h = home();
        let rc = h.home.join(".bashrc");
        let real = h.home.join("dotfiles/bashrc");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "# managed elsewhere\n").unwrap();
        type Prepare = fn(&Path, &Path);
        let cases: [(Option<&str>, Prepare); 5] = [
            (Some("bash"), |rc, real| symlink(real, rc).unwrap()),
            (Some("bash"), |rc, real| fs::hard_link(real, rc).unwrap()),
            (Some("bash"), |rc, _| {
                fs::write(rc, format!("{MARKER}\nexport PATH=$PATH:/x\n")).unwrap()
            }),
            (Some("nu"), |_, _| {}),
            (None, |_, _| {}),
        ];
        for (shell, prepare) in cases {
            prepare(&rc, &real);
            let u = unix(&h, &h.exe, &[], shell);
            let state = u.state().unwrap();
            assert!(matches!(state, State::Unavailable(_)), "{state:?}");
            assert!(!state.changeable());
            assert!(u.set(true).is_err());
            assert!(!h.home.join(".local").exists(), "{shell:?}: nothing made");
            assert_eq!(fs::read_to_string(&real).unwrap(), "# managed elsewhere\n");
            fs::remove_file(&rc).ok();
        }
    }

    #[test]
    fn folders_other_users_can_write_to_are_not_used() {
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o777)).unwrap();
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        assert!(matches!(u.state().unwrap(), State::Unavailable(_)));
        assert!(u.set(true).is_err());
        assert!(fs::symlink_metadata(link(&h)).is_err());
        assert!(!h.home.join(".bashrc").exists());
    }

    #[test]
    fn a_name_taken_by_something_else_is_refused() {
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        executable(&link(&h));
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        assert!(matches!(u.state().unwrap(), State::Unavailable(_)));
        assert!(u.set(true).is_err());
        assert_eq!(
            fs::read_to_string(link(&h)).unwrap(),
            "#!/bin/sh\necho asciimural\n"
        );
    }

    #[test]
    fn permission_failures_change_nothing() {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root ignores permissions
        }
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).unwrap();
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        let error = u.set(true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!u.record.exists());
        assert_off(&u);
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir(&bin).unwrap();

        // A read-only startup file: the link made before it is taken back.
        let rc = h.home.join(".bashrc");
        fs::write(&rc, "# read only\n").unwrap();
        fs::set_permissions(&rc, fs::Permissions::from_mode(0o444)).unwrap();
        let u = unix(&h, &h.exe, &[], Some("bash"));
        assert!(u.set(true).is_err());
        assert!(!h.home.join(".local/bin").exists());
        assert!(!u.record.exists());
        assert_eq!(fs::read_to_string(&rc).unwrap(), "# read only\n");
    }

    #[test]
    fn long_and_unicode_paths_and_quotes_survive_the_shell() {
        let h = home();
        let deep = (0..12).fold(h.root.clone(), |p, i| {
            p.join(format!("deep {i} 日本 ü it's"))
        });
        let exe = executable(&deep.join("asciimural"));
        assert!(exe.as_os_str().len() > 300);
        let zdot = dir(&h.home.join("zsh conf ü"));
        let mut u = unix(&h, &exe, &[], Some("zsh"));
        u.zdotdir = Some(zdot.clone());
        u.bin_home = Some(h.home.join("bin $HOME 'x' 日本"));
        u.set(true).unwrap();
        let rc = zdot.join(".zshenv");
        let bin = u.bin_home.clone().unwrap();
        assert_eq!(fs::read_link(bin.join("asciimural")).unwrap(), exe);
        // Any POSIX shell agrees on what the lines put on PATH.
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(". \"$1\"; . \"$1\"; printf %s \"$PATH\"")
            .arg("sh")
            .arg(&rc)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("/usr/bin:/bin:{}", bin.display()),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        u.set(false).unwrap();
        assert!(!rc.exists(), "a file made for this is removed");
        assert!(!bin.exists());
        assert!(zdot.is_dir());
    }

    #[test]
    fn programs_earlier_on_path_are_reported() {
        let h = home();
        let first = h.root.join("first");
        let other = executable(&first.join("asciimural"));
        let bin = dir(&h.home.join(".local/bin"));
        let u = unix(&h, &h.exe, &[&first, &bin], Some("bash"));
        u.set(true).unwrap();
        assert_eq!(
            u.state().unwrap(),
            State::On(Reach::Shadowed(other.display().to_string()))
        );
    }

    #[test]
    fn another_copys_setup_is_foreign_until_that_copy_is_gone() {
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        let other = executable(&h.root.join("other/asciimural"));
        unix(&h, &other, &[&bin], Some("bash")).set(true).unwrap();
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        assert!(matches!(u.state().unwrap(), State::Foreign(_)));
        assert!(u.set(true).is_err() && u.set(false).is_err());
        assert_eq!(fs::read_link(link(&h)).unwrap(), other);
        fs::remove_file(&other).unwrap();
        assert_eq!(u.state().unwrap(), State::Stale);
        assert!(u.set(true).is_err());
        u.set(false).unwrap();
        assert!(fs::symlink_metadata(link(&h)).is_err());
        assert_off(&u);
    }

    #[test]
    fn fish_gets_its_own_file() {
        let h = home();
        let u = unix(&h, &h.exe, &[], Some("fish"));
        let plan = assert_off(&u);
        assert!(
            plan.contains("~/.config/fish/conf.d/asciimural.fish"),
            "{plan}"
        );
        u.set(true).unwrap();
        let file = h.home.join(".config/fish/conf.d/asciimural.fish");
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with(MARKER) && text.contains("set -gx PATH $PATH"),
            "{text}"
        );
        u.set(false).unwrap();
        assert!(!h.home.join(".config").exists());

        // A file of that name that asciimural didn't make is never replaced.
        dir(file.parent().unwrap());
        fs::write(&file, "# mine\n").unwrap();
        assert!(matches!(u.state().unwrap(), State::Unavailable(_)));
        assert!(u.set(true).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "# mine\n");
    }

    #[test]
    fn macos_bash_uses_bash_profile_without_hiding_profile() {
        let h = home();
        let mut u = unix(&h, &h.exe, &[], Some("bash"));
        u.macos = true;
        assert!(assert_off(&u).contains("~/.bash_profile"));
        // Login bash reads only the first of these files it finds.
        fs::write(h.home.join(".profile"), "export A=1\n").unwrap();
        assert!(matches!(u.state().unwrap(), State::Unavailable(_)));
        assert!(u.set(true).is_err());
        assert!(!h.home.join(".bash_profile").exists());
        fs::write(h.home.join(".bash_profile"), ". ~/.profile\n").unwrap();
        u.set(true).unwrap();
        u.set(false).unwrap();
        assert_eq!(
            fs::read_to_string(h.home.join(".bash_profile")).unwrap(),
            ". ~/.profile\n"
        );
    }

    #[test]
    fn a_damaged_record_is_never_acted_on() {
        let h = home();
        let bin = dir(&h.home.join(".local/bin"));
        let u = unix(&h, &h.exe, &[&bin], Some("bash"));
        u.set(true).unwrap();
        fs::write(&u.record, "{ not json").unwrap();
        assert!(matches!(u.state().unwrap(), State::Changed(_)));
        assert!(u.set(false).is_err());
        assert_eq!(fs::read_link(link(&h)).unwrap(), h.exe);
    }
}
