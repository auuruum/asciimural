//! The background process that owns the wallpaper. Closing the app never
//! stops it. The desktop backend runs on the main thread; settings, library
//! access, and socket traffic stay on their own threads.

pub mod budget;
mod control;
mod cost;
pub mod doctor;
mod import;
mod live;
mod notice;
pub mod scene;
mod server;
mod settings;
mod tray;
mod usage;
pub use usage::ProcessMeter;
mod watch;

pub use import::{Import, import};
pub use settings::{
    Source, library, load_source, load_wallpaper, resolve, revision, saved_gpu, set_wallpaper,
};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use asciimural_core::{CellMetrics, Config};
use asciimural_ipc::{Endpoint, Heavy, Profile, Renderer};
use asciimural_platform::{
    ActiveRenderer, Adapters, Drawn, Frame, GpuPreference, Host, KeyboardEvent, MouseMode,
    PointerEvent, RendererMode, Screen, ScreenGpu, ScreenId, Waker, notify::Urgency, power,
    process,
};
use asciimural_render_cpu::Font;

use control::{Control, Pending, Work};
use cost::{Meter, Verdict};
use live::{Live, Rate};
use notice::Notices;
use scene::View;
use settings::Settings;

type BoxError = Box<dyn std::error::Error>;

/// How often the measured frame rates are logged (at debug level).
const REPORT_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Settings file to use instead of the default one.
    pub config: Option<PathBuf>,
    /// A manager-spawned child must honor Quit received during startup.
    /// Explicit terminal and login starts leave this false.
    pub from_manager: bool,
}

pub(crate) enum Msg {
    View(Box<View>),
    Apply {
        config: Config,
        views: Vec<View>,
        done: Option<Pending>,
    },
    SettingsError(String),
    /// New views after a wallpaper file changed; the settings didn't.
    Views(Vec<View>),
    Pause(bool, Pending),
    Battery(bool),
    #[cfg(windows)]
    StopInstallation,
    /// An edited wallpaper file couldn't be loaded; screens showing it
    /// keep the previous version. `None` clears the warning.
    ReloadWarning {
        wallpaper: String,
        warning: Option<String>,
    },
}

/// The daemon could not start because another profile owns the desktop.
pub const DESKTOP_OWNED_EXIT: u8 = 3;
/// The daemon could not write to the selected portable data directory.
pub const PORTABLE_UNWRITABLE_EXIT: u8 = 4;

#[derive(Debug)]
struct PortableUnwritable(std::io::Error);

impl std::fmt::Display for PortableUnwritable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for PortableUnwritable {}

/// Exit statuses shared by the standalone daemon and the app's launcher.
pub fn failure_exit_code(error: &(dyn std::error::Error + 'static)) -> u8 {
    if matches!(
        error.downcast_ref(),
        Some(asciimural_platform::Error::DesktopOwned)
    ) {
        DESKTOP_OWNED_EXIT
    } else if error.is::<PortableUnwritable>() {
        PORTABLE_UNWRITABLE_EXIT
    } else {
        1
    }
}

/// Runs the daemon until Quit, desktop shutdown or an error.
pub fn run(opts: Options) -> Result<(), BoxError> {
    init_logging();
    let profile = Profile::current()?;
    if opts.from_manager && profile.endpoint().app_quit_requested() {
        return Ok(());
    }
    let desktop = asciimural_platform::Desktop::reserve()?;
    profile.prepare().map_err(PortableUnwritable)?;
    let path = opts.config.unwrap_or_else(|| profile.config().to_owned());
    let library = profile.library().to_owned();
    let endpoint = profile.endpoint().clone();
    let live = Arc::new(Live::new());
    let (work, inbox) = mpsc::channel();
    // Own the endpoint before touching the settings. Keep it until the
    // backend and the settings writer have both stopped.
    let _server = server::Server::start(endpoint.clone(), live.clone(), work.clone())
        .map_err(|e| format!("can't start local IPC: {e}"))?;
    // Quit may have arrived after the first check while the desktop or
    // listener was being prepared. Once bound, a live Quit uses IPC.
    if opts.from_manager && endpoint.app_quit_requested() {
        return Ok(());
    }
    let settings = Settings::open(path.clone()).map_err(|e| format!("{}: {e}", path.display()))?;
    log::info!("settings: {}", settings.path.display());
    #[cfg(windows)]
    let notices = {
        let work = work.clone();
        Notices::new(move |notification| {
            work.send(Work::Notice(notification))
                .map_err(|error| error.to_string())
        })
    };
    #[cfg(not(windows))]
    let notices = Notices::new(|notification| {
        asciimural_platform::notify::send(notification);
        Ok(())
    });
    let mut daemon =
        Daemon::new(settings, library, endpoint, live, work, inbox).portable(profile.portable());
    daemon.notices = notices;
    #[cfg(windows)]
    if !profile.portable() {
        daemon.installed_exe = Some(profile.executable().to_owned());
    }
    desktop.run(Box::new(daemon))?;
    Ok(())
}

fn init_logging() {
    // The tray's D-Bus library logs every call at info.
    let env = env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn");
    let _ = env_logger::Builder::from_env(env)
        .format_target(false)
        .try_init();
}

struct Output {
    screen: Screen,
    covered: bool,
    view: Option<View>,
    rate: Arc<Rate>,
    drawn: u32,
    meter: Meter,
    /// Nothing is scheduled to draw (paused or nothing moves).
    idle: bool,
    heavy: Option<Heavy>,
    renderer: Option<ActiveRenderer>,
    /// Why this screen can't use the GPU it was set to use.
    gpu_problem: Option<String>,
}

impl Output {
    fn mark_idle(&mut self, live: &Live) {
        // A later measurement window must not span the gap.
        if !self.idle {
            self.idle = true;
            self.meter.interrupt();
            live.idle(self.screen.id);
        }
    }

    fn usage(&self, limit: u32, software: bool, video_memory: u64) -> live::Usage {
        let target = self.view.as_ref().map_or(0.0, |v| {
            if v.shader_cells().is_some() {
                v.shader_fps()
            } else {
                v.fps()
            }
        });
        let (_, frame_cpu, frame_gpu) = self.meter.averages();
        live::Usage {
            fps_target: target.min(f64::from(limit)),
            cpu_share: self.meter.cpu_share(),
            frame_cpu,
            frame_gpu,
            software,
            video_memory,
        }
    }
}

/// The daemon as the platform backend sees it.
struct Daemon {
    config: Config,
    on_battery: bool,
    paused: bool,
    suspended: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    live: Arc<Live>,
    outputs: HashMap<ScreenId, Output>,
    work: Sender<Work>,
    startup: Option<(Settings, PathBuf, Endpoint, Receiver<Work>)>,
    /// Whether this copy runs a portable profile (login is not offered).
    portable: bool,
    control: Option<thread::JoinHandle<()>>,
    metrics: CellMetrics,
    start: Instant,
    last_report: Instant,
    watcher: Option<notify::RecommendedWatcher>,
    power_watch: Option<Sender<()>>,
    #[cfg(windows)]
    installed_exe: Option<PathBuf>,
    #[cfg(windows)]
    setup_stop: Option<asciimural_platform::installer::Listener>,
    #[cfg(windows)]
    uninstalling: bool,
    notices: Notices,
}

impl Daemon {
    fn portable(mut self, portable: bool) -> Self {
        self.portable = portable;
        self
    }

    fn new(
        settings: Settings,
        library: PathBuf,
        endpoint: Endpoint,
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
            suspended: false,
            tx,
            rx,
            live,
            outputs: HashMap::new(),
            work,
            startup: Some((settings, library, endpoint, inbox)),
            portable: false,
            control: None,
            metrics: Font::bundled().cell_metrics(),
            start: now,
            last_report: now,
            watcher: None,
            power_watch: None,
            #[cfg(windows)]
            installed_exe: None,
            #[cfg(windows)]
            setup_stop: None,
            #[cfg(windows)]
            uninstalling: false,
            notices: Notices::default(),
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
        // A still may never complete a second measurement window.
        self.live.usage(view.screen.id, live::Usage::default());
        output.view = Some(view);
        output.meter.reset();
        output.heavy = None;
        self.live.heavy(output.screen.id, None);
    }

    /// A screen finished a measurement window: report its cost, look for
    /// a heavy screen and keep shaders in budget.
    fn measured(&mut self, id: ScreenId, window: cost::Window) {
        let limit = self.config.fps_limit(self.on_battery);
        let Some(output) = self.outputs.get_mut(&id) else {
            return;
        };
        let mode = self.config.renderer_for(output.screen.settings_key());
        if let Some(view) = output.view.as_mut()
            && let Some(cells) = view.shader_cells()
            && !view.wallpaper.is_error()
        {
            let at_minimum = view.effective_shader_fps(limit) <= scene::MIN_SHADER_FPS;
            match output.meter.guard(&window, cells, at_minimum) {
                Verdict::Fine => {}
                Verdict::SlowDown(why) => {
                    view.slow_down(limit);
                    let message = format!(
                        "{} is too slow here: {why}; lowered to {:.0} fps. Lower the frame rate in Customize or choose a lighter wallpaper.",
                        view.wallpaper.name,
                        view.effective_shader_fps(limit)
                    );
                    log::warn!("{}: {message}", output.screen.name);
                    view.set_warning(Some(message));
                    // Status shows it now, even if drawing pauses next.
                    if view.take_wallpaper_changed() {
                        self.live.wallpaper(id, view.status());
                    }
                    self.notices.budget(view, false);
                }
                Verdict::Stop(why) => {
                    let message = format!(
                        "this shader is too slow for this screen: {why}. Lower the frame rate in Customize or choose a lighter wallpaper."
                    );
                    view.fail(&message);
                    if view.take_wallpaper_changed() {
                        self.live.wallpaper(id, view.status());
                    }
                    // The stopped shader's cost is gone; the error
                    // wallpaper's first draw reports its own.
                    output.meter.reset();
                    output.heavy = None;
                    self.live.heavy(id, None);
                    self.live.usage(id, live::Usage::default());
                    self.notices.budget(view, true);
                    return;
                }
            }
        }
        let heavy = output.meter.heavy(mode);
        if heavy != output.heavy {
            if let Some(h) = &heavy
                && let Some(view) = &output.view
            {
                log::warn!("{}: heavy screen: {}", output.screen.name, h.detail);
                self.notices.once(
                    view,
                    Urgency::Normal,
                    format!("Heavy wallpaper on {}", output.screen.name),
                    format!(
                        "See asciimural → Screens. {}",
                        heavy_advice(h, output.gpu_problem.as_deref())
                    ),
                );
            }
            output.heavy = heavy.clone();
            self.live.heavy(id, heavy);
        }
        self.live.usage(
            id,
            output.usage(limit, window.software, window.video_memory),
        );
    }
}

impl Daemon {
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

/// Samples the process's CPU time once per [`cost::WINDOW`], drawing or
/// not, so `resources` always averages the last ten seconds. Stops with
/// the daemon.
fn sample_process_cpu(live: std::sync::Weak<Live>) {
    let spawned = thread::Builder::new()
        .name("cpu-sample".into())
        .spawn(move || {
            while let Some(live) = live.upgrade() {
                live.process_cpu(Instant::now(), process::cpu_time());
                drop(live);
                thread::sleep(cost::WINDOW);
            }
        });
    if let Err(e) = spawned {
        log::warn!("can't sample CPU use: {e}");
    }
}

/// What to tell the user about a heavy screen.
fn heavy_advice(h: &Heavy, gpu_problem: Option<&str>) -> String {
    use asciimural_ipc::HeavyReason::*;
    match h.reason {
        SoftwareNoGpu if let Some(why) = gpu_problem => format!(
            "{}. The shader runs on the CPU because the GPU can't: {why}. Choose another GPU in Settings or pick a lighter wallpaper.",
            h.detail
        ),
        SoftwareNoGpu => format!(
            "{}. The shader runs on the CPU because no GPU works here; check the GPU driver or pick a lighter wallpaper.",
            h.detail
        ),
        SoftwareChosen => format!(
            "{}. The shader runs on the CPU because renderer = \"cpu\"; set renderer = \"auto\" to use the GPU.",
            h.detail
        ),
        SlowShader => format!(
            "{}. Pick a lighter wallpaper or lower its settings.",
            h.detail
        ),
        Busy => format!(
            "Drawing it takes {}. A larger character size or a lower frame rate helps.",
            h.detail
        ),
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
        let (settings, library, endpoint, inbox) =
            self.startup.take().expect("Host::started runs once");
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
            tray::Tray::new(endpoint, self.live.clone(), waker.clone(), self.portable),
        )
        .watch_files(self.work.clone());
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
        #[cfg(windows)]
        if let Some(exe) = self.installed_exe.take() {
            let (tx, wake) = (self.tx.clone(), waker.clone());
            match asciimural_platform::installer::listen(&exe, move || {
                let _ = tx.send(Msg::StopInstallation);
                wake.wake();
            }) {
                Ok(listener) => self.setup_stop = Some(listener),
                Err(e) => log::warn!("quit the daemon manually before uninstalling: {e}"),
            }
        }
        self.power_watch = Some(watch::power(self.on_battery, self.tx.clone(), waker));
        sample_process_cpu(Arc::downgrade(&self.live));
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
                Msg::Views(views) => {
                    for view in views {
                        self.install(view);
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
                // Unlike tray Quit, do not stop a different build's manager
                // just because it is subscribed to this profile.
                #[cfg(windows)]
                Msg::StopInstallation => self.uninstalling = true,
                Msg::Battery(b) => {
                    self.on_battery = b;
                    log::info!("{}", if b { "on battery" } else { "on mains power" });
                }
                Msg::ReloadWarning { wallpaper, warning } => {
                    for output in self.outputs.values_mut() {
                        // A screen already showing an error (its renderer
                        // failed) has no working version to keep: its error
                        // stays the message.
                        if let Some(view) = output.view.as_mut()
                            && view.settings.wallpaper == wallpaper
                            && !view.wallpaper.is_error()
                        {
                            view.set_warning(warning.clone());
                            self.live.reloaded(output.screen.id, view.status());
                            if warning.is_some() {
                                self.notices.reload_rejected(view);
                            }
                        }
                    }
                }
            }
        }
    }

    fn should_quit(&self) -> bool {
        #[cfg(windows)]
        if self.uninstalling {
            return true;
        }
        self.live.quitting()
    }

    fn suspended(&mut self, suspended: bool) {
        if self.suspended == suspended {
            return;
        }
        self.suspended = suspended;
        if !suspended {
            return;
        }
        for output in self.outputs.values_mut() {
            output.rate.clear();
            output.mark_idle(&self.live);
            if let Some(view) = &mut output.view {
                view.clear_input();
            }
        }
    }

    fn mouse_mode(&self) -> MouseMode {
        if self.suspended {
            MouseMode::Off
        } else {
            self.config.mouse
        }
    }

    fn renderer_mode(&self, id: ScreenId) -> RendererMode {
        match self.outputs.get(&id) {
            Some(o) => self.config.renderer_for(o.screen.settings_key()),
            None => self.config.renderer,
        }
    }

    fn gpu_preference(&self) -> &GpuPreference {
        &self.config.gpu
    }

    fn gpu_changed(&mut self, id: ScreenId, gpu: ScreenGpu) {
        let (gpu, problem) = match gpu {
            ScreenGpu::Unused => (None, None),
            ScreenGpu::Used(gpu) => (Some(gpu), None),
            ScreenGpu::Unavailable(reason) => (None, Some(reason)),
        };
        if let Some(output) = self.outputs.get_mut(&id) {
            output.gpu_problem.clone_from(&problem);
        }
        self.live.gpu(id, gpu, problem);
    }

    fn shows_shader(&self, id: ScreenId) -> bool {
        self.outputs
            .get(&id)
            .and_then(|o| o.view.as_ref())
            .is_some_and(|v| v.shader_cells().is_some())
    }

    fn wallpaper_failed(&mut self, id: ScreenId, message: &str) {
        let Some(view) = self
            .outputs
            .get_mut(&id)
            .and_then(|output| output.view.as_mut())
        else {
            return;
        };
        view.fail(message);
        self.live.wallpaper(id, view.status());
        self.notices.failure(view);
    }

    fn adapters(&mut self, adapters: Adapters) {
        if let Some(gpu) = &adapters.gpu {
            log::info!("GPU in use: {gpu}");
        }
        self.live.adapters(adapters);
    }

    fn renderer_changed(&mut self, id: ScreenId, renderer: Option<ActiveRenderer>) {
        if let Some(o) = self.outputs.get_mut(&id) {
            o.renderer = renderer;
            o.meter.reset();
            o.heavy = None;
            self.live.heavy(id, None);
            self.live.usage(id, live::Usage::default());
        }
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

    fn desktop_error(&mut self, message: Option<&str>) {
        if let Some(message) = message {
            log::warn!("{message}");
        }
        self.live.desktop_error(message);
    }

    fn screen(&mut self, screen: &Screen) {
        let rate = self.live.screen(screen);
        let output = self.outputs.entry(screen.id).or_insert_with(|| Output {
            screen: screen.clone(),
            covered: false,
            view: None,
            rate,
            drawn: 0,
            meter: Meter::default(),
            idle: false,
            heavy: None,
            renderer: None,
            gpu_problem: None,
        });
        output.screen.clone_from(screen);
        if let Some(v) = output.view.as_mut() {
            let cells = v.shader_cells();
            v.set_screen(screen.clone());
            // The guard's budget depends on the grid: measure it afresh.
            if v.shader_cells() != cells {
                output.meter.interrupt();
            }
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
        if self.suspended {
            return;
        }
        let t = self.seconds(now);
        if let Some(v) = self.view_mut(id) {
            v.pointer(event, t);
        }
    }

    fn wants_keyboard(&self, id: ScreenId) -> bool {
        !cfg!(windows)
            && self.mouse_mode() != MouseMode::Off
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
        let output = self.outputs.get_mut(&id)?;
        let paused = self.suspended
            || self.paused
            || (self.config.playback.pause_behind_fullscreen && output.covered);
        let next = output
            .view
            .as_ref()?
            .next_frame(self.start, now, t, limit, paused);
        if next.is_none() {
            output.mark_idle(&self.live);
        }
        next
    }

    fn frame(&mut self, id: ScreenId, now: Instant) -> Option<Frame<'_>> {
        if self.suspended {
            return None;
        }
        let t = self.seconds(now);
        Some(self.view_mut(id)?.frame(now, t))
    }

    fn shown(&mut self, id: ScreenId, now: Instant, drawn: Drawn) {
        let mut window = None;
        if let Some(output) = self.outputs.get_mut(&id) {
            if let Some(view) = &mut output.view
                && view.take_wallpaper_changed()
            {
                let status = view.status();
                let (failed, warned) = (status.error, status.warning.is_some());
                // Publish first so the app has the reason if the user opens
                // Screens from a warning. A prepared view alone isn't playback.
                self.live.wallpaper(id, status);
                if failed {
                    self.notices.failure(view);
                } else if warned {
                    self.notices.reload_rejected(view);
                }
            }
            output.idle = false;
            if drawn.presented {
                output.rate.presented(now);
                output.drawn += 1;
            }
            if output.meter.starting() {
                // Report the renderer and allocations even for a still that
                // will never complete a full measurement window.
                let limit = self.config.fps_limit(self.on_battery);
                self.live
                    .usage(id, output.usage(limit, drawn.software, drawn.video_memory));
            }
            window = output.meter.record(&drawn, now);
        }
        if let Some(w) = window {
            self.measured(id, w);
        }
        if drawn.presented {
            self.report(now);
        }
    }
}

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod ipc_tests;
#[cfg(test)]
mod script_tests;
