//! The app's view of the daemon. A background thread keeps one event
//! subscription open, sends commands on short-lived connections, and loads
//! library wallpapers; the UI thread only reads the results.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use asciimural_core::asc::Content;
use asciimural_core::config::GpuPreference;
use asciimural_core::{Config, Wallpaper, builtin};
use asciimural_ipc::{
    Client, ClientError, Endpoint, ErrorCode, Event, LibraryEntry, Profile, Request, Response,
    Status,
};
use asciimural_script::{Engine, Program};
use egui::Color32;
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

type ChildExit = oneshot::Receiver<std::io::Result<std::process::ExitStatus>>;

use crate::edit::{self, Edit};
use crate::theme;

/// How often to look for a daemon that isn't running.
const RETRY: Duration = Duration::from_secs(1);
/// How long after the last change in the library folder it is listed again:
/// editors write in steps, and a half-written file isn't a wallpaper.
const LIBRARY_SETTLE: Duration = Duration::from_millis(200);
/// Measurements older than this aren't shown any more.
const STALE: Duration = Duration::from_secs(5);
const STARTUP_DEADLINE: Duration = Duration::from_secs(10);
/// Attempts at an edit when the file keeps changing underneath it.
const EDIT_ATTEMPTS: usize = 3;

/// A library wallpaper, loaded for previews.
#[derive(Clone)]
pub struct Entry {
    /// Title from the wallpaper's header.
    pub name: String,
    /// The `wallpaper` setting that selects it.
    pub spec: String,
    pub builtin: bool,
    pub wallpaper: Arc<Wallpaper>,
    /// Compiled once, started per preview.
    pub program: Option<Program>,
    /// A shader wallpaper's compiled shader.
    pub shader: Option<Arc<asciimural_shader::Program>>,
    pub accent: Color32,
}

impl Entry {
    /// A bundled wallpaper for a preview (scripts use the background loader).
    pub fn new(spec: String, builtin: bool, wallpaper: Wallpaper) -> Entry {
        let shader = wallpaper
            .shader()
            .and_then(|_| asciimural_shader::Program::compile(&wallpaper).ok())
            .map(Arc::new);
        Entry::with_program(spec, builtin, wallpaper, None, shader)
    }

    fn with_program(
        spec: String,
        builtin: bool,
        wallpaper: Wallpaper,
        program: Option<Program>,
        shader: Option<Arc<asciimural_shader::Program>>,
    ) -> Entry {
        Entry {
            accent: theme::accent(wallpaper.accent()),
            name: wallpaper.meta.name.clone(),
            spec,
            builtin,
            wallpaper: Arc::new(wallpaper),
            program,
            shader,
        }
    }

    /// A shader's param values from `config` (defaults where unset).
    pub fn params(&self, config: &Config) -> Vec<asciimural_core::asc::ParamValue> {
        self.params_as(config, &self.spec)
    }

    /// Parameter values saved under the `wallpaper` setting `spec`. The
    /// entry found for a selection may be keyed differently (an absolute
    /// path for a `~/` selection); values belong to the selection.
    pub fn params_as(&self, config: &Config, spec: &str) -> Vec<asciimural_core::asc::ParamValue> {
        match &self.shader {
            Some(s) => asciimural_core::asc::resolve_values(&s.params, config.params_for(spec)).0,
            None => Vec::new(),
        }
    }
}

/// Whether the app can reach the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Up,
    /// Not running (or unreachable), with the reason.
    Down(String),
}

impl Link {
    /// Only absence permits a new daemon, never an occupied endpoint.
    pub fn can_start(&self) -> bool {
        matches!(self, Self::Down(reason) if reason == "not running" || reason == "the daemon stopped")
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Connecting => "connecting",
            Self::Up => "running",
            Self::Down(_) if self.can_start() => "not running",
            Self::Down(reason) if reason.starts_with("daemon busy") => "daemon busy",
            Self::Down(reason) if reason.starts_with("Access denied") => "access denied",
            Self::Down(reason) if reason.contains("version mismatch") => "incompatible daemon",
            Self::Down(_) => "daemon unavailable",
        }
    }
}

/// What the app asks the background thread to do.
#[derive(Clone, Debug)]
pub enum Command {
    Request(Request),
    Edit(Edit),
    /// Reload the library (after an import).
    Relist,
    /// Start the daemon.
    Start,
}

impl Command {
    fn edits_settings(&self) -> bool {
        matches!(self, Self::Edit(_) | Self::Request(Request::Set { .. }))
    }

    fn patch(&self, text: &str, status: &Status) -> Result<String, String> {
        match self {
            Self::Edit(e) => edit::apply(text, e),
            Self::Request(Request::Set {
                wallpaper, screen, ..
            }) => asciimural_daemon::set_wallpaper(text, wallpaper, screen.as_deref(), |name| {
                status.screens.iter().any(|s| s.name == name)
            })
            .map_err(|e| e.to_string()),
            _ => unreachable!("only settings edits are queued for replay"),
        }
    }
}

enum Update {
    Link(Link),
    Status(Status),
    Resources(
        asciimural_ipc::Resources,
        Option<asciimural_ipc::ProcessUsage>,
    ),
    Event(Event),
    Settings {
        toml: String,
        disk_error: Option<String>,
    },
    EditFinished(Result<(), String>),
    Library(Vec<Entry>),
    Active(Entry),
    StartFailed(String),
    Failed(String),
    Activate(String),
}

/// The daemon's state as last reported, plus the loaded library.
pub struct Remote {
    pub(crate) profile: Option<Profile>,
    pub(crate) activation_token: Option<String>,
    pub link: Link,
    pub status: Status,
    pub resources: Option<asciimural_ipc::Resources>,
    pub app_usage: Option<asciimural_ipc::ProcessUsage>,
    sampled: Option<std::time::Instant>,
    /// When `resources` arrived.
    measured: Option<std::time::Instant>,
    // The worker processes writes in order. Only its explicit replies
    // retire edits; a settings snapshot may predate any of them.
    confirmed: String,
    pending: VecDeque<Command>,
    /// Confirmed settings with outstanding edits applied optimistically.
    pub settings: String,
    pub config: Config,
    /// Why the file on disk isn't in use, if it's broken.
    pub disk_error: Option<String>,
    pub library: Vec<Entry>,
    /// A file selected from the CLI need not be in the library.
    active: Vec<Entry>,
    requested: HashSet<String>,
    /// Failed launch, kept visible during offline reconnects.
    pub start_failure: Option<String>,
    /// The last command that failed, for the header.
    pub notice: Option<String>,
    /// Commands sent, kept only without a background thread (tests).
    pub sent: Vec<Command>,
    tx: Option<tokio_mpsc::UnboundedSender<Command>>,
    rx: Option<mpsc::Receiver<Update>>,
}

impl Remote {
    /// Connects in the background; `ctx` is repainted when news arrives.
    pub fn connect(ctx: egui::Context, profile: Profile) -> Remote {
        Self::connect_with(ctx, profile, launch_daemon)
    }

    fn connect_with(
        ctx: egui::Context,
        profile: Profile,
        launch: impl AsyncFn(&Endpoint) -> Result<Option<ChildExit>, String> + Send + 'static,
    ) -> Remote {
        let paths = profile.clone();
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("daemon-link".into())
            .spawn(move || {
                let notify = Notify { tx, ctx };
                let _signals = watch_app(paths.endpoint(), notify.clone())
                    .map_err(|e| log::warn!("can't watch app activation: {e}"));
                let result = worker(
                    paths.endpoint(),
                    paths.library(),
                    paths.config(),
                    &notify,
                    cmd_rx,
                    launch,
                );
                if let Err(e) = result {
                    notify.send(Update::Link(Link::Down(e)));
                }
            });
        let mut remote = Remote::empty();
        remote.profile = Some(profile);
        match spawned {
            Ok(_) => {
                remote.tx = Some(cmd_tx);
                remote.rx = Some(rx);
            }
            Err(e) => remote.link = Link::Down(format!("can't start: {e}")),
        }
        remote
    }

    /// A fixed state with no daemon behind it (tests).
    pub fn fixed(status: Status, settings: &str, library: Vec<Entry>) -> Remote {
        let mut remote = Remote::empty();
        remote.link = Link::Up;
        remote.status = status;
        remote.set_settings(settings.to_owned(), None);
        remote.library = library;
        remote
    }

    fn empty() -> Remote {
        Remote {
            profile: None,
            activation_token: None,
            link: Link::Connecting,
            resources: None,
            app_usage: None,
            sampled: None,
            measured: None,
            status: Status {
                desktop_error: None,
                paused: false,
                screens: Vec::new(),
            },
            confirmed: Config::STARTER.to_owned(),
            pending: VecDeque::new(),
            settings: Config::STARTER.to_owned(),
            config: Config::default(),
            disk_error: None,
            library: Vec::new(),
            active: Vec::new(),
            requested: HashSet::new(),
            start_failure: None,
            notice: None,
            sent: Vec::new(),
            tx: None,
            rx: None,
        }
    }

    /// Takes in everything the background thread found since last frame.
    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        let updates: Vec<Update> = rx.try_iter().collect();
        let mut sync_previews = false;
        for update in updates {
            sync_previews |= !matches!(
                update,
                Update::Resources(..) | Update::Event(Event::Fps { .. }) | Update::Failed(_)
            );
            match update {
                Update::Link(link) => {
                    if link != Link::Up {
                        self.status.screens.clear();
                        self.status.desktop_error = None;
                        self.active.clear();
                        self.requested.clear();
                        self.resources = None;
                        self.app_usage = None;
                        self.measured = None;
                        self.sampled = None;
                        self.status.paused = false;
                    }
                    if matches!(link, Link::Up | Link::Connecting) {
                        self.start_failure = None;
                    }
                    self.link = link;
                }
                Update::Status(status) => self.status = status,
                Update::Resources(resources, app) => {
                    self.resources = Some(resources);
                    self.measured = Some(std::time::Instant::now());
                    self.app_usage = app;
                }
                Update::Event(event) => self.event(event),
                Update::Settings { toml, disk_error } => self.set_settings(toml, disk_error),
                Update::EditFinished(result) => self.finish_edit(result),
                Update::Library(entries) => self.library = entries,
                Update::Active(entry) => {
                    if let Some(old) = self.library.iter_mut().find(|e| e.spec == entry.spec) {
                        *old = entry.clone();
                    }
                    self.active.retain(|e| e.spec != entry.spec);
                    self.active.push(entry);
                }
                Update::StartFailed(message) if !self.is_up() => {
                    self.start_failure = Some(message);
                }
                Update::StartFailed(_) => {}
                Update::Failed(message) => self.notice = Some(message),
                Update::Activate(token) => self.activation_token = Some(token),
            }
        }
        if sync_previews {
            self.sync_previews();
        }
    }

    pub(crate) fn entry(&self, spec: &str) -> Option<&Entry> {
        self.active.iter().find(|e| e.spec == spec).or_else(|| {
            self.library
                .iter()
                .find(|e| crate::app::same_spec(&e.spec, spec))
        })
    }

    pub(crate) fn look(
        &self,
        screen: &asciimural_ipc::ScreenStatus,
    ) -> asciimural_core::config::ScreenConfig {
        if screen.assignment_warning.is_some() {
            self.config.default_screen.clone()
        } else {
            self.config.screen(&screen.name)
        }
    }

    fn sync_previews(&mut self) {
        let assigned: HashSet<_> = self
            .status
            .screens
            .iter()
            .map(|s| self.look(s).wallpaper)
            .collect();
        let presented = |spec: &str| {
            self.status
                .screens
                .iter()
                .any(|s| s.wallpaper.as_ref().is_some_and(|w| w.selection == spec))
        };
        self.active
            .retain(|e| assigned.contains(&e.spec) || presented(&e.spec));
        self.requested.retain(|spec| assigned.contains(spec));

        // A paused or covered screen may never emit WallpaperChanged.
        // Ask for the daemon's accepted source even before the first frame.
        let Some(tx) = &self.tx else { return };
        for spec in assigned {
            if !presented(&spec)
                && !builtin::names().any(|n| n == spec)
                && self.entry(&spec).is_none()
                && self.requested.insert(spec.clone())
            {
                let _ = tx.send(Command::Request(Request::Source { wallpaper: spec }));
            }
        }
    }

    fn set_settings(&mut self, toml: String, disk_error: Option<String>) {
        self.disk_error = disk_error;
        // A broken local file during reconnect isn't a new rollback point.
        if self.disk_error.is_none() || Config::parse(&toml).is_ok() {
            self.confirmed = toml;
            self.replay();
        }
    }

    fn replay(&mut self) {
        let mut text = self.confirmed.clone();
        for edit in &self.pending {
            if let Ok(next) = edit.patch(&text, &self.status) {
                text = next;
            }
        }
        self.show_settings(text);
    }

    fn show_settings(&mut self, text: String) {
        if let Ok(parsed) = Config::parse(&text) {
            self.config = parsed.config;
        }
        self.settings = text;
    }

    fn finish_edit(&mut self, result: Result<(), String>) {
        let Some(edit) = self.pending.pop_front() else {
            return;
        };
        match result {
            Ok(()) => {
                if let Ok(text) = edit.patch(&self.confirmed, &self.status) {
                    self.confirmed = text;
                }
            }
            Err(message) => {
                self.notice = Some(message);
                self.replay();
            }
        }
    }

    fn event(&mut self, event: Event) {
        let screens = &mut self.status.screens;
        match event {
            Event::ScreenAdded { screen } | Event::ScreenChanged { screen } => {
                self.status.desktop_error = None;
                match screens.iter_mut().find(|s| s.id == screen.id) {
                    Some(s) => *s = screen,
                    None => screens.push(screen),
                }
            }
            Event::ScreenRemoved { id } => {
                screens.retain(|s| s.id != id);
                if let Some(resources) = &mut self.resources {
                    resources.screens.retain(|s| s.id != id);
                }
            }
            Event::WallpaperChanged { id, wallpaper } => {
                if let Some(s) = screens.iter_mut().find(|s| s.id == id) {
                    s.wallpaper = Some(wallpaper);
                }
            }
            Event::RendererChanged { id, renderer } => {
                if let Some(s) = screens.iter_mut().find(|s| s.id == id) {
                    s.renderer = renderer;
                }
            }
            Event::Fps { id, fps } => {
                if let Some(s) = screens.iter_mut().find(|s| s.id == id) {
                    s.fps = fps;
                }
            }
            Event::PlaybackChanged { paused } => self.status.paused = paused,
            Event::SettingsChanged { .. } | Event::Quit => {}
        }
    }

    /// Sends `command`. Edits apply to the local copy at once, so the
    /// controls never lag behind a click.
    pub fn send(&mut self, command: Command) {
        self.notice = None;
        let patch = if command.edits_settings() {
            match command.patch(&self.settings, &self.status) {
                Ok(text) => Some(text),
                Err(message) => {
                    self.notice = Some(message);
                    return;
                }
            }
        } else {
            None
        };
        match &self.tx {
            Some(tx) => {
                if tx.send(command.clone()).is_err() {
                    self.notice = Some("the daemon connection closed".into());
                    return;
                }
            }
            None => self.sent.push(command.clone()),
        }
        if let Some(text) = patch {
            self.pending.push_back(command);
            self.show_settings(text);
        } else {
            match command {
                Command::Request(Request::Pause) => self.status.paused = true,
                Command::Request(Request::Resume) => self.status.paused = false,
                _ => {}
            }
        }
    }

    /// Called only from the visible Settings tab. Sample off the UI thread;
    /// polling must not clear an unrelated command error or change test state.
    pub fn refresh_resources(&mut self, ctx: &egui::Context) {
        if let Some(tx) = &self.tx
            && self.is_up()
        {
            // Settings was closed, or the daemon stopped answering: old
            // numbers would look like current ones.
            if self.measured.is_some_and(|t| t.elapsed() >= STALE) {
                self.resources = None;
                self.app_usage = None;
                self.measured = None;
            }
            if self.sampled.is_none_or(|t| t.elapsed() >= RETRY) {
                self.sampled = Some(std::time::Instant::now());
                let _ = tx.send(Command::Request(Request::Resources));
            }
            ctx.request_repaint_after(RETRY.saturating_sub(self.sampled.unwrap().elapsed()));
        }
    }

    pub fn is_up(&self) -> bool {
        self.link == Link::Up
    }
}

#[derive(Clone)]
struct Notify {
    tx: mpsc::Sender<Update>,
    ctx: egui::Context,
}

impl Notify {
    fn finished(&self, edits_settings: bool, result: Result<(), String>) {
        if edits_settings {
            self.send(Update::EditFinished(result));
        } else if let Err(message) = result {
            self.send(Update::Failed(message));
        }
    }

    fn send(&self, update: Update) {
        // Frame rates aren't shown anywhere; don't wake a hidden window
        // every second for them.
        let repaint = !matches!(update, Update::Event(Event::Fps { .. }));
        if self.tx.send(update).is_ok() && repaint {
            self.ctx.request_repaint();
        }
    }
}

/// Watches the library folder for imports from other processes.
struct LibraryWatch {
    watcher: notify::RecommendedWatcher,
    dir: PathBuf,
    /// The folder (or the symlink naming it) was replaced since the last
    /// [`LibraryWatch::rewatch`].
    replaced: Arc<AtomicBool>,
}

impl LibraryWatch {
    /// Re-registers the folder after it was replaced, so a symlink that now
    /// names another folder is followed. Call before relisting.
    fn rewatch(&mut self) {
        use notify::{RecursiveMode, Watcher};
        if self.replaced.swap(false, Ordering::AcqRel)
            && let Err(e) = self.watcher.watch(&self.dir, RecursiveMode::NonRecursive)
        {
            log::debug!("can't watch library yet: {e}");
        }
    }
}

/// Watch before the first list, including on a fresh install. A single
/// pending notification covers the whole burst of events from a rename.
fn watch_library(dir: &Path, changed: tokio_mpsc::Sender<()>) -> notify::Result<LibraryWatch> {
    use notify::{EventKind, RecursiveMode, Watcher};

    std::fs::create_dir_all(dir)?;
    let library = dir.to_owned();
    let replaced = Arc::new(AtomicBool::new(false));
    let flag = replaced.clone();
    let mut watcher = notify::RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| match event {
            Ok(event) if !matches!(event.kind, EventKind::Access(_)) => {
                let mut relevant = false;
                for p in &event.paths {
                    if p == &library {
                        flag.store(true, Ordering::Release);
                        relevant = true;
                    } else if p.parent() == Some(library.as_path())
                        && p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("asc"))
                    {
                        relevant = true;
                    }
                }
                if relevant {
                    let _ = changed.try_send(());
                }
            }
            Err(e) => log::warn!("can't watch library: {e}"),
            _ => {}
        },
        notify::Config::default().with_follow_symlinks(false),
    )?;
    // The app data directory reports wallpapers/ being replaced, without
    // following unrelated symlinks in it.
    watcher.watch(dir.parent().unwrap_or(dir), RecursiveMode::Recursive)?;
    // The folder itself is watched through a symlink, if it is one.
    watcher.watch(dir, RecursiveMode::NonRecursive)?;
    Ok(LibraryWatch {
        watcher,
        dir: dir.to_owned(),
        replaced,
    })
}

fn app_signals(endpoint: &Endpoint, notify: &Notify) {
    if endpoint.app_quit_requested() {
        notify.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        notify.ctx.request_repaint();
        return;
    }
    match endpoint.take_app_activation() {
        Ok(Some(token)) => {
            notify
                .ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(true));
            notify
                .ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            notify.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            notify.send(Update::Activate(token));
        }
        Ok(None) => {}
        Err(e) => log::warn!("can't read app activation: {e}"),
    }
}

fn watch_app(endpoint: &Endpoint, notify: Notify) -> Result<notify::RecommendedWatcher, String> {
    use notify::{RecursiveMode, Watcher};
    // Ensure the private directory exists before installing the watcher.
    app_signals(endpoint, &notify);
    let watched = endpoint.clone();
    let events = notify.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !matches!(event.kind, notify::EventKind::Access(_))
            && event.paths.iter().any(|path| {
                matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("app.activate" | "app.quit")
                )
            })
        {
            app_signals(&watched, &events);
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(
            endpoint.app_signals_directory(),
            RecursiveMode::NonRecursive,
        )
        .map_err(|e| e.to_string())?;
    app_signals(endpoint, &notify);
    Ok(watcher)
}

fn worker(
    endpoint: &Endpoint,
    library: &Path,
    config: &Path,
    notify: &Notify,
    mut commands: tokio_mpsc::UnboundedReceiver<Command>,
    launch: impl AsyncFn(&Endpoint) -> Result<Option<ChildExit>, String>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start: {e}"))?;
    let loader = Loader::start(notify.clone())?;
    let (changed, mut changes) = tokio_mpsc::channel(1);
    let mut watch = watch_library(library, changed)
        .map_err(|e| log::warn!("can't watch library: {e}"))
        .ok();
    let mut rewatch = move || {
        if let Some(w) = &mut watch {
            w.rewatch();
        }
    };
    let mut meter = asciimural_daemon::ProcessMeter::default();
    runtime.block_on(async {
        let mut listed_locally = false;
        // When the changed library folder is due to be listed again.
        let mut relist: Option<tokio::time::Instant> = None;
        let mut start = true;
        let mut starting: Option<(ChildExit, tokio::time::Instant)> = None;
        loop {
            let requested = std::mem::take(&mut start);
            let subscription = tokio::time::timeout(Duration::from_secs(3), async {
                Client::connect(endpoint).await?.subscribe().await
            })
            .await
            .unwrap_or(Err(ClientError::Timeout));
            // The previous daemon may have quit while we were reconnecting.
            if endpoint.app_quit_requested() {
                notify.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            match subscription {
                Ok((status, mut events)) => {
                    starting = None;
                    listed_locally = false;
                    fetch_settings(endpoint, notify).await;
                    notify.send(Update::Link(Link::Up));
                    // A host probe can finish after we subscribed, without
                    // ever producing a screen event. Refresh only while pending.
                    let mut probe = tokio::time::interval(RETRY);
                    let mut connected = status.screens.len();
                    let mut probing = cfg!(windows) && connected == 0 && status.desktop_error.is_none();
                    notify.send(Update::Status(status.clone()));
                    for w in status.screens.into_iter().filter_map(|s| s.wallpaper) {
                        active(endpoint, &loader, w).await;
                    }
                    list(endpoint, notify, &loader).await;
                    loop {
                        tokio::select! {
                            _ = probe.tick(), if probing => {
                                if let Ok(Response::Status { status }) = request(endpoint, Request::Status).await
                                    && status.desktop_error.is_some()
                                {
                                    probing = false;
                                    notify.send(Update::Status(status));
                                }
                            }
                            Some(()) = changes.recv() => {
                                relist = Some(tokio::time::Instant::now() + LIBRARY_SETTLE);
                            }
                            () = due(relist) => {
                                relist = None;
                                rewatch();
                                list(endpoint, notify, &loader).await;
                            }
                            event = events.next_event() => match event {
                                Ok(Event::Quit) => {
                                    notify.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    return;
                                }
                                Ok(event) => {
                                    match &event {
                                        Event::ScreenAdded { .. } => {
                                            connected += 1;
                                            probing = false;
                                        }
                                        Event::ScreenRemoved { .. } => {
                                            connected = connected.saturating_sub(1);
                                            probing = cfg!(windows) && connected == 0;
                                        }
                                        _ => {}
                                    }
                                    if matches!(event, Event::SettingsChanged { .. }) {
                                        fetch_settings(endpoint, notify).await;
                                    }
                                    if let Event::WallpaperChanged {id, wallpaper} = event {
                                        notify.send(Update::Event(Event::WallpaperChanged { id, wallpaper: wallpaper.clone() }));
                                        active(endpoint, &loader, wallpaper).await;
                                    } else {
                                        notify.send(Update::Event(event));
                                    }
                                }
                                Err(_) => break,
                            },
                            command = commands.recv() => match command {
                                Some(Command::Request(Request::Resources)) => {
                                    if let Ok(Response::Resources { resources }) = request(endpoint, Request::Resources).await {
                                        let app = Some(meter.sample_own());
                                        notify.send(Update::Resources(resources, app));
                                    }
                                }
                                Some(command) => run(endpoint, notify, &loader, command).await,
                                None => return,
                            },
                        }
                    }
                    notify.send(Update::Link(Link::Down("the daemon stopped".into())));
                }
                Err(e) => {
                    if !listed_locally {
                        listed_locally = true;
                        list_locally(library, notify, &loader);
                        read_settings_locally(config, notify);
                    }
                    let mut failure = None;
                    if let Some((child, deadline)) = &mut starting {
                        match child.try_recv() {
                            Ok(status) => {
                                starting = None;
                                failure = Some(start_failure(status).unwrap_or_else(||
                                    "The daemon exited before it could accept a connection.".into()));
                            }
                            Err(oneshot::error::TryRecvError::Closed) => {
                                starting = None;
                                failure = Some("Lost the daemon's startup status.".into());
                            }
                            Err(oneshot::error::TryRecvError::Empty) if tokio::time::Instant::now() >= *deadline => {
                                // Keep the child in flight: slow initialization is not
                                // permission to spawn (or kill) another process.
                                failure = Some("The daemon did not become ready. Run `asciimural status` to check it.".into());
                            }
                            Err(oneshot::error::TryRecvError::Empty) => {}
                        }
                    }
                    if requested && starting.is_none() && absent(&e) && !commands.is_closed() {
                        notify.send(Update::Link(Link::Connecting));
                        match launch(endpoint).await {
                            Ok(Some(child)) => {
                                starting = Some((child, tokio::time::Instant::now() + STARTUP_DEADLINE));
                                continue;
                            }
                            Ok(None) => continue, // A daemon appeared during the launch probe.
                            Err(error) => failure = Some(error),
                        }
                    }
                    if starting.is_none() {
                        notify.send(Update::Link(Link::Down(describe(&e))));
                    }
                    if let Some(error) = failure {
                        notify.send(Update::StartFailed(error));
                    }
                    tokio::select! {
                        () = tokio::time::sleep(RETRY) => {}
                        Some(()) = changes.recv() => {
                            relist = Some(tokio::time::Instant::now() + LIBRARY_SETTLE);
                        }
                        () = due(relist) => {
                            relist = None;
                            rewatch();
                            list_locally(library, notify, &loader);
                        }
                        command = commands.recv() => match command {
                            Some(Command::Start) => start = true,
                            Some(Command::Relist) => list_locally(library, notify, &loader),
                            Some(Command::Request(Request::Source { .. })) => {}
                            Some(command) => notify.finished(
                                command.edits_settings(),
                                Err("the daemon isn't running; start it first".into()),
                            ),
                            None => return,
                        },
                    }
                }
            }
        }
    });
    Ok(())
}

/// Waits until `at`, or forever without one.
async fn due(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn launch_daemon(endpoint: &Endpoint) -> Result<Option<ChildExit>, String> {
    asciimural_platform::manager::check_wallpaper().await?;
    if endpoint.app_quit_requested() {
        return Ok(None);
    }
    match Client::connect(endpoint).await {
        Ok(_) => return Ok(None),
        Err(e) if absent(&e) => {}
        Err(e) => return Err(describe(&e)),
    }
    if endpoint.app_quit_requested() {
        return Ok(None);
    }
    let (exited, child) = oneshot::channel();
    crate::autostart::start_daemon(move |status| {
        let _ = exited.send(status);
    })
    .map_err(|e| format!("Can't start the daemon: {e}"))?;
    Ok(Some(child))
}

fn absent(error: &ClientError) -> bool {
    matches!(error, ClientError::Connect(e) if matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    ))
}

fn start_failure(status: std::io::Result<std::process::ExitStatus>) -> Option<String> {
    let status = match status {
        Ok(status) => status,
        Err(e) => return Some(format!("Can't wait for the daemon: {e}")),
    };
    if status.success() {
        return None;
    }
    let error = match status.code().and_then(|code| u8::try_from(code).ok()) {
        Some(asciimural_daemon::DESKTOP_OWNED_EXIT) => {
            asciimural_platform::Error::DesktopOwned.to_string()
        }
        Some(asciimural_daemon::PORTABLE_UNWRITABLE_EXIT) => {
            "Portable data directory is not writable. Move the portable copy to a writable folder."
                .into()
        }
        _ => format!("The daemon exited ({status}). Run `asciimural daemon` for details."),
    };
    Some(error)
}

fn describe(e: &ClientError) -> String {
    match e {
        e if absent(e) => "not running".into(),
        ClientError::Rejected(failure) if failure.code == ErrorCode::Busy => {
            format!("daemon busy: {failure}")
        }
        ClientError::Connect(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            format!("Access denied to this profile's daemon: {e}")
        }
        other => other.to_string(),
    }
}

/// Loads the preview of a wallpaper on screen: the version the daemon
/// shows, which the file may no longer hold (a later save failed, or was
/// saved again since).
async fn active(endpoint: &Endpoint, loader: &Loader, w: asciimural_ipc::WallpaperStatus) {
    if !Loader::previews(&w) {
        return;
    }
    let text = source(endpoint, &w.selection).await;
    loader.active(w, text);
}

async fn source(endpoint: &Endpoint, spec: &str) -> Option<String> {
    let source = Request::Source {
        wallpaper: spec.to_owned(),
    };
    match request(endpoint, source).await {
        Ok(Response::Source { text }) => Some(text),
        // Too large to send, or an older daemon: read the file.
        _ => None,
    }
}

async fn request(endpoint: &Endpoint, request: Request) -> Result<Response, ClientError> {
    Client::connect(endpoint).await?.request(request).await
}

async fn run(endpoint: &Endpoint, notify: &Notify, loader: &Loader, command: Command) {
    let edits_settings = command.edits_settings();
    let playback = matches!(command, Command::Request(Request::Pause | Request::Resume));
    let result = match command {
        Command::Request(Request::Source { wallpaper }) => {
            let text = source(endpoint, &wallpaper).await;
            loader.send(Load::Active(wallpaper, text));
            return;
        }
        Command::Request(r) => match request(endpoint, r).await {
            Ok(Response::Ok) => Ok(()),
            Ok(_) => Err("unexpected reply from the daemon".into()),
            Err(e) => Err(e.to_string()),
        },
        Command::Edit(e) => edit_settings(endpoint, &e).await,
        Command::Relist => {
            list(endpoint, notify, loader).await;
            Ok(())
        }
        Command::Start => Ok(()),
    };
    let failed = result.is_err();
    notify.finished(edits_settings, result);
    if failed {
        fetch_settings(endpoint, notify).await;
    }
    // The button already shows the new state; go back to the real one.
    if failed
        && playback
        && let Ok(Response::Status { status }) = request(endpoint, Request::Status).await
    {
        let paused = status.paused;
        notify.send(Update::Event(Event::PlaybackChanged { paused }));
    }
}

/// Reads the settings, applies `edit` and writes them back, retrying when
/// someone else saved the file in between.
async fn edit_settings(endpoint: &Endpoint, e: &Edit) -> Result<(), String> {
    for _ in 0..EDIT_ATTEMPTS {
        let Response::Settings { toml, disk_error } = request(endpoint, Request::GetSettings)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Err("unexpected reply from the daemon".into());
        };
        if let Some(problem) = disk_error {
            return Err(format!("config.toml is broken; fix it first: {problem}"));
        }
        let new = edit::apply(&toml, e)?;
        if new == toml {
            return Ok(());
        }
        match request(
            endpoint,
            Request::SetSettings {
                expected: toml,
                toml: new,
            },
        )
        .await
        {
            Ok(Response::Ok) => return Ok(()),
            Ok(_) => return Err("unexpected reply from the daemon".into()),
            Err(ClientError::Rejected(f)) if f.code == ErrorCode::SettingsConflict => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("config.toml keeps changing; try again".into())
}

async fn fetch_settings(endpoint: &Endpoint, notify: &Notify) {
    if let Ok(Response::Settings { toml, disk_error }) =
        request(endpoint, Request::GetSettings).await
    {
        notify.send(Update::Settings { toml, disk_error });
    }
}

async fn list(endpoint: &Endpoint, notify: &Notify, loader: &Loader) {
    match request(endpoint, Request::List).await {
        Ok(Response::Library { wallpapers }) => loader.send(Load::Library(wallpapers)),
        Ok(_) => {}
        Err(e) => notify.send(Update::Failed(format!("can't list wallpapers: {e}"))),
    }
}

fn list_locally(library: &Path, notify: &Notify, loader: &Loader) {
    match asciimural_daemon::library(library) {
        Ok(entries) => loader.send(Load::Library(entries)),
        Err(e) => notify.send(Update::Failed(format!("can't list wallpapers: {e}"))),
    }
}

/// Shows the settings file read-only while the daemon is down.
fn read_settings_locally(path: &Path, notify: &Notify) {
    if let Ok(toml) = std::fs::read_to_string(path) {
        let disk_error = Config::parse(&toml).err().map(|e| e.to_string());
        notify.send(Update::Settings { toml, disk_error });
    }
}

/// One worker keeps expensive compiles off the IPC thread and delivers
/// repeated saves of the same wallpaper in order.
struct Loader(mpsc::Sender<Load>);

enum Load {
    Library(Vec<LibraryEntry>),
    /// A presented or assigned wallpaper, with its accepted text if known.
    Active(String, Option<String>),
}

impl Loader {
    fn start(notify: Notify) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                let mut engine = None;
                for job in rx {
                    let mut read = |spec: &str, builtin, text: Option<&str>| match load(
                        spec,
                        builtin,
                        text,
                        &mut engine,
                    ) {
                        Ok(entry) => Some(entry),
                        Err(message) => {
                            log::warn!("{spec}: {message}");
                            None
                        }
                    };
                    match job {
                        Load::Library(entries) => {
                            notify.send(Update::Library(
                                entries
                                    .into_iter()
                                    .filter_map(|e| read(&e.wallpaper, e.builtin, None))
                                    .collect(),
                            ));
                        }
                        Load::Active(spec, text) => {
                            if let Some(entry) = read(&spec, false, text.as_deref()) {
                                notify.send(Update::Active(entry));
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("can't start wallpaper loader: {e}"))?;
        Ok(Self(tx))
    }

    fn send(&self, job: Load) {
        let _ = self.0.send(job);
    }

    /// Whether `w` gets a preview of its own: not the error wallpaper (its
    /// last good preview stays) and not a built-in (the library has it).
    fn previews(w: &asciimural_ipc::WallpaperStatus) -> bool {
        !w.error && !builtin::names().any(|n| n == w.selection)
    }

    /// Loads the preview of `w` from `text`, or from its file.
    fn active(&self, w: asciimural_ipc::WallpaperStatus, text: Option<String>) {
        if !Self::previews(&w) {
            return;
        }
        self.send(Load::Active(w.selection, text));
    }
}

fn load(
    spec: &str,
    builtin: bool,
    text: Option<&str>,
    engine: &mut Option<Engine>,
) -> Result<Entry, String> {
    let wallpaper = if builtin {
        builtin::get(spec).ok_or("unknown built-in")?
    } else if let Some(text) = text {
        Wallpaper::parse(text)
            .map_err(|err| err.to_string())?
            .wallpaper
    } else {
        asciimural_daemon::load_wallpaper(spec)?
    };
    let program = match &wallpaper.content {
        Content::Script(s) => {
            if engine.is_none() {
                *engine = Some(Engine::new().map_err(|e| e.to_string())?);
            }
            let engine = engine.as_ref().expect("just made");
            Some(engine.compile(&s.wasm).map_err(|e| e.to_string())?)
        }
        _ => None,
    };
    let shader = match &wallpaper.content {
        Content::Shader(_) => Some(Arc::new(
            asciimural_shader::Program::compile(&wallpaper).map_err(|e| e.to_string())?,
        )),
        _ => None,
    };
    Ok(Entry::with_program(
        spec.to_owned(),
        builtin,
        wallpaper,
        program,
        shader,
    ))
}

/// Copies `.asc` files into the library folder `dir`. Returns how many
/// were added, or the added count and failures. A bad file doesn't discard
/// the rest of the drop. Files already there are left alone.
pub fn import(paths: &[PathBuf], dir: &Path, gpu: &GpuPreference) -> Result<usize, String> {
    let mut added = 0;
    let mut errors = Vec::new();
    for path in paths {
        match asciimural_daemon::import(path, dir, gpu) {
            Ok(result) => added += usize::from(result.added),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Ok(added)
    } else {
        Err(format!("Added {added} wallpapers; {}", errors.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asciimural_core::config::DEFAULT_WALLPAPER;

    fn scratch_profile() -> (tempfile::TempDir, Profile) {
        // Keep the portable socket below macOS's sockaddr_un path limit.
        #[cfg(unix)]
        let root = tempfile::tempdir_in("/tmp").unwrap();
        #[cfg(windows)]
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("asciimural");
        std::fs::write(&exe, "").unwrap();
        std::fs::write(root.path().join("portable.flag"), "").unwrap();
        let profile = Profile::for_executable(&exe, Some(root.path().join("ipc"))).unwrap();
        (root, profile)
    }

    #[test]
    fn relaunch_restores_the_offline_manager_without_starting_playback() {
        let (_root, profile) = scratch_profile();
        let endpoint = profile.endpoint().clone();
        let _app = endpoint.try_lock_app().unwrap().unwrap();
        let ctx = egui::Context::default();
        let mut remote = Remote::connect_with(ctx.clone(), profile, async |_| {
            Err("Desktop unavailable in this test".into())
        });
        endpoint.signal_app_activation("launch-token").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            remote.poll();
            let output = ctx.run_ui(Default::default(), |_| {});
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            let activated = commands.contains(&egui::ViewportCommand::Focus);
            if activated {
                assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
                assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
            }
            output.drop_without_applying_deltas();
            if activated {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no activation request"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn an_absent_daemon_is_started_once_then_can_be_retried_explicitly() {
        let (_root, profile) = scratch_profile();
        let (attempted, attempts) = mpsc::channel();
        let mut remote = Remote::connect_with(egui::Context::default(), profile, async move |_| {
            attempted.send(()).unwrap();
            Err("Native process example failure".into())
        });
        attempts.recv_timeout(Duration::from_secs(5)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            remote.poll();
            if remote.start_failure.as_deref() == Some("Native process example failure")
                && !remote.library.is_empty()
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no offline result");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            attempts.recv_timeout(RETRY * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        remote.send(Command::Start);
        attempts.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    async fn peer(endpoint: &Endpoint) -> tokio::task::JoinHandle<()> {
        use asciimural_ipc::{Lines, Message, RequestFrame, ServerFrame};
        let listener = endpoint.bind().await.unwrap();
        tokio::spawn(async move {
            let mut sessions = tokio::task::JoinSet::new();
            loop {
                let stream = listener.accept().await.unwrap();
                sessions.spawn(async move {
                    let mut lines = Lines::new(stream);
                    while let Ok(Some(line)) = lines.read().await {
                        let request = RequestFrame::decode(&line).unwrap();
                        let subscribed = matches!(request.request, Request::Subscribe);
                        let response = match request.request {
                            Request::Status | Request::Subscribe => Response::Status {
                                status: Status {
                                    desktop_error: None,
                                    paused: false,
                                    screens: vec![],
                                },
                            },
                            Request::GetSettings => Response::Settings {
                                toml: "[screens.default]\nwallpaper = 'moon'\n".into(),
                                disk_error: None,
                            },
                            Request::List => Response::Library { wallpapers: vec![] },
                            other => panic!("unexpected request: {other:?}"),
                        };
                        if lines
                            .write(&ServerFrame::new(
                                Some(request.id),
                                Message::Response { response },
                            ))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        if subscribed {
                            std::future::pending::<()>().await;
                        }
                    }
                });
            }
        })
    }

    async fn observe(remote: &mut Remote, condition: impl Fn(&Remote) -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                remote.poll();
                if condition(remote) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("manager state did not settle");
    }

    #[tokio::test]
    async fn reconnects_preserve_settings_and_never_restart_a_lost_daemon() {
        let (_root, profile) = scratch_profile();
        let endpoint = profile.endpoint().clone();
        let server = peer(&endpoint).await;
        let (attempted, attempts) = mpsc::channel();
        let mut remote = Remote::connect_with(egui::Context::default(), profile, async move |_| {
            attempted.send(()).unwrap();
            Err("Unexpected restart".into())
        });
        observe(&mut remote, |r| r.is_up()).await;
        assert_eq!(remote.config.default_screen.wallpaper, "moon");
        server.abort();
        let _ = server.await;
        observe(&mut remote, |r| matches!(r.link, Link::Down(_))).await;
        tokio::time::sleep(RETRY * 2).await;
        remote.poll();
        assert!(
            attempts.try_recv().is_err(),
            "reconnect started another daemon"
        );
        assert!(!remote.library.is_empty(), "offline previews were lost");
        let restarted = peer(&endpoint).await;
        observe(&mut remote, |r| r.is_up()).await;
        assert_eq!(remote.config.default_screen.wallpaper, "moon");
        drop(remote);
        assert!(matches!(
            Client::connect(&endpoint)
                .await
                .unwrap()
                .request(Request::Status)
                .await
                .unwrap(),
            Response::Status { .. }
        ));
        restarted.abort();
        let _ = restarted.await;
    }

    #[tokio::test]
    async fn a_busy_or_incompatible_daemon_is_not_a_start_candidate() {
        use asciimural_ipc::{Failure, Lines, Message, PROTOCOL_VERSION, ServerFrame};
        for (version, label) in [
            (PROTOCOL_VERSION, "daemon busy"),
            (PROTOCOL_VERSION + 1, "incompatible daemon"),
        ] {
            let (_root, profile) = scratch_profile();
            let listener = profile.endpoint().bind().await.unwrap();
            let (attempted, attempts) = mpsc::channel();
            let mut remote =
                Remote::connect_with(egui::Context::default(), profile, async move |_| {
                    attempted.send(()).unwrap();
                    Err("Unexpected launch".into())
                });
            let stream = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut lines = Lines::new(stream);
            assert!(lines.read().await.unwrap().is_some());
            let mut frame = ServerFrame::new(
                None,
                Message::Error {
                    error: Failure::new(ErrorCode::Busy, "try again shortly"),
                },
            );
            frame.version = version;
            lines.write(&frame).await.unwrap();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                remote.poll();
                if matches!(remote.link, Link::Down(_)) {
                    assert_eq!(remote.link.label(), label);
                    assert!(!remote.link.can_start());
                    assert!(attempts.try_recv().is_err());
                    break;
                }
                assert!(tokio::time::Instant::now() < deadline, "no offline result");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    #[tokio::test]
    async fn a_slow_startup_is_not_permission_to_launch_another_child() {
        let (_root, profile) = scratch_profile();
        let (spawned, attempts) = mpsc::channel();
        let mut remote = Remote::connect_with(egui::Context::default(), profile, async move |_| {
            let (pending, child) = oneshot::channel();
            spawned.send(pending).unwrap();
            Ok(Some(child))
        });
        let _still_starting = attempts.recv_timeout(Duration::from_secs(5)).unwrap();
        tokio::time::timeout(STARTUP_DEADLINE + Duration::from_secs(5), async {
            loop {
                remote.poll();
                if remote.start_failure.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            !remote.link.can_start(),
            "Start must stay disabled while the child is in flight"
        );
        remote.send(Command::Start);
        tokio::time::sleep(RETRY * 2).await;
        assert!(
            attempts.try_recv().is_err(),
            "slow startup caused a duplicate daemon"
        );
    }

    #[tokio::test]
    async fn an_exited_startup_child_keeps_the_library_open_and_reports_the_failure() {
        let (_root, profile) = scratch_profile();
        #[cfg(unix)]
        let status = {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(4 << 8)
        };
        #[cfg(windows)]
        let status = {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(4)
        };
        let (attempted, attempts) = mpsc::channel();
        let mut remote = Remote::connect_with(egui::Context::default(), profile, async move |_| {
            attempted.send(()).unwrap();
            let (exited, child) = oneshot::channel();
            exited.send(Ok(status)).unwrap();
            Ok(Some(child))
        });
        observe(&mut remote, |r| {
            r.start_failure.is_some() && !r.library.is_empty()
        })
        .await;
        assert_eq!(
            remote.start_failure.as_deref(),
            Some(
                "Portable data directory is not writable. Move the portable copy to a writable folder."
            )
        );
        assert!(remote.link.can_start());
        attempts.try_recv().unwrap();
        tokio::time::sleep(RETRY * 2).await;
        assert!(
            attempts.try_recv().is_err(),
            "failed startup was automatically retried"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_denied_endpoint_is_not_reported_as_an_absent_daemon() {
        let (root, profile) = scratch_profile();
        let _app = profile.endpoint().try_lock_app().unwrap().unwrap();
        let runtime = std::fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_dir())
            .unwrap();
        std::fs::write(runtime.join("ipc.sock"), "not a socket").unwrap();

        let mut remote = Remote::connect(egui::Context::default(), profile);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            remote.poll();
            if let Link::Down(reason) = &remote.link {
                assert!(reason.contains("denied"), "{reason}");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no connection result");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn set(wallpaper: &str, screen: Option<&str>) -> Command {
        Command::Request(Request::Set {
            wallpaper: wallpaper.into(),
            screen: screen.map(str::to_owned),
            checked: None,
        })
    }

    #[test]
    fn stale_settings_keep_newer_choices_and_rejections_only_undo_the_failed_edit() {
        let mut remote = Remote::empty();
        let (tx, rx) = mpsc::channel();
        remote.rx = Some(rx);
        remote.send(set("planet", Some("DP-1")));
        remote.send(set("donut", Some("DP-1")));
        tx.send(Update::EditFinished(Ok(()))).unwrap();
        tx.send(Update::Settings {
            toml: "[screens.DP-1]\nwallpaper = 'planet'\n[screens.DP-2]\nwallpaper = 'moon'".into(),
            disk_error: None,
        })
        .unwrap();
        remote.poll();
        assert_eq!(remote.config.screen("DP-1").wallpaper, "donut");
        assert_eq!(remote.config.screen("DP-2").wallpaper, "moon");

        remote.send(set("fire", Some("DP-2")));
        tx.send(Update::EditFinished(Err("rejected".into())))
            .unwrap();
        remote.poll();
        assert_eq!(remote.notice.as_deref(), Some("rejected"));
        assert_eq!(remote.config.screen("DP-1").wallpaper, "planet");
        assert_eq!(remote.config.screen("DP-2").wallpaper, "fire");
    }

    #[tokio::test]
    async fn failed_set_and_failed_refresh_restore_the_last_acknowledged_choice() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
        let (tx, rx) = mpsc::channel();
        let notify = Notify {
            tx,
            ctx: egui::Context::default(),
        };
        let loader = Loader::start(notify.clone()).unwrap();
        let mut remote = Remote::empty();
        remote.rx = Some(rx);
        remote.send(set("planet", Some("DP-1")));
        notify.send(Update::EditFinished(Ok(())));
        remote.send(set("donut", None));
        let command = remote.sent.pop().unwrap();
        // Neither the write nor the recovery read can reach a daemon.
        run(&endpoint, &notify, &loader, command).await;
        remote.poll();
        assert!(remote.notice.is_some());
        assert_eq!(remote.config.screen("DP-1").wallpaper, "planet");
        assert_eq!(remote.config.screen("DP-2").wallpaper, DEFAULT_WALLPAPER);
    }

    fn resources(screens: &[u32]) -> asciimural_ipc::Resources {
        let screen = |&id: &u32| asciimural_ipc::ScreenUsage {
            id,
            name: format!("DP-{id}"),
            wallpaper: None,
            renderer: None,
            adapter: None,
            software: false,
            fps_target: 0.0,
            fps: 0.0,
            cpu_percent: 0.0,
            frame_cpu_ms: 0.0,
            frame_gpu_ms: None,
            video_bytes: 0,
            heavy: None,
        };
        asciimural_ipc::Resources {
            daemon: usage(1),
            gpu: None,
            software: None,
            video_bytes: 0,
            screens: screens.iter().map(screen).collect(),
        }
    }

    fn usage(pid: u32) -> asciimural_ipc::ProcessUsage {
        asciimural_ipc::ProcessUsage {
            pid,
            cpu_percent: None,
            memory_bytes: None,
            video_driver_bytes: None,
            video: None,
        }
    }

    #[test]
    fn old_measurements_and_removed_screens_disappear() {
        let mut remote = Remote::empty();
        remote.link = Link::Up;
        let (tx, rx) = mpsc::channel();
        remote.rx = Some(rx);
        let (commands, mut queue) = tokio_mpsc::unbounded_channel();
        remote.tx = Some(commands);
        let ctx = egui::Context::default();
        let measured = || Update::Resources(resources(&[1, 2]), Some(usage(2)));

        tx.send(measured()).unwrap();
        tx.send(Update::Event(Event::ScreenRemoved { id: 1 }))
            .unwrap();
        remote.poll();
        remote.refresh_resources(&ctx);
        let shown = remote.resources.as_ref().unwrap();
        assert_eq!(shown.screens.len(), 1, "not until the next sample");
        assert_eq!(shown.screens[0].id, 2);

        // The daemon stopped answering, or Settings was closed for a while.
        remote.measured = std::time::Instant::now().checked_sub(STALE);
        remote.refresh_resources(&ctx);
        assert!(remote.resources.is_none() && remote.app_usage.is_none());
        assert!(matches!(
            queue.try_recv(),
            Ok(Command::Request(Request::Resources))
        ));

        tx.send(measured()).unwrap();
        tx.send(Update::Link(Link::Down("stopped".into()))).unwrap();
        remote.poll();
        assert!(remote.resources.is_none() && remote.app_usage.is_none());
    }

    #[tokio::test]
    async fn paused_assignment_loads_and_keeps_an_external_preview_until_reassigned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outside.asc");
        std::fs::write(&path, builtin::ALL[0].1).unwrap();
        let spec = path.to_str().unwrap();
        let mut remote = Remote::empty();
        remote.link = Link::Up;
        remote.status.paused = true;
        remote.status.screens.push(asciimural_ipc::ScreenStatus {
            primary: false,
            assignment_warning: None,
            id: 1,
            name: "DP-1".into(),
            description: String::new(),
            width: 1920,
            height: 1080,
            area: None,
            refresh_mhz: None,
            wallpaper: None,
            renderer: None,
            gpu: None,
            gpu_problem: None,
            covered: false,
            fps: 0.0,
            heavy: None,
        });
        let (tx, rx) = mpsc::channel();
        remote.rx = Some(rx);
        let (commands, mut queue) = tokio_mpsc::unbounded_channel();
        remote.tx = Some(commands);
        let assign = |spec: &str| {
            let toml =
                asciimural_daemon::set_wallpaper(Config::STARTER, spec, Some("DP-1"), |_| true);
            tx.send(Update::Settings {
                toml: toml.unwrap(),
                disk_error: None,
            })
            .unwrap();
        };
        assign(spec);
        remote.poll();
        let command = queue.try_recv().unwrap();
        let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
        let (results, loaded) = mpsc::channel();
        let notify = Notify {
            tx: results,
            ctx: egui::Context::default(),
        };
        let loader = Loader::start(notify.clone()).unwrap();
        run(&endpoint, &notify, &loader, command).await;
        let preview = loaded.recv_timeout(Duration::from_secs(5)).unwrap();
        tx.send(preview).unwrap();
        remote.poll();
        assign(spec);
        remote.poll();
        assert_eq!(remote.entry(spec).unwrap().spec, spec);
        assert!(queue.try_recv().is_err());
        assign("fire");
        remote.poll();
        assert!(remote.entry(spec).is_none());
    }

    /// Editors write in steps. A file caught half written must not drop out
    /// of the library, taking the selection or an open Customize with it.
    #[tokio::test]
    async fn rapid_saves_never_drop_a_library_wallpaper() {
        let (_root, profile) = scratch_profile();
        let path = profile.library().join("mine.asc");
        std::fs::create_dir_all(profile.library()).unwrap();
        let moon = include_str!("../../../examples/moon.asc");
        std::fs::write(&path, moon).unwrap();
        let mut remote = Remote::connect_with(egui::Context::default(), profile, async |_| {
            Err("Not in this test".into())
        });
        let named = |r: &Remote, name: &str| r.library.iter().any(|e| !e.builtin && e.name == name);
        observe(&mut remote, |r| named(r, "Moon")).await;
        for _ in 0..20 {
            for text in ["", moon] {
                std::fs::write(&path, text).unwrap();
                tokio::time::sleep(Duration::from_millis(20)).await;
                remote.poll();
                assert!(named(&remote, "Moon"), "dropped during a save");
            }
        }
        std::fs::write(&path, moon.replace("\"Moon\"", "\"Edited\"")).unwrap();
        observe(&mut remote, |r| named(r, "Edited")).await;
        std::fs::remove_file(&path).unwrap();
        observe(&mut remote, |r| !named(r, "Edited")).await;
    }

    /// The button switches at once; when the daemon refuses, it has to
    /// switch back.
    #[tokio::test]
    async fn a_refused_pause_shows_what_the_daemon_does() {
        use asciimural_ipc::{Failure, Lines, Message, RequestFrame, ServerFrame};
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
        let listener = endpoint.bind().await.unwrap();
        let server = tokio::spawn(async move {
            loop {
                let mut lines = Lines::new(listener.accept().await.unwrap());
                let request = RequestFrame::decode(&lines.read().await.unwrap().unwrap()).unwrap();
                let message = match request.request {
                    Request::Status => Message::Response {
                        response: Response::Status {
                            status: Status {
                                desktop_error: None,
                                paused: false,
                                screens: vec![],
                            },
                        },
                    },
                    _ => Message::Error {
                        error: Failure::new(ErrorCode::Busy, "busy"),
                    },
                };
                let reply = ServerFrame::new(Some(request.id), message);
                lines.write(&reply).await.unwrap();
            }
        });
        let (tx, rx) = mpsc::channel();
        let notify = Notify {
            tx,
            ctx: egui::Context::default(),
        };
        let loader = Loader::start(notify.clone()).unwrap();
        let mut remote = Remote::empty();
        remote.rx = Some(rx);
        remote.send(Command::Request(Request::Pause));
        assert!(remote.status.paused);
        let command = remote.sent.pop().unwrap();
        run(&endpoint, &notify, &loader, command).await;
        remote.poll();
        assert_eq!(remote.notice.as_deref(), Some("busy"));
        assert!(!remote.status.paused);
        server.abort();
    }

    #[test]
    fn pending_quit_closes_the_window_even_when_reconnect_fails() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
        let _app = endpoint.try_lock_app().unwrap().unwrap();
        endpoint.signal_app_quit().unwrap();

        let ctx = egui::Context::default();
        let (tx, _updates) = mpsc::channel();
        let notify = Notify {
            tx,
            ctx: ctx.clone(),
        };
        let (commands, rx) = tokio_mpsc::unbounded_channel();
        drop(commands);
        worker(
            &endpoint,
            &dir.path().join("wallpapers"),
            &dir.path().join("config.toml"),
            &notify,
            rx,
            async |_| panic!("Quit must not start a daemon"),
        )
        .unwrap();
        let output = ctx.run_ui(Default::default(), |_| {});
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
        output.drop_without_applying_deltas();
    }

    #[test]
    fn active_preview_shows_the_version_the_daemon_shows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outside-library.asc");
        let (tx, rx) = mpsc::channel();
        let loader = Loader::start(Notify {
            tx,
            ctx: egui::Context::default(),
        })
        .unwrap();
        let mut status = asciimural_ipc::WallpaperStatus {
            selection: path.to_string_lossy().into_owned(),
            name: "Plasma".into(),
            kind: Some("shader".into()),
            error: false,
            warning: None,
        };
        let source = include_str!("../../../examples/shaders/plasma.asc");
        let read = || {
            let Update::Active(e) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
                panic!("expected an active preview")
            };
            e
        };
        std::fs::write(&path, source).unwrap();
        loader.active(status.clone(), None);
        let first = read();
        assert!(first.shader.is_some());
        // The daemon kept an accepted version while the file moved on to
        // a broken one: the preview follows the daemon, warning or not.
        let accepted = format!("{source}\n// accepted\n");
        std::fs::write(&path, "broken").unwrap();
        status.warning = Some("the saved file can't be shown".into());
        loader.active(status.clone(), Some(accepted.clone()));
        let second = read();
        assert_eq!(first.spec, second.spec);
        assert!(
            second
                .wallpaper
                .shader()
                .unwrap()
                .source
                .contains("// accepted")
        );
        // The error wallpaper leaves the last good preview alone.
        status.error = true;
        loader.active(status, Some(accepted));
        // A job on the same queue acts as a barrier.
        loader.send(Load::Library(Vec::new()));
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(Update::Library(_))
        ));
    }

    /// Waits for a change and handles it like the worker does.
    async fn next_change(rx: &mut tokio_mpsc::Receiver<()>, watch: &mut LibraryWatch) {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        watch.rewatch();
    }

    /// Handles the rest of a burst of events, like the worker would.
    #[cfg(unix)]
    async fn settle(rx: &mut tokio_mpsc::Receiver<()>, watch: &mut LibraryWatch) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        while rx.try_recv().is_ok() {
            watch.rewatch();
        }
    }

    #[tokio::test]
    async fn recreated_library_still_reports_imports() {
        let root = tempfile::tempdir().unwrap();
        let library = root.path().join("wallpapers");
        let (tx, mut rx) = tokio_mpsc::channel(1);
        let mut watch = watch_library(&library, tx).unwrap();
        std::fs::remove_dir(&library).unwrap();
        next_change(&mut rx, &mut watch).await;
        std::fs::create_dir(&library).unwrap();
        next_change(&mut rx, &mut watch).await;
        std::fs::write(library.join("new.asc"), builtin::ALL[0].1).unwrap();
        next_change(&mut rx, &mut watch).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_library_reports_imports_and_retargeting() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (root.path().join("a"), root.path().join("b"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let data = root.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let library = data.join("wallpapers");
        std::os::unix::fs::symlink(&first, &library).unwrap();
        let (tx, mut rx) = tokio_mpsc::channel(1);
        let mut watch = watch_library(&library, tx).unwrap();
        std::fs::write(first.join("one.asc"), builtin::ALL[0].1).unwrap();
        next_change(&mut rx, &mut watch).await;
        // Point the symlink somewhere else; the new folder is watched.
        settle(&mut rx, &mut watch).await;
        let staged = data.join("staged");
        std::os::unix::fs::symlink(&second, &staged).unwrap();
        std::fs::rename(&staged, &library).unwrap();
        next_change(&mut rx, &mut watch).await;
        // Only the new file may wake us now.
        settle(&mut rx, &mut watch).await;
        std::fs::write(second.join("two.asc"), builtin::ALL[0].1).unwrap();
        next_change(&mut rx, &mut watch).await;
    }

    #[tokio::test]
    async fn external_import_wakes_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("wallpapers");
        let (tx, mut rx) = tokio_mpsc::channel(1);
        let _watch = watch_library(&library, tx).unwrap();
        let path = dir.path().join("outside.asc");
        std::fs::write(&path, builtin::ALL[0].1).unwrap();
        let imported = asciimural_daemon::import(&path, &library, &GpuPreference::Auto).unwrap();
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let entries = asciimural_daemon::library(&library).unwrap();
        assert!(
            entries
                .iter()
                .any(|e| Path::new(&e.wallpaper) == imported.path)
        );
    }

    #[test]
    fn a_bad_drop_does_not_discard_the_remaining_valid_wallpapers() {
        let source = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        let bad = source.path().join("broken.asc");
        let moon = source.path().join("月 moon.asc");
        std::fs::write(&bad, "not a wallpaper").unwrap();
        let text = include_str!("../../../examples/moon.asc");
        std::fs::write(&moon, text).unwrap();
        let error = import(&[bad, moon.clone()], library.path(), &GpuPreference::Auto).unwrap_err();
        assert!(error.contains("broken.asc"), "{error}");
        let entries = asciimural_daemon::library(library.path()).unwrap();
        assert!(entries.iter().any(|e| !e.builtin && e.name == "Moon"));
        assert_eq!(std::fs::read_to_string(moon).unwrap(), text);
    }

    #[test]
    fn offline_app_drop_imports_into_its_profile_without_changing_playback() {
        #[derive(Debug)]
        struct DropFile(PathBuf);
        impl egui::DroppedFile for DropFile {
            fn path(&self) -> &Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|e| e.to_string())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("asciimural.exe");
        std::fs::write(&exe, "").unwrap();
        std::fs::write(root.path().join("portable.flag"), "").unwrap();
        let profile = Profile::for_executable(&exe, None).unwrap();
        let text = include_str!("../../../examples/moon.asc");
        let source = root.path().join("月 moon.ASC");
        std::fs::write(&source, text).unwrap();
        let mut remote = Remote::fixed(
            Status {
                desktop_error: None,
                paused: false,
                screens: vec![],
            },
            Config::STARTER,
            vec![],
        );
        remote.link = Link::Down("not running".into());
        remote.profile = Some(profile.clone());
        let settings = remote.settings.clone();
        let mut app = crate::App::new(remote, crate::Clock::Frozen(std::time::Instant::now()));
        app.tab = crate::Tab::Screens;
        let ctx = egui::Context::default();
        crate::setup(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            dropped_files: vec![Arc::new(DropFile(source.clone()))],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.show(ui))
            .drop_without_applying_deltas();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while app
            .import_note
            .as_ref()
            .is_none_or(|note| matches!(note, Ok(s) if s == "Checking wallpapers…"))
        {
            assert!(std::time::Instant::now() < deadline, "drop didn't finish");
            ctx.run_ui(egui::RawInput::default(), |ui| app.show(ui))
                .drop_without_applying_deltas();
            std::thread::yield_now();
        }
        assert_eq!(
            app.import_note,
            Some(Ok("Added 1 wallpaper to the library".into()))
        );
        assert_eq!(app.tab, crate::Tab::Library);
        let entries = asciimural_daemon::library(profile.library()).unwrap();
        assert!(entries.iter().any(|e| !e.builtin && e.name == "Moon"));
        assert_eq!(std::fs::read_to_string(source).unwrap(), text);
        assert_eq!(app.remote.settings, settings);
        assert!(!profile.config().exists());
        assert!(app.remote.sent.iter().all(|c| matches!(c, Command::Relist)));
    }

    #[test]
    fn import_copies_valid_wallpapers_without_overwriting() {
        let from = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        let moon = from.path().join("moon.asc");
        std::fs::write(&moon, builtin::ALL[1].1).unwrap();
        assert_eq!(
            import(
                std::slice::from_ref(&moon),
                library.path(),
                &GpuPreference::Auto
            ),
            Ok(1)
        );
        assert_eq!(
            import(
                std::slice::from_ref(&moon),
                library.path(),
                &GpuPreference::Auto
            ),
            Ok(0)
        );
        std::fs::write(&moon, builtin::ALL[0].1).unwrap();
        assert_eq!(import(&[moon], library.path(), &GpuPreference::Auto), Ok(1));
        assert!(library.path().join("moon-2.asc").exists());
        // Dropping a file that is already in the library adds nothing.
        let inside = library.path().join("moon.asc");
        assert_eq!(
            import(&[inside], library.path(), &GpuPreference::Auto),
            Ok(0)
        );

        let bad = from.path().join("bad.asc");
        std::fs::write(&bad, "not a wallpaper").unwrap();
        assert!(import(&[bad], library.path(), &GpuPreference::Auto).is_err());
        let png = from.path().join("cat.png");
        std::fs::write(&png, "").unwrap();
        assert!(
            import(&[png], library.path(), &GpuPreference::Auto)
                .unwrap_err()
                .contains(".asc")
        );
    }
}
