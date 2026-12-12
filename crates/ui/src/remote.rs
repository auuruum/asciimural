//! The app's view of the daemon. A background thread keeps one event
//! subscription open, sends commands on short-lived connections, and loads
//! library wallpapers; the UI thread only reads the results.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asciimural_core::asc::Content;
use asciimural_core::{Config, Wallpaper, builtin};
use asciimural_ipc::{
    Client, ClientError, Endpoint, ErrorCode, Event, LibraryEntry, Request, Response, Status,
};
use asciimural_script::{Engine, Program};
use egui::Color32;
use tokio::sync::mpsc as tokio_mpsc;

use crate::edit::{self, Edit};
use crate::theme;

/// How often to look for a daemon that isn't running.
const RETRY: Duration = Duration::from_secs(1);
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
    /// A static or frames wallpaper (scripts need a compiled program).
    pub fn new(spec: String, builtin: bool, wallpaper: Wallpaper) -> Entry {
        Entry::with_program(spec, builtin, wallpaper, None, None)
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
        match &self.shader {
            Some(s) => {
                asciimural_core::asc::resolve_values(&s.params, config.params_for(&self.spec)).0
            }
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

enum Update {
    Link(Link),
    Status(Status),
    Event(Event),
    Settings {
        toml: String,
        disk_error: Option<String>,
    },
    Library(Vec<Entry>),
    Failed(String),
}

/// The daemon's state as last reported, plus the loaded library.
pub struct Remote {
    pub link: Link,
    pub status: Status,
    /// Settings text as last read; edits are applied to it optimistically.
    pub settings: String,
    pub config: Config,
    /// Why the file on disk isn't in use, if it's broken.
    pub disk_error: Option<String>,
    pub library: Vec<Entry>,
    /// The last command that failed, for the header.
    pub notice: Option<String>,
    /// Commands sent, kept only without a background thread (tests).
    pub sent: Vec<Command>,
    tx: Option<tokio_mpsc::UnboundedSender<Command>>,
    rx: Option<mpsc::Receiver<Update>>,
}

impl Remote {
    /// Connects in the background; `ctx` is repainted when news arrives.
    pub fn connect(ctx: egui::Context) -> Remote {
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("daemon-link".into())
            .spawn(move || {
                let notify = Notify { tx, ctx };
                if let Err(e) = worker(&notify, cmd_rx) {
                    notify.send(Update::Link(Link::Down(e)));
                }
            });
        let mut remote = Remote::empty();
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
            link: Link::Connecting,
            status: Status {
                paused: false,
                screens: Vec::new(),
            },
            settings: Config::STARTER.to_owned(),
            config: Config::default(),
            disk_error: None,
            library: Vec::new(),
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
        for update in updates {
            match update {
                Update::Link(link) => {
                    if link != Link::Up {
                        self.status.screens.clear();
                        self.status.paused = false;
                    }
                    self.link = link;
                }
                Update::Status(status) => self.status = status,
                Update::Event(event) => self.event(event),
                Update::Settings { toml, disk_error } => self.set_settings(toml, disk_error),
                Update::Library(entries) => self.library = entries,
                Update::Failed(message) => self.notice = Some(message),
            }
        }
    }

    fn set_settings(&mut self, toml: String, disk_error: Option<String>) {
        if let Ok(parsed) = Config::parse(&toml) {
            self.config = parsed.config;
        }
        self.settings = toml;
        self.disk_error = disk_error;
    }

    fn event(&mut self, event: Event) {
        let screens = &mut self.status.screens;
        match event {
            Event::ScreenAdded { screen } | Event::ScreenChanged { screen } => {
                match screens.iter_mut().find(|s| s.id == screen.id) {
                    Some(s) => *s = screen,
                    None => screens.push(screen),
                }
            }
            Event::ScreenRemoved { id } => screens.retain(|s| s.id != id),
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
            Event::SettingsChanged { .. } => {}
        }
    }

    /// Sends `command`. Edits apply to the local copy at once, so the
    /// controls never lag behind a click.
    pub fn send(&mut self, command: Command) {
        self.notice = None;
        match &command {
            Command::Edit(e) => match edit::apply(&self.settings, e) {
                Ok(text) => self.set_settings(text, self.disk_error.clone()),
                Err(message) => {
                    self.notice = Some(message);
                    return;
                }
            },
            Command::Request(Request::Pause) => self.status.paused = true,
            Command::Request(Request::Resume) => self.status.paused = false,
            _ => {}
        }
        match &self.tx {
            Some(tx) => {
                let _ = tx.send(command);
            }
            None => self.sent.push(command),
        }
    }

    pub fn is_up(&self) -> bool {
        self.link == Link::Up
    }
}

struct Notify {
    tx: mpsc::Sender<Update>,
    ctx: egui::Context,
}

impl Notify {
    fn send(&self, update: Update) {
        // Frame rates aren't shown anywhere; don't wake a hidden window
        // every second for them.
        let repaint = !matches!(update, Update::Event(Event::Fps { .. }));
        if self.tx.send(update).is_ok() && repaint {
            self.ctx.request_repaint();
        }
    }
}

fn worker(
    notify: &Notify,
    mut commands: tokio_mpsc::UnboundedReceiver<Command>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start: {e}"))?;
    let endpoint = Endpoint::current().map_err(|e| format!("no IPC endpoint: {e}"))?;
    let loader = Loader::default();
    runtime.block_on(async {
        let mut listed_locally = false;
        loop {
            let subscription = async {
                Client::connect(&endpoint).await?.subscribe().await
            }
            .await;
            match subscription {
                Ok((status, mut events)) => {
                    listed_locally = false;
                    notify.send(Update::Link(Link::Up));
                    notify.send(Update::Status(status));
                    fetch_settings(&endpoint, notify).await;
                    list(&endpoint, notify, &loader).await;
                    loop {
                        tokio::select! {
                            event = events.next_event() => match event {
                                Ok(event) => {
                                    if matches!(event, Event::SettingsChanged { .. }) {
                                        fetch_settings(&endpoint, notify).await;
                                    }
                                    notify.send(Update::Event(event));
                                }
                                Err(_) => break,
                            },
                            command = commands.recv() => match command {
                                Some(command) => run(&endpoint, notify, &loader, command).await,
                                None => return,
                            },
                        }
                    }
                    notify.send(Update::Link(Link::Down("the daemon stopped".into())));
                }
                Err(e) => {
                    notify.send(Update::Link(Link::Down(describe(&e))));
                    if !listed_locally {
                        listed_locally = true;
                        list_locally(notify, &loader);
                        read_settings_locally(notify);
                    }
                    tokio::select! {
                        () = tokio::time::sleep(RETRY) => {}
                        command = commands.recv() => match command {
                            Some(Command::Start) => {
                                if let Err(e) = crate::autostart::start_daemon() {
                                    notify.send(Update::Failed(format!("can't start the daemon: {e}")));
                                }
                                notify.send(Update::Link(Link::Connecting));
                                tokio::time::sleep(Duration::from_millis(300)).await;
                            }
                            Some(Command::Relist) => list_locally(notify, &loader),
                            Some(_) => notify.send(Update::Failed(
                                "the daemon isn't running; start it first".into(),
                            )),
                            None => return,
                        },
                    }
                }
            }
        }
    });
    Ok(())
}

fn describe(e: &ClientError) -> String {
    match e {
        ClientError::Connect(_) => "not running".into(),
        other => other.to_string(),
    }
}

async fn request(endpoint: &Endpoint, request: Request) -> Result<Response, ClientError> {
    Client::connect(endpoint).await?.request(request).await
}

async fn run(endpoint: &Endpoint, notify: &Notify, loader: &Loader, command: Command) {
    let result = match command {
        Command::Request(r) => request(endpoint, r)
            .await
            .map(drop)
            .map_err(|e| e.to_string()),
        Command::Edit(e) => edit_settings(endpoint, &e).await,
        Command::Relist => {
            list(endpoint, notify, loader).await;
            Ok(())
        }
        Command::Start => Ok(()),
    };
    if let Err(message) = result {
        notify.send(Update::Failed(message));
        // Put the controls back to what the daemon really has.
        fetch_settings(endpoint, notify).await;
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
            Ok(_) => return Ok(()),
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
        Ok(Response::Library { wallpapers }) => loader.load(wallpapers, notify),
        Ok(_) => {}
        Err(e) => notify.send(Update::Failed(format!("can't list wallpapers: {e}"))),
    }
}

fn list_locally(notify: &Notify, loader: &Loader) {
    let entries = asciimural_daemon::library_dir()
        .map_err(|e| e.to_string())
        .and_then(|dir| asciimural_daemon::library(&dir).map_err(|e| e.to_string()));
    match entries {
        Ok(entries) => loader.load(entries, notify),
        Err(e) => notify.send(Update::Failed(format!("can't list wallpapers: {e}"))),
    }
}

/// Shows the settings file read-only while the daemon is down.
fn read_settings_locally(notify: &Notify) {
    let Ok(path) = asciimural_daemon::default_config_path() else {
        return;
    };
    if let Ok(toml) = std::fs::read_to_string(&path) {
        let disk_error = Config::parse(&toml).err().map(|e| e.to_string());
        notify.send(Update::Settings { toml, disk_error });
    }
}

/// Loads library wallpapers and compiles scripts on its own thread.
#[derive(Default)]
struct Loader {
    engine: Arc<Mutex<Option<Engine>>>,
}

impl Loader {
    fn load(&self, entries: Vec<LibraryEntry>, notify: &Notify) {
        let engine = self.engine.clone();
        let (tx, ctx) = (notify.tx.clone(), notify.ctx.clone());
        let _ = std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                let notify = Notify { tx, ctx };
                let mut loaded = Vec::new();
                for e in entries {
                    match load(&e, &engine) {
                        Ok(entry) => loaded.push(entry),
                        Err(message) => log::warn!("{}: {message}", e.wallpaper),
                    }
                }
                notify.send(Update::Library(loaded));
            });
    }
}

fn load(e: &LibraryEntry, engine: &Mutex<Option<Engine>>) -> Result<Entry, String> {
    let wallpaper = if e.builtin {
        builtin::get(&e.wallpaper).ok_or("unknown built-in")?
    } else {
        asciimural_daemon::load_wallpaper(&e.wallpaper)?
    };
    let program = match &wallpaper.content {
        Content::Script(s) => {
            let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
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
        e.wallpaper.clone(),
        e.builtin,
        wallpaper,
        program,
        shader,
    ))
}

/// Copies `.asc` files into the library folder `dir`. Returns how many
/// were added, or why one wasn't. Files already there are left alone.
pub fn import(paths: &[PathBuf], dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut added = 0;
    for path in paths {
        let is_asc = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("asc"));
        if !is_asc {
            return Err(format!(
                "{} isn't an .asc wallpaper",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Wallpaper::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let canonical = |p: &Path| std::fs::canonicalize(p).ok();
        if path.parent().and_then(canonical) == canonical(dir) {
            continue;
        }
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut target = dir.join(format!("{stem}.asc"));
        let mut n = 2;
        while target.exists() {
            target = dir.join(format!("{stem}-{n}.asc"));
            n += 1;
        }
        std::fs::write(&target, text).map_err(|e| format!("{}: {e}", target.display()))?;
        added += 1;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_copies_valid_wallpapers_without_overwriting() {
        let from = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        let moon = from.path().join("moon.asc");
        std::fs::write(&moon, builtin::ALL[1].1).unwrap();
        assert_eq!(import(std::slice::from_ref(&moon), library.path()), Ok(1));
        assert_eq!(import(&[moon], library.path()), Ok(1));
        assert!(library.path().join("moon-2.asc").exists());
        // Dropping a file that is already in the library adds nothing.
        let inside = library.path().join("moon.asc");
        assert_eq!(import(&[inside], library.path()), Ok(0));

        let bad = from.path().join("bad.asc");
        std::fs::write(&bad, "not a wallpaper").unwrap();
        assert!(import(&[bad], library.path()).is_err());
        let png = from.path().join("cat.png");
        std::fs::write(&png, "").unwrap();
        assert!(import(&[png], library.path()).unwrap_err().contains(".asc"));
    }
}
