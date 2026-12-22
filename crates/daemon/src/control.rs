//! Serializes settings, library access, and scene preparation off the
//! compositor thread. The Host installs finished views at a wakeup.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use asciimural_core::asc::{Content, resolve_values};
use asciimural_core::{CellMetrics, Wallpaper};
use asciimural_ipc::{ErrorCode, Failure, Request, Response};
use asciimural_platform::{Screen, ScreenId, Waker};
use asciimural_script::{Engine, Instance, Limits, Program, ScriptError};
use tokio::sync::{OwnedSemaphorePermit, oneshot};

use crate::{
    Msg,
    scene::{Compiled, Prepared, View},
    settings::{self, Settings},
    tray::Tray,
    watch,
};

pub(crate) struct Pending {
    pub reply: oneshot::Sender<Result<Response, Failure>>,
    pub _permit: OwnedSemaphorePermit,
}

impl Pending {
    pub fn success(self) {
        let _ = self.reply.send(Ok(Response::Ok));
    }
}

pub(crate) enum Work {
    Screen(Screen),
    Removed(ScreenId),
    Reload,
    /// A wallpaper file on screen was saved.
    WallpaperFile(PathBuf),
    /// A folder that couldn't be watched may exist now.
    RetryWatch,
    Ipc(Request, Pending),
    #[cfg(windows)]
    Notice(asciimural_platform::notify::Notification),
    Stop,
}

pub(crate) struct Control {
    settings: Settings,
    library: PathBuf,
    screens: BTreeMap<ScreenId, Screen>,
    metrics: CellMetrics,
    cache: HashMap<String, Result<Arc<Loaded>, String>>,
    /// The last version of each wallpaper in the settings that loaded.
    /// Clearing the cache (settings changes) keeps it, so a rejected edit
    /// still on disk never replaces a working wallpaper with an error, not
    /// even on a screen that was unplugged meanwhile.
    good: HashMap<String, Arc<Loaded>>,
    /// Selections shown from `good` because their file doesn't load, with
    /// the warning to show.
    held: HashMap<String, String>,
    engine: Option<Result<Engine, ScriptError>>,
    host: Sender<Msg>,
    waker: Waker,
    tray: Tray,
    files: Option<watch::Wallpapers>,
    work: Option<Sender<Work>>,
}

impl Control {
    pub fn new(
        settings: Settings,
        library: PathBuf,
        metrics: CellMetrics,
        host: Sender<Msg>,
        waker: Waker,
        tray: Tray,
    ) -> Self {
        Self {
            tray,
            settings,
            library,
            screens: BTreeMap::new(),
            metrics,
            cache: HashMap::new(),
            good: HashMap::new(),
            held: HashMap::new(),
            engine: None,
            host,
            waker,
            files: None,
            work: None,
        }
    }

    /// Lets the control thread watch wallpaper files; changes come back as
    /// [`Work::WallpaperFile`].
    pub fn watch_files(mut self, work: Sender<Work>) -> Self {
        self.work = Some(work);
        self
    }

    pub fn run(mut self, inbox: Receiver<Work>) {
        self.enable_tray();
        if let Some(work) = self.work.take() {
            match watch::Wallpapers::start(work) {
                Ok(w) => self.files = Some(w),
                Err(e) => log::warn!("can't watch wallpaper files for changes: {e}"),
            }
        }
        while let Ok(work) = inbox.recv() {
            match work {
                Work::Screen(screen) => {
                    if self.screens.insert(screen.id, screen.clone()).is_none() {
                        self.watch_wallpapers();
                        let view = self.prepare(screen);
                        self.send(Msg::View(Box::new(view)));
                    }
                }
                Work::Removed(id) => {
                    self.screens.remove(&id);
                    self.watch_wallpapers();
                }
                Work::Reload => {
                    if self.settings.reload() {
                        if let Some(error) = &self.settings.disk_error {
                            self.send(Msg::SettingsError(error.clone()));
                        } else {
                            self.cache.clear();
                            self.apply(None, None);
                        }
                    }
                }
                Work::WallpaperFile(path) => {
                    // First the watches: a symlink may name another file
                    // now, and a folder that went away has to be waited for.
                    let mut changed = self.rewatch();
                    if !changed.contains(&path) {
                        changed.push(path);
                    }
                    for path in changed {
                        self.file_changed(&path);
                    }
                }
                Work::RetryWatch => self.watch_wallpapers(),
                Work::Ipc(request, pending) if !pending.reply.is_closed() => {
                    self.request(request, pending)
                }
                Work::Ipc(..) => {}
                #[cfg(windows)]
                Work::Notice(notification) => self.tray.notify(notification),
                Work::Stop => break,
            }
        }
        self.tray.enable(false);
    }

    fn enable_tray(&mut self) {
        // Headless Host/IPC tests must never register an icon with the shell.
        self.tray
            .enable(!cfg!(test) && self.settings.config.system.tray);
    }

    fn send(&self, msg: Msg) {
        if self.host.send(msg).is_ok() {
            self.waker.wake();
        }
    }

    fn prepare(&mut self, screen: Screen) -> View {
        let settings = self.settings.config.screen(screen.settings_key());
        let spec = &settings.wallpaper;
        let loaded = match self.cache.get(spec) {
            Some(loaded) => loaded.clone(),
            None => {
                let loaded = self.load(spec).or_else(|e| self.hold(spec, &e).ok_or(e));
                self.cache.insert(spec.clone(), loaded.clone());
                loaded
            }
        };
        let prepared = match &loaded {
            Ok(loaded) => {
                let params = match &loaded.shader {
                    Some(program) => {
                        let user = self.settings.config.params_for(spec);
                        let (values, warnings) = resolve_values(&program.params, user);
                        for w in warnings {
                            log::warn!("{spec}: [params]: {w}");
                        }
                        values
                    }
                    None => Vec::new(),
                };
                let compiled = match (&loaded.program, &loaded.shader) {
                    (Some(p), _) => Compiled::Script(p),
                    (None, Some(s)) => Compiled::Shader(s, &params),
                    (None, None) => Compiled::None,
                };
                Prepared::new(&loaded.wallpaper, &settings, compiled)
                    .map_err(|e| format!("{spec}: {e}"))
            }
            Err(e) => Err(e.clone()),
        }
        .unwrap_or_else(|e| {
            log::error!("{e}");
            Prepared::error(&e)
        });
        let warning = self.held.get(spec).cloned();
        let mut view = View::new(screen, settings, prepared, self.metrics);
        if !view.wallpaper.is_error() {
            view.set_warning(warning);
        }
        view
    }

    /// Loads `spec` from disk and remembers it as its last good version.
    fn load(&mut self, spec: &str) -> Result<Arc<Loaded>, String> {
        let loaded = Arc::new(load(spec, &mut self.engine)?);
        self.good.insert(spec.to_owned(), loaded.clone());
        self.held.remove(spec);
        Ok(loaded)
    }

    /// `spec` failed to load with `error`: its last good version, if there
    /// is one, with a warning that says so.
    fn hold(&mut self, spec: &str, error: &str) -> Option<Arc<Loaded>> {
        let good = self.good.get(spec)?.clone();
        log::error!("{error}; still showing the last version that loaded");
        self.held.insert(
            spec.to_owned(),
            format!(
                "the saved file can't be shown ({error}); still showing the last version that loaded. Fix the file and save it again."
            ),
        );
        Some(good)
    }

    fn apply(&mut self, target: Option<&str>, done: Option<Pending>) {
        self.apply_where(
            |screen, _| target.is_none_or(|name| screen.name == name),
            done,
        );
    }

    /// Prepares new views for the screens `pick` selects (by screen and
    /// its `wallpaper` setting) and applies the current settings.
    fn apply_where(&mut self, pick: impl Fn(&Screen, &str) -> bool, done: Option<Pending>) {
        // Watch before reading, so no save in between is missed.
        self.watch_wallpapers();
        let views = self.views_where(pick);
        self.enable_tray();
        self.send(Msg::Apply {
            config: self.settings.config.clone(),
            views,
            done,
        });
    }

    /// New views for the screens `pick` selects.
    fn views_where(&mut self, pick: impl Fn(&Screen, &str) -> bool) -> Vec<View> {
        let config = &self.settings.config;
        let screens: Vec<_> = self
            .screens
            .values()
            .filter(|screen| pick(screen, &config.screen(screen.settings_key()).wallpaper))
            .cloned()
            .collect();
        screens
            .into_iter()
            .map(|screen| self.prepare(screen))
            .collect()
    }

    /// The `wallpaper` settings of the connected screens.
    fn selected(&self) -> BTreeSet<String> {
        let config = &self.settings.config;
        self.screens
            .values()
            .map(|s| config.screen(s.settings_key()).wallpaper)
            .collect()
    }

    /// Watches the files of the wallpapers on screen, and reloads those
    /// that may have changed unseen.
    fn watch_wallpapers(&mut self) {
        for path in self.rewatch() {
            self.file_changed(&path);
        }
    }

    /// Watches the files of the wallpapers on screen, and forgets the last
    /// good versions of wallpapers no screen is set to, connected or not.
    /// Returns the files that may have changed unseen.
    fn rewatch(&mut self) -> Vec<PathBuf> {
        let selected = self.selected();
        // Nothing watches the others: read their files again when needed.
        self.cache.retain(|spec, _| selected.contains(spec));
        let config = &self.settings.config;
        let wanted = |spec: &String| {
            let overrides = config.screens.iter();
            let mut overrides = overrides.filter_map(|(_, o)| o.wallpaper.as_ref());
            selected.contains(spec)
                || *spec == config.default_screen.wallpaper
                || overrides.any(|w| w == spec)
        };
        self.good.retain(|spec, _| wanted(spec));
        self.held.retain(|spec, _| wanted(spec));
        let Some(files) = self.files.as_mut() else {
            return Vec::new();
        };
        let paths: BTreeSet<PathBuf> = selected
            .iter()
            .filter_map(|spec| settings::wallpaper_path(spec).ok()?)
            .filter_map(|p| std::path::absolute(p).ok())
            .collect();
        files.set(paths)
    }

    /// A wallpaper file on screen was saved: show the new version, or keep
    /// the old one and say why the new one can't be shown.
    fn file_changed(&mut self, path: &std::path::Path) {
        let specs: BTreeSet<String> = self
            .selected()
            .into_iter()
            .filter(|spec| {
                settings::wallpaper_path(spec)
                    .ok()
                    .flatten()
                    .and_then(|p| std::path::absolute(p).ok())
                    .as_deref()
                    == Some(path)
            })
            .collect();
        // Only views change: the settings and their diagnostics stay.
        for spec in specs {
            match self.load(&spec) {
                Ok(loaded) => {
                    log::info!("{spec}: changed on disk; reloading");
                    self.cache.insert(spec.clone(), Ok(loaded));
                    let views = self.views_where(|_, w| w == spec);
                    self.send(Msg::Views(views));
                    self.send(Msg::ReloadWarning {
                        wallpaper: spec,
                        warning: None,
                    });
                }
                Err(e) => match self.hold(&spec, &e) {
                    Some(good) => {
                        self.cache.insert(spec.clone(), Ok(good));
                        self.send(Msg::ReloadWarning {
                            warning: self.held.get(&spec).cloned(),
                            wallpaper: spec,
                        });
                    }
                    None => {
                        self.cache.insert(spec.clone(), Err(e));
                        let views = self.views_where(|_, w| w == spec);
                        self.send(Msg::Views(views));
                    }
                },
            }
        }
    }

    fn request(&mut self, request: Request, pending: Pending) {
        let response = match request {
            Request::Quit => self
                .tray
                .quit()
                .map(|()| Response::Ok)
                .map_err(|e| Failure::new(ErrorCode::Io, format!("can't record Quit: {e}"))),
            Request::GetSettings => Ok(Response::Settings {
                toml: self.settings.text.clone(),
                disk_error: self.settings.disk_error.clone(),
            }),
            Request::List => {
                settings::library(&self.library).map(|wallpapers| Response::Library { wallpapers })
            }
            Request::Pause | Request::Resume => {
                self.send(Msg::Pause(matches!(request, Request::Pause), pending));
                return;
            }
            Request::Set {
                wallpaper,
                screen,
                checked,
            } => match self.select(wallpaper, screen.as_deref(), checked.as_deref()) {
                Ok(only_target) => {
                    self.apply(screen.as_deref().filter(|_| only_target), Some(pending));
                    return;
                }
                Err(e) => Err(e),
            },
            Request::Next => match self.next() {
                Ok(()) => {
                    self.apply(None, Some(pending));
                    return;
                }
                Err(e) => Err(e),
            },
            Request::SetSettings { expected, toml } => match self.settings.save(&expected, toml) {
                Ok(()) => {
                    self.cache.clear();
                    self.apply(None, Some(pending));
                    return;
                }
                Err(e) => Err(e),
            },
            Request::Source { wallpaper } => self.source(&wallpaper),
            Request::Subscribe | Request::Status | Request::Resources => {
                unreachable!("handled by IPC runtime")
            }
        };
        let _ = pending.reply.send(response);
    }

    /// The text of the version of `spec` on screen.
    fn source(&self, spec: &str) -> Result<Response, Failure> {
        let unavailable = |why: &str| {
            Err(Failure::new(
                ErrorCode::Unavailable,
                format!("{spec}: {why}"),
            ))
        };
        let Some(loaded) = self
            .good
            .get(spec)
            .filter(|_| self.selected().contains(spec))
        else {
            return unavailable("not a wallpaper file on screen");
        };
        let Some(text) = &loaded.text else {
            return unavailable("a built-in has no file");
        };
        // Leave room for the frame around it; escaping can grow the text.
        let escaped: usize = text
            .bytes()
            .map(|b| match b {
                b'"' | b'\\' => 2,
                ..0x20 => 6,
                _ => 1,
            })
            .sum();
        if escaped > asciimural_ipc::MAX_LINE_BYTES - 1024 {
            return unavailable("too large to send; read the file");
        }
        Ok(Response::Source {
            text: text.to_string(),
        })
    }

    /// Return whether only the requested screen needs a new view.
    fn select(
        &mut self,
        spec: String,
        screen: Option<&str>,
        checked: Option<&str>,
    ) -> Result<bool, Failure> {
        if let Some(name) = screen {
            let Some(output) = self
                .screens
                .values()
                .find(|s| s.name == name && name != "default")
            else {
                return Err(Failure::new(
                    ErrorCode::UnknownScreen,
                    format!("no connected screen named {name:?}; use `asciimural status`"),
                ));
            };
            if let Some(reason) = &output.assignment_warning {
                return Err(Failure::new(ErrorCode::UnknownScreen, reason.clone()));
            }
        }
        let before = self.settings.editable()?;
        let only_target = before == self.settings.text && self.settings.disk_error.is_none();
        let spec = settings::resolve(spec, &self.library)?;
        self.save_wallpaper(&before, spec, screen, checked)?;
        Ok(only_target)
    }

    fn next(&mut self) -> Result<(), Failure> {
        let before = self.settings.editable()?;
        let current = asciimural_core::Config::parse(&before)
            .map_err(settings::conflict)?
            .config
            .default_screen
            .wallpaper;
        let wallpapers = settings::library(&self.library)?;
        let first = wallpapers
            .iter()
            .position(|w| settings::same_wallpaper(&w.wallpaper, &current))
            .map_or(0, |i| i + 1);
        // The list only checks that files parse. One that can't play must
        // not stop the tour; the built-ins always can.
        let mut result = Ok(());
        for i in 0..wallpapers.len() {
            let spec = &wallpapers[(first + i) % wallpapers.len()].wallpaper;
            result = self.save_wallpaper(&before, spec.clone(), None, None);
            match &result {
                Err(e) if e.code == ErrorCode::InvalidWallpaper => {
                    log::warn!("next: skipping a wallpaper that can't be shown: {e}");
                }
                _ => break,
            }
        }
        result
    }

    fn save_wallpaper(
        &mut self,
        before: &str,
        spec: String,
        screen: Option<&str>,
        checked: Option<&str>,
    ) -> Result<(), Failure> {
        let loaded = load(&spec, &mut self.engine)
            .map_err(|e| Failure::new(ErrorCode::InvalidWallpaper, e))?;
        if let Some(checked) = checked
            && loaded.text.as_deref().map(settings::revision).as_deref() != Some(checked)
        {
            return Err(Failure::new(
                ErrorCode::InvalidWallpaper,
                format!("{spec} changed after it was checked; run the command again"),
            ));
        }
        self.settings.save(
            before,
            settings::set_wallpaper(before, &spec, screen, |name| {
                self.screens.values().any(|s| s.name == name)
            })?,
        )?;
        // Only now: a refused change leaves what is on screen alone.
        let loaded = Arc::new(loaded);
        self.good.insert(spec.clone(), loaded.clone());
        self.held.remove(&spec);
        self.cache.clear();
        // Compiling takes a while. A save since the file was read came too
        // early for the watch, so look again now that it is watched.
        self.watch_wallpapers();
        let on_disk = settings::wallpaper_text(&spec);
        if loaded.text.is_none() || on_disk.as_deref() == loaded.text.as_deref() {
            self.cache.insert(spec, Ok(loaded));
        }
        Ok(())
    }
}

struct Loaded {
    wallpaper: Wallpaper,
    /// The file text, for `source`; `None` for a built-in.
    text: Option<Arc<str>>,
    program: Option<Program>,
    shader: Option<Arc<asciimural_shader::Program>>,
}

fn load(spec: &str, engine: &mut Option<Result<Engine, ScriptError>>) -> Result<Loaded, String> {
    let settings::Source { wallpaper, text } = settings::load_source(spec)?;
    let program = match &wallpaper.content {
        Content::Script(s) => {
            let program = engine
                .get_or_insert_with(Engine::new)
                .as_ref()
                .map_err(|e| format!("{spec}: {e}"))?
                .compile(&s.wasm)
                .map_err(|e| format!("{spec}: {e}"))?;
            // A module can compile and still not be a wallpaper, or fail
            // as it starts: that version never worked.
            Instance::start(&program, 0, Limits::default())
                .and_then(|mut i| i.resize(80, 24, 0.5))
                .map_err(|e| format!("{spec}: {e}"))?;
            Some(program)
        }
        _ => None,
    };
    let shader = match &wallpaper.content {
        Content::Shader(_) => Some(Arc::new(
            asciimural_shader::Program::compile(&wallpaper).map_err(|e| format!("{spec}: {e}"))?,
        )),
        _ => None,
    };
    Ok(Loaded {
        wallpaper,
        text,
        program,
        shader,
    })
}
