//! The background process that owns the wallpaper. It reads the config,
//! drives a platform backend and (from milestone 5) answers IPC requests.
//! Closing the app never stops it.

mod scene;
mod watch;

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use asciimural_core::asc::Content;
use asciimural_core::config::ScreenConfig;
use asciimural_core::{CellMetrics, Config, Wallpaper, builtin};
use asciimural_platform::{
    Frame, Host, KeyboardEvent, MouseMode, PointerEvent, RendererMode, Screen, ScreenId, Waker,
    power,
};
use asciimural_render_cpu::Font;
use asciimural_script::{Engine, Program, ScriptError};

use scene::{Prepared, View};

type BoxError = Box<dyn std::error::Error>;

/// How often the measured frame rates are logged (at debug level).
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// Options for `asciimural daemon`.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Settings file to use instead of the default one.
    pub config: Option<PathBuf>,
}

/// Messages from the watcher threads.
#[derive(Debug)]
pub(crate) enum Msg {
    ConfigChanged,
    Battery(bool),
}

/// Runs the daemon until the desktop goes away or an error stops it.
pub fn run(opts: Options) -> Result<(), BoxError> {
    init_logging();
    let path = match opts.config {
        Some(p) => p,
        None => default_config_path()?,
    };
    let _lock = lock()?;
    if !path.exists() {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(&path, Config::STARTER).map_err(|e| format!("{}: {e}", path.display()))?;
        log::info!("created {}", path.display());
    }
    let config = match load_config(&path) {
        Ok(c) => c,
        Err(e) => {
            log::error!("{e}; using the default settings until it is fixed");
            Config::default()
        }
    };
    log::info!("settings: {}", path.display());
    let daemon = Daemon::new(path, config);
    asciimural_platform::run(Box::new(daemon))?;
    Ok(())
}

fn init_logging() {
    let env = env_logger::Env::default().default_filter_or("info");
    let _ = env_logger::Builder::from_env(env)
        .format_target(false)
        .try_init();
}

/// `config.toml` in the OS's config folder.
pub fn default_config_path() -> Result<PathBuf, BoxError> {
    let dirs = directories::ProjectDirs::from("", "", "asciimural")
        .ok_or("can't find the home folder to keep settings in")?;
    Ok(dirs.config_dir().join("config.toml"))
}

/// Makes sure only one daemon runs: two would draw over each other.
fn lock() -> Result<File, BoxError> {
    let dir = directories::BaseDirs::new()
        .and_then(|d| d.runtime_dir().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join("asciimural-daemon.lock");
    let file = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err("the daemon is already running".into()),
        Err(TryLockError::Error(e)) => Err(format!("{}: {e}", path.display()).into()),
    }
}

/// Reads and parses the settings file, logging its warnings.
fn load_config(path: &Path) -> Result<Config, String> {
    let name = path.display();
    let text = fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
    let parsed = Config::parse(&text).map_err(|e| format!("{name}: {e}"))?;
    for w in &parsed.warnings {
        log::warn!("{name}: {w}");
    }
    Ok(parsed.config)
}

/// Finds the `.asc` for a `wallpaper` setting: a built-in name or a path.
fn load_wallpaper(spec: &str) -> Result<Wallpaper, String> {
    let is_path = spec.contains('/') || spec.contains('\\') || spec.ends_with(".asc");
    if !is_path {
        return builtin::get(spec).ok_or_else(|| {
            let names: Vec<_> = builtin::names().collect();
            format!(
                "there is no built-in wallpaper called \"{spec}\" (built-in: {}); \
                 for a file, give its path",
                names.join(", ")
            )
        });
    }
    let path = match spec.strip_prefix("~/") {
        Some(rest) => directories::BaseDirs::new()
            .map(|d| d.home_dir().join(rest))
            .unwrap_or_else(|| PathBuf::from(spec)),
        None => PathBuf::from(spec),
    };
    let name = path.display();
    let text = fs::read_to_string(&path).map_err(|e| format!("{name}: {e}"))?;
    let parsed = Wallpaper::parse(&text).map_err(|e| format!("{name}: {e}"))?;
    for w in &parsed.warnings {
        log::warn!("{name}: {w}");
    }
    Ok(parsed.wallpaper)
}

struct Loaded {
    wallpaper: Wallpaper,
    program: Option<Program>,
}

fn load(spec: &str, engine: &mut Option<Result<Engine, ScriptError>>) -> Result<Loaded, String> {
    let wallpaper = load_wallpaper(spec)?;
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

/// The daemon as the platform backend sees it.
struct Daemon {
    config_path: PathBuf,
    config: Config,
    on_battery: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    metrics: CellMetrics,
    views: HashMap<ScreenId, View>,
    /// Loaded wallpapers by `wallpaper` setting; cleared on every reload so
    /// edited files are read again.
    cache: HashMap<String, Result<Loaded, String>>,
    engine: Option<Result<Engine, ScriptError>>,
    start: Instant,
    last_report: Instant,
    watcher: Option<notify::RecommendedWatcher>,
}

impl Daemon {
    fn new(config_path: PathBuf, config: Config) -> Daemon {
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        Daemon {
            config_path,
            config,
            on_battery: power::on_battery(),
            tx,
            rx,
            metrics: Font::bundled().cell_metrics(),
            views: HashMap::new(),
            cache: HashMap::new(),
            engine: None,
            start: now,
            last_report: now,
            watcher: None,
        }
    }

    fn seconds(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.start).as_secs_f64()
    }

    fn prepare(&mut self, settings: &ScreenConfig) -> Prepared {
        let spec = &settings.wallpaper;
        let loaded = self
            .cache
            .entry(spec.clone())
            .or_insert_with(|| load(spec, &mut self.engine));
        let result = match loaded {
            Ok(w) => Prepared::new(&w.wallpaper, settings, w.program.as_ref())
                .map_err(|e| format!("{spec}: {e}")),
            Err(e) => Err(e.clone()),
        };
        result.unwrap_or_else(|e| {
            log::error!("{e}");
            Prepared::error(&e)
        })
    }

    fn describe(v: &View) {
        let w = &v.wallpaper;
        if w.is_script() {
            log::info!(
                "{}: showing {} (script, {} fps)",
                v.screen.name,
                w.name,
                w.fps
            );
        } else {
            log::info!(
                "{}: showing {} ({}, {} frame{})",
                v.screen.name,
                w.name,
                v.settings.fit,
                w.frames().len(),
                if w.frames().len() == 1 { "" } else { "s" }
            );
        }
    }

    fn reload(&mut self) {
        let config = match load_config(&self.config_path) {
            Ok(c) => c,
            Err(e) => {
                log::error!("{e}; keeping the previous settings");
                return;
            }
        };
        log::info!("settings reloaded");
        self.config = config;
        self.cache.clear();
        let ids: Vec<ScreenId> = self.views.keys().copied().collect();
        for id in ids {
            let name = self.views[&id].screen.name.clone();
            let settings = self.config.screen(&name);
            let prepared = self.prepare(&settings);
            let v = self.views.get_mut(&id).expect("listed above");
            v.set_wallpaper(settings, prepared);
            Self::describe(v);
        }
    }

    fn report(&mut self, now: Instant) {
        let secs = now.duration_since(self.last_report).as_secs_f64();
        if secs < REPORT_EVERY.as_secs_f64() {
            return;
        }
        self.last_report = now;
        let mut views: Vec<&mut View> = self.views.values_mut().collect();
        views.sort_by_key(|v| v.screen.id);
        for v in views {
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

impl Host for Daemon {
    fn started(&mut self, waker: Waker) {
        match watch::config(&self.config_path, self.tx.clone(), waker.clone()) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => log::warn!(
                "can't watch {} for changes ({e}); restart the daemon to apply edits",
                self.config_path.display()
            ),
        }
        watch::power(self.on_battery, self.tx.clone(), waker);
        if self.on_battery {
            log::info!("on battery");
        }
    }

    fn woken(&mut self) {
        let mut reload = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::ConfigChanged => reload = true,
                Msg::Battery(b) => {
                    self.on_battery = b;
                    log::info!("{}", if b { "on battery" } else { "on mains power" });
                }
            }
        }
        if reload {
            self.reload();
        }
    }

    fn mouse_mode(&self) -> MouseMode {
        self.config.mouse
    }

    fn renderer_mode(&self) -> RendererMode {
        self.config.renderer
    }

    fn redraw(&mut self, id: ScreenId) {
        if let Some(v) = self.views.get_mut(&id) {
            v.redraw();
        }
    }

    fn screen(&mut self, screen: &Screen) {
        if let Some(v) = self.views.get_mut(&screen.id) {
            v.set_screen(screen.clone());
            return;
        }
        let settings = self.config.screen(&screen.name);
        let prepared = self.prepare(&settings);
        let v = View::new(screen.clone(), settings, prepared, self.metrics);
        Self::describe(&v);
        self.views.insert(screen.id, v);
    }

    fn screen_removed(&mut self, id: ScreenId) {
        self.views.remove(&id);
    }

    fn covered(&mut self, id: ScreenId, covered: bool) {
        if let Some(v) = self.views.get_mut(&id) {
            v.set_covered(covered);
        }
    }

    fn pointer(&mut self, id: ScreenId, event: PointerEvent, now: Instant) {
        let t = self.seconds(now);
        if let Some(v) = self.views.get_mut(&id) {
            v.pointer(event, t);
        }
    }

    fn wants_keyboard(&self, id: ScreenId) -> bool {
        self.config.mouse != MouseMode::Off
            && self.views.get(&id).is_some_and(|v| {
                v.declares_keyboard() && self.config.keyboard.allows(&v.settings.wallpaper)
            })
    }

    fn keyboard(&mut self, id: ScreenId, event: KeyboardEvent) {
        if self.wants_keyboard(id)
            && let Some(v) = self.views.get_mut(&id)
        {
            v.keyboard(event);
        }
    }

    fn next_frame(&mut self, id: ScreenId, now: Instant) -> Option<Instant> {
        let t = self.seconds(now);
        let limit = self.config.fps_limit(self.on_battery);
        let pause = self.config.playback.pause_behind_fullscreen;
        let v = self.views.get(&id)?;
        v.next_frame(self.start, now, t, limit, pause && v.covered)
    }

    fn frame(&mut self, id: ScreenId, now: Instant) -> Option<Frame<'_>> {
        let t = self.seconds(now);
        Some(self.views.get_mut(&id)?.frame(now, t))
    }

    fn presented(&mut self, id: ScreenId, now: Instant) {
        if let Some(v) = self.views.get_mut(&id) {
            v.drawn += 1;
        }
        self.report(now);
    }
}

#[cfg(test)]
mod script_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_specs() {
        assert!(load_wallpaper("fire").is_ok());
        let e = load_wallpaper("lava").unwrap_err();
        assert!(e.contains("fire, moon, donut"), "{e}");
        let e = load_wallpaper("/nonexistent/x.asc").unwrap_err();
        assert!(e.starts_with("/nonexistent/x.asc: "), "{e}");
    }

    #[test]
    fn broken_config_names_file_and_line() {
        let dir = std::env::temp_dir().join(format!("asciimural-cfg-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "[playback]\nfps_cap = \"fast\"\n").unwrap();
        let e = load_config(&path).unwrap_err();
        assert!(e.contains("config.toml: line 2:"), "{e}");
        fs::remove_dir_all(dir).unwrap();
    }
}
