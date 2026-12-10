//! The background process that owns the wallpaper. Closing the app never
//! stops it. The desktop backend runs on the main thread; settings, library
//! access, and socket traffic stay on their own threads.

mod control;
mod live;
pub mod scene;
mod server;
mod settings;
mod tray;
mod watch;

pub use settings::{library, load_wallpaper};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use asciimural_core::{CellMetrics, Config};
use asciimural_ipc::{Endpoint, Renderer, WallpaperStatus};
use asciimural_platform::{
    ActiveRenderer, Frame, Host, KeyboardEvent, MouseMode, PointerEvent, RendererMode, Screen,
    ScreenId, Waker, power,
};
use asciimural_render_cpu::Font;

use control::{Control, Pending, Work};
use live::{Live, Rate};
use scene::View;
use settings::Settings;

type BoxError = Box<dyn std::error::Error>;

/// How often the measured frame rates are logged (at debug level).
const REPORT_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Settings file to use instead of the default one.
    pub config: Option<PathBuf>,
}

pub(crate) enum Msg {
    View(Box<View>),
    Apply {
        config: Config,
        views: Vec<View>,
        done: Option<Pending>,
    },
    SettingsError(String),
    Pause(bool, Pending),
    Battery(bool),
}

/// Runs the daemon until the desktop goes away or an error stops it.
pub fn run(opts: Options) -> Result<(), BoxError> {
    init_logging();
    let path = match opts.config {
        Some(p) => p,
        None => default_config_path()?,
    };
    let library = library_dir()?;
    let live = Arc::new(Live::new());
    let (work, inbox) = mpsc::channel();
    // Own the endpoint before touching the settings. Keep it until the
    // backend and the settings writer have both stopped.
    let _server = server::Server::start(Endpoint::current()?, live.clone(), work.clone())
        .map_err(|e| format!("can't start local IPC: {e}"))?;
    let settings = Settings::open(path.clone()).map_err(|e| format!("{}: {e}", path.display()))?;
    log::info!("settings: {}", settings.path.display());
    let daemon = Daemon::new(settings, library, live, work, inbox);
    asciimural_platform::run(Box::new(daemon))?;
    Ok(())
}

fn init_logging() {
    // The tray's D-Bus library logs every call at info.
    let env = env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn");
    let _ = env_logger::Builder::from_env(env)
        .format_target(false)
        .try_init();
}

fn project_dirs() -> Result<directories::ProjectDirs, BoxError> {
    directories::ProjectDirs::from("", "", "asciimural")
        .ok_or_else(|| "can't find the home folder to keep settings in".into())
}

/// The folder whose `.asc` files make up the wallpaper library.
pub fn library_dir() -> Result<PathBuf, BoxError> {
    Ok(project_dirs()?.data_dir().join("wallpapers"))
}

/// `config.toml` in the OS's config folder.
pub fn default_config_path() -> Result<PathBuf, BoxError> {
    Ok(project_dirs()?.config_dir().join("config.toml"))
}

struct Output {
    screen: Screen,
    covered: bool,
    view: Option<View>,
    rate: Arc<Rate>,
    drawn: u32,
}

/// The daemon as the platform backend sees it.
struct Daemon {
    config: Config,
    on_battery: bool,
    paused: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    live: Arc<Live>,
    outputs: HashMap<ScreenId, Output>,
    work: Sender<Work>,
    startup: Option<(Settings, PathBuf, Receiver<Work>)>,
    control: Option<thread::JoinHandle<()>>,
    metrics: CellMetrics,
    start: Instant,
    last_report: Instant,
    watcher: Option<notify::RecommendedWatcher>,
    power_watch: Option<Sender<()>>,
}

impl Daemon {
    fn new(
        settings: Settings,
        library: PathBuf,
        live: Arc<Live>,
        work: Sender<Work>,
        inbox: Receiver<Work>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        live.settings(
            settings.config.playback.pause_behind_fullscreen,
            settings.disk_error.clone(),
        );
        Self {
            config: settings.config.clone(),
            on_battery: power::on_battery(),
            paused: false,
            tx,
            rx,
            live,
            outputs: HashMap::new(),
            work,
            startup: Some((settings, library, inbox)),
            control: None,
            metrics: Font::bundled().cell_metrics(),
            start: now,
            last_report: now,
            watcher: None,
            power_watch: None,
        }
    }

    fn seconds(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.start).as_secs_f64()
    }

    fn view_mut(&mut self, id: ScreenId) -> Option<&mut View> {
        self.outputs.get_mut(&id)?.view.as_mut()
    }

    fn install(&mut self, mut view: View) {
        let Some(output) = self.outputs.get_mut(&view.screen.id) else {
            return;
        };
        if output.screen != view.screen {
            view.set_screen(output.screen.clone());
        }
        if let Some(previous) = output.view.as_ref() {
            view.inherit_input(previous);
        }
        log::info!("{}: prepared {}", view.screen.name, view.wallpaper.name);
        output.view = Some(view);
    }

    fn report(&mut self, now: Instant) {
        let secs = now.duration_since(self.last_report).as_secs_f64();
        if secs < REPORT_EVERY.as_secs_f64() {
            return;
        }
        self.last_report = now;
        let mut outputs: Vec<_> = self.outputs.values_mut().collect();
        outputs.sort_by_key(|v| v.screen.id);
        for v in outputs {
            log::debug!(
                "{}: {:.1} fps{}",
                v.screen.name,
                f64::from(v.drawn) / secs,
                if v.covered { " (covered)" } else { "" }
            );
            v.drawn = 0;
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.watcher.take();
        self.power_watch.take();
        let _ = self.work.send(Work::Stop);
        if let Some(control) = self.control.take() {
            let _ = control.join();
        }
    }
}

impl Host for Daemon {
    fn started(&mut self, waker: Waker) -> Result<(), asciimural_platform::Error> {
        let (settings, library, inbox) = self.startup.take().expect("Host::started runs once");
        match watch::config(&settings.path, self.work.clone()) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => log::warn!(
                "can't watch {} for changes ({e}); restart the daemon to apply hand edits",
                settings.path.display()
            ),
        }
        let control = Control::new(
            settings,
            library,
            self.metrics,
            self.tx.clone(),
            waker.clone(),
            tray::Tray::new(self.live.clone()),
        );
        self.control = Some(
            thread::Builder::new()
                .name("control".into())
                .spawn(move || control.run(inbox))
                .map_err(|e| {
                    asciimural_platform::Error::Failed(format!(
                        "can't start wallpaper control thread: {e}"
                    ))
                })?,
        );
        self.power_watch = Some(watch::power(self.on_battery, self.tx.clone(), waker));
        if self.on_battery {
            log::info!("on battery");
        }
        Ok(())
    }

    fn woken(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::View(view) => self.install(*view),
                Msg::Apply {
                    config,
                    views,
                    done,
                } => {
                    self.config = config;
                    for view in views {
                        self.install(view);
                    }
                    self.live
                        .settings(self.config.playback.pause_behind_fullscreen, None);
                    if let Some(done) = done {
                        done.success();
                    }
                }
                Msg::SettingsError(error) => self
                    .live
                    .settings(self.config.playback.pause_behind_fullscreen, Some(error)),
                Msg::Pause(paused, done) => {
                    self.paused = paused;
                    self.live.pause(paused);
                    done.success();
                }
                Msg::Battery(b) => {
                    self.on_battery = b;
                    log::info!("{}", if b { "on battery" } else { "on mains power" });
                }
            }
        }
    }

    fn mouse_mode(&self) -> MouseMode {
        self.config.mouse
    }

    fn renderer_mode(&self) -> RendererMode {
        self.config.renderer
    }

    fn renderer_changed(&mut self, id: ScreenId, renderer: Option<ActiveRenderer>) {
        self.live.renderer(
            id,
            renderer.map(|renderer| match renderer {
                ActiveRenderer::Cpu => Renderer::Cpu,
                ActiveRenderer::Gpu => Renderer::Gpu,
            }),
        );
    }

    fn redraw(&mut self, id: ScreenId) {
        if let Some(v) = self.view_mut(id) {
            v.redraw();
        }
    }

    fn screen(&mut self, screen: &Screen) {
        let rate = self.live.screen(screen);
        let output = self.outputs.entry(screen.id).or_insert_with(|| Output {
            screen: screen.clone(),
            covered: false,
            view: None,
            rate,
            drawn: 0,
        });
        output.screen.clone_from(screen);
        if let Some(v) = output.view.as_mut() {
            v.set_screen(screen.clone());
        }
        let _ = self.work.send(Work::Screen(screen.clone()));
    }

    fn screen_removed(&mut self, id: ScreenId) {
        self.outputs.remove(&id);
        self.live.remove(id);
        let _ = self.work.send(Work::Removed(id));
    }

    fn covered(&mut self, id: ScreenId, covered: bool) {
        if let Some(output) = self.outputs.get_mut(&id) {
            output.covered = covered;
            if !covered && let Some(view) = &mut output.view {
                view.redraw();
            }
            self.live.covered(id, covered);
        }
    }

    fn pointer(&mut self, id: ScreenId, event: PointerEvent, now: Instant) {
        let t = self.seconds(now);
        if let Some(v) = self.view_mut(id) {
            v.pointer(event, t);
        }
    }

    fn wants_keyboard(&self, id: ScreenId) -> bool {
        self.config.mouse != MouseMode::Off
            && self
                .outputs
                .get(&id)
                .and_then(|o| o.view.as_ref())
                .is_some_and(|v| {
                    v.declares_keyboard() && self.config.keyboard.allows(&v.settings.wallpaper)
                })
    }

    fn keyboard(&mut self, id: ScreenId, event: KeyboardEvent) {
        if self.wants_keyboard(id)
            && let Some(v) = self.view_mut(id)
        {
            v.keyboard(event);
        }
    }

    fn next_frame(&mut self, id: ScreenId, now: Instant) -> Option<Instant> {
        let t = self.seconds(now);
        let limit = self.config.fps_limit(self.on_battery);
        let output = self.outputs.get(&id)?;
        let paused =
            self.paused || (self.config.playback.pause_behind_fullscreen && output.covered);
        output
            .view
            .as_ref()?
            .next_frame(self.start, now, t, limit, paused)
    }

    fn frame(&mut self, id: ScreenId, now: Instant) -> Option<Frame<'_>> {
        let t = self.seconds(now);
        Some(self.view_mut(id)?.frame(now, t))
    }

    fn shown(&mut self, id: ScreenId, now: Instant, presented: bool) {
        if let Some(output) = self.outputs.get_mut(&id) {
            if let Some(view) = &mut output.view
                && view.take_wallpaper_changed()
            {
                self.live.wallpaper(
                    id,
                    WallpaperStatus {
                        selection: view.settings.wallpaper.clone(),
                        name: view.wallpaper.name.clone(),
                        error: view.wallpaper.is_error(),
                    },
                );
            }
            if presented {
                output.rate.presented(now);
                output.drawn += 1;
            }
        }
        if presented {
            self.report(now);
        }
    }
}

#[cfg(test)]
mod ipc_tests;
#[cfg(test)]
mod script_tests;
