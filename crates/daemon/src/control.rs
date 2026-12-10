//! Serializes settings, library access, and scene preparation off the
//! compositor thread. The Host installs finished views at a wakeup.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

use asciimural_core::asc::Content;
use asciimural_core::{CellMetrics, Wallpaper};
use asciimural_ipc::{ErrorCode, Failure, Request, Response};
use asciimural_platform::{Screen, ScreenId, Waker};
use asciimural_script::{Engine, Program, ScriptError};
use tokio::sync::{OwnedSemaphorePermit, oneshot};

use crate::{
    Msg,
    scene::{Prepared, View},
    settings::{self, Settings},
    tray::Tray,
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
        }
    }

    pub fn run(mut self, inbox: Receiver<Work>) {
        self.tray.enable(self.settings.config.system.tray);
        while let Ok(work) = inbox.recv() {
            match work {
                Work::Screen(screen) => {
                    if self.screens.insert(screen.id, screen.clone()).is_none() {
                        let view = self.prepare(screen);
                        self.send(Msg::View(Box::new(view)));
                    }
                }
                Work::Removed(id) => {
                    self.screens.remove(&id);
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
            Ok(loaded) => Prepared::new(&loaded.wallpaper, &settings, loaded.program.as_ref())
                .map_err(|e| format!("{spec}: {e}")),
            Err(e) => Err(e.clone()),
        }
        .unwrap_or_else(|e| {
            log::error!("{e}");
            Prepared::error(&e)
        });
        View::new(screen, settings, prepared, self.metrics)
    }

    fn apply(&mut self, target: Option<&str>, done: Option<Pending>) {
        let screens: Vec<_> = self
            .screens
            .values()
            .filter(|screen| target.is_none_or(|name| screen.name == name))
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
            Request::Subscribe | Request::Status => unreachable!("handled by IPC runtime"),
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
    Ok(Loaded { wallpaper, program })
}
