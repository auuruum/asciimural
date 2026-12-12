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
use asciimural_script::{Engine, Program, ScriptError};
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
    Ipc(Request, Pending),
    Stop,
}

pub(crate) struct Control {
    settings: Settings,
    library: PathBuf,
    screens: BTreeMap<ScreenId, Screen>,
    metrics: CellMetrics,
    cache: HashMap<String, Result<Loaded, String>>,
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
        self.tray.enable(self.settings.config.system.tray);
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
                Work::WallpaperFile(path) => self.file_changed(&path),
                Work::Ipc(request, pending) if !pending.reply.is_closed() => {
                    self.request(request, pending)
                }
                Work::Ipc(..) => {}
                Work::Stop => break,
            }
        }
        self.tray.enable(false);
    }

    fn send(&self, msg: Msg) {
        if self.host.send(msg).is_ok() {
            self.waker.wake();
        }
    }

    fn prepare(&mut self, screen: Screen) -> View {
        let settings = self.settings.config.screen(&screen.name);
        let spec = &settings.wallpaper;
        let loaded = self
            .cache
            .entry(spec.clone())
            .or_insert_with(|| load(spec, &mut self.engine));
        let prepared = match loaded {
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
        View::new(screen, settings, prepared, self.metrics)
    }

    fn apply(&mut self, target: Option<&str>, done: Option<Pending>) {
        self.apply_where(
            |screen, _| target.is_none_or(|name| screen.name == name),
            done,
        );
    }

    /// Prepares new views for the screens `pick` selects (by screen and
    /// its `wallpaper` setting).
    fn apply_where(&mut self, pick: impl Fn(&Screen, &str) -> bool, done: Option<Pending>) {
        let config = &self.settings.config;
        let screens: Vec<_> = self
            .screens
            .values()
            .filter(|screen| pick(screen, &config.screen(&screen.name).wallpaper))
            .cloned()
            .collect();
        let views = screens
            .into_iter()
            .map(|screen| self.prepare(screen))
            .collect();
        self.tray.enable(self.settings.config.system.tray);
        self.send(Msg::Apply {
            config: self.settings.config.clone(),
            views,
            done,
        });
        self.watch_wallpapers();
    }

    /// Watches the files of the wallpapers on screen.
    fn watch_wallpapers(&mut self) {
        let Some(files) = self.files.as_mut() else {
            return;
        };
        let config = &self.settings.config;
        let paths: BTreeSet<PathBuf> = self
            .screens
            .values()
            .filter_map(|s| settings::wallpaper_path(&config.screen(&s.name).wallpaper).ok()?)
            .filter_map(|p| std::path::absolute(p).ok())
            .collect();
        files.set(paths);
    }

    /// A wallpaper file on screen was saved: show the new version, or keep
    /// the old one and say why the new one can't be shown.
    fn file_changed(&mut self, path: &std::path::Path) {
        let config = &self.settings.config;
        let specs: BTreeSet<String> = self
            .screens
            .values()
            .map(|s| config.screen(&s.name).wallpaper)
            .filter(|spec| {
                settings::wallpaper_path(spec)
                    .ok()
                    .flatten()
                    .and_then(|p| std::path::absolute(p).ok())
                    .as_deref()
                    == Some(path)
            })
            .collect();
        for spec in specs {
            match load(&spec, &mut self.engine) {
                Ok(loaded) => {
                    log::info!("{spec}: changed on disk; reloading");
                    self.cache.insert(spec.clone(), Ok(loaded));
                    self.apply_where(|_, w| w == spec, None);
                    self.send(Msg::ReloadWarning {
                        wallpaper: spec,
                        warning: None,
                    });
                }
                Err(e) if matches!(self.cache.get(&spec), Some(Ok(_))) => {
                    log::error!("{e}; still showing the last version that loaded");
                    self.send(Msg::ReloadWarning {
                        wallpaper: spec,
                        warning: Some(format!(
                            "the saved file can't be shown ({e}); still showing the last version that loaded"
                        )),
                    });
                }
                Err(e) => {
                    self.cache.insert(spec.clone(), Err(e));
                    self.apply_where(|_, w| w == spec, None);
                }
            }
        }
    }

    fn request(&mut self, request: Request, pending: Pending) {
        let response = match request {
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
            Request::Set { wallpaper, screen } => match self.select(wallpaper, screen.as_deref()) {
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
            Request::Subscribe | Request::Status | Request::Resources => {
                unreachable!("handled by IPC runtime")
            }
        };
        let _ = pending.reply.send(response);
    }

    /// Return whether only the requested screen needs a new view.
    fn select(&mut self, spec: String, screen: Option<&str>) -> Result<bool, Failure> {
        if let Some(name) = screen
            && (name == "default" || !self.screens.values().any(|screen| screen.name == name))
        {
            return Err(Failure::new(
                ErrorCode::UnknownScreen,
                format!("no connected screen named {name:?}; use `asciimural status`"),
            ));
        }
        let before = self.settings.editable()?;
        let only_target = before == self.settings.text && self.settings.disk_error.is_none();
        let spec = settings::resolve(spec, &self.library)?;
        self.save_wallpaper(&before, spec, screen)?;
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
        let next = wallpapers
            .iter()
            .position(|w| w.wallpaper == current)
            .map_or(0, |i| (i + 1) % wallpapers.len());
        self.save_wallpaper(&before, wallpapers[next].wallpaper.clone(), None)
    }

    fn save_wallpaper(
        &mut self,
        before: &str,
        spec: String,
        screen: Option<&str>,
    ) -> Result<(), Failure> {
        let loaded = load(&spec, &mut self.engine)
            .map_err(|e| Failure::new(ErrorCode::InvalidWallpaper, e))?;
        self.settings
            .save(before, settings::set_wallpaper(before, &spec, screen)?)?;
        self.cache.clear();
        self.cache.insert(spec, Ok(loaded));
        Ok(())
    }
}

struct Loaded {
    wallpaper: Wallpaper,
    program: Option<Program>,
    shader: Option<Arc<asciimural_shader::Program>>,
}

fn load(spec: &str, engine: &mut Option<Result<Engine, ScriptError>>) -> Result<Loaded, String> {
    let wallpaper = settings::load_wallpaper(spec)?;
    let program = match &wallpaper.content {
        Content::Script(s) => Some(
            engine
                .get_or_insert_with(Engine::new)
                .as_ref()
                .map_err(|e| format!("{spec}: {e}"))?
                .compile(&s.wasm)
                .map_err(|e| format!("{spec}: {e}"))?,
        ),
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
        program,
        shader,
    })
}
