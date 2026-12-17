//! What the Windows tray menu does. The native icon and menu live in
//! `asciimural_platform::tray`; this decides what each entry means for this
//! profile's daemon. Compiled on every OS so the behavior is tested
//! everywhere, but only started on Windows.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use asciimural_ipc::Request;
use asciimural_platform::login::State;
use asciimural_platform::tray::{Action, Handler, Item};

/// Opens requested closer together than this are one request: a double click
/// must not start two launchers.
const OPEN_COALESCE: Duration = Duration::from_millis(750);

/// The outside world the menu acts on: this daemon's own IPC endpoint, the
/// shared login integration and the launcher. Fakes stand in for it in tests.
pub(super) trait Backend: Send + Sync + 'static {
    fn paused(&self) -> bool;
    fn login(&self) -> Result<State, String>;
    fn set_login(&self, on: bool) -> Result<(), String>;
    /// Sends to this daemon's own endpoint, never another profile's.
    fn request(&self, request: Request) -> Result<(), String>;
    fn open(&self) -> Result<(), String>;
    fn quit(&self) -> Result<(), String>;
}

/// Sends `request` to the daemon at `endpoint` and waits for its answer.
pub(super) fn deliver(endpoint: &asciimural_ipc::Endpoint, request: Request) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let attempt = async {
            asciimural_ipc::Client::connect(endpoint)
                .await?
                .request(request)
                .await
        };
        match tokio::time::timeout(Duration::from_secs(10), attempt).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("the daemon did not answer".into()),
        }
    })
}

/// Carries out one menu entry. Failures are logged, never fatal: a tray
/// must not take the daemon down.
fn perform(backend: &dyn Backend, action: Action) -> bool {
    let result = match action {
        Action::Open => backend.open(),
        Action::Pause => backend.request(Request::Pause),
        Action::Resume => backend.request(Request::Resume),
        Action::Next => backend.request(Request::Next),
        Action::LoginOn => backend.set_login(true),
        Action::LoginOff => backend.set_login(false),
        Action::Quit => backend.quit(),
    };
    match result {
        Ok(()) => true,
        Err(e) => {
            log::warn!("tray {action:?}: {e}");
            false
        }
    }
}

/// Admits a request unless it follows the last admitted one too closely.
#[derive(Default)]
pub(super) struct Debounce {
    last: Option<Instant>,
}

impl Debounce {
    pub fn admit(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < OPEN_COALESCE)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// Starts or stops one icon so it follows the setting. An icon whose thread
/// has ended is replaced, and a failed start is retried on the next call.
pub(super) fn reconcile<T>(
    slot: &mut Option<T>,
    on: bool,
    alive: impl Fn(&T) -> bool,
    start: impl FnOnce() -> io::Result<T>,
) {
    if slot.as_ref().is_some_and(|icon| !alive(icon)) {
        *slot = None;
    }
    match (on, slot.is_some()) {
        (true, false) => match start() {
            Ok(icon) => *slot = Some(icon),
            Err(e) => log::warn!("no tray icon: {e}"),
        },
        (false, true) => *slot = None,
        _ => {}
    }
}

/// The real thing: this profile's endpoint, the shared login integration and
/// this copy's own executable.
#[cfg(windows)]
pub(super) struct System {
    pub endpoint: asciimural_ipc::Endpoint,
    pub live: Arc<crate::live::Live>,
    pub waker: asciimural_platform::Waker,
    pub startup: asciimural_platform::login::WindowsStartup,
}

#[cfg(windows)]
impl Backend for System {
    fn paused(&self) -> bool {
        self.live.status().paused
    }

    fn login(&self) -> Result<State, String> {
        self.startup.system_state().map_err(|e| e.to_string())
    }

    fn set_login(&self, on: bool) -> Result<(), String> {
        self.startup.set_system(on).map_err(|e| e.to_string())
    }

    fn request(&self, request: Request) -> Result<(), String> {
        deliver(&self.endpoint, request)
    }

    /// Raise the owning manager using the normal profile activation event,
    /// or use the standard launcher if the manager is not running yet.
    fn open(&self) -> Result<(), String> {
        if let Some(identity) = self.endpoint.app_identity().map_err(|e| e.to_string())?
            && let Some(started) = identity.started
            && asciimural_platform::process::process(identity.pid)
                .is_some_and(|process| process.started == started)
        {
            asciimural_platform::manager::allow_activation(identity.pid);
            return self
                .endpoint
                .signal_app_activation("")
                .map_err(|e| e.to_string());
        }
        let profile = asciimural_ipc::Profile::current().map_err(|e| e.to_string())?;
        if profile.endpoint().app_signals_directory() != self.endpoint.app_signals_directory() {
            return Err("the profile changed; restart this copy before opening its manager".into());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = std::process::Command::new(exe);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = asciimural_platform::process::without_console(&mut command)
            .spawn()
            .map_err(|e| format!("can't open the app: {e}"))?;
        // The tray click gave this process the foreground; pass it on so the
        // launcher can raise the existing manager.
        asciimural_platform::manager::allow_activation(child.id());
        Ok(())
    }

    fn quit(&self) -> Result<(), String> {
        super::quit(&self.endpoint, &self.live, &self.waker).map_err(|e| e.to_string())
    }
}

/// The menu for the native icon. Commands run in order on one worker thread
/// so the icon's message loop never waits on IPC, the registry or a launcher.
pub(super) struct Menu {
    backend: Arc<dyn Backend>,
    queue: mpsc::SyncSender<Action>,
    closed: Arc<AtomicBool>,
    open: Debounce,
}

impl Menu {
    pub fn new(backend: Arc<dyn Backend>) -> io::Result<Menu> {
        let (queue, inbox) = mpsc::sync_channel(16);
        let closed = Arc::new(AtomicBool::new(false));
        let worker = backend.clone();
        let stop = closed.clone();
        std::thread::Builder::new()
            .name("tray-command".into())
            .spawn(move || {
                while let Ok(action) = inbox.recv() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    perform(&*worker, action);
                }
            })?;
        Ok(Menu {
            backend,
            queue,
            closed,
            open: Debounce::default(),
        })
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // Finish only an action already in flight; don't replay stale clicks
        // after the icon has been disabled.
        self.closed.store(true, Ordering::Release);
    }
}

impl Handler for Menu {
    fn menu(&mut self) -> Vec<Item> {
        asciimural_platform::tray::menu(self.backend.paused(), &self.backend.login())
    }

    fn run(&mut self, action: Action) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        match action {
            // Quit never waits behind a slow login write or request.
            Action::Quit => {
                if perform(&*self.backend, action) {
                    self.closed.store(true, Ordering::Release);
                }
            }
            Action::Open if !self.open.admit(Instant::now()) => {}
            _ => {
                if let Err(e) = self.queue.try_send(action) {
                    log::warn!("tray {action:?}: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Mutex;

    use asciimural_ipc::Endpoint;

    use super::*;
    use crate::control::Work;
    use crate::live::Live;
    use crate::server::Server;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<String>>,
        paused: Mutex<bool>,
        login: Mutex<Option<State>>,
        fail: Mutex<bool>,
    }

    impl Fake {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn note(&self, what: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(what.into());
            if *self.fail.lock().unwrap() {
                Err("denied".into())
            } else {
                Ok(())
            }
        }
    }

    impl Backend for Fake {
        fn paused(&self) -> bool {
            *self.paused.lock().unwrap()
        }
        fn login(&self) -> Result<State, String> {
            (*self.login.lock().unwrap()).ok_or_else(|| "unreadable".into())
        }
        fn set_login(&self, on: bool) -> Result<(), String> {
            self.note(&format!("login {on}"))?;
            *self.login.lock().unwrap() = Some(if on { State::On } else { State::Off });
            Ok(())
        }
        fn request(&self, request: Request) -> Result<(), String> {
            self.note(&format!("{request:?}"))
        }
        fn open(&self) -> Result<(), String> {
            self.note("open")
        }
        fn quit(&self) -> Result<(), String> {
            self.note("quit")
        }
    }

    #[test]
    fn entries_reach_the_backend_and_failures_do_not_escape() {
        let fake = Fake::default();
        for (action, expected) in [
            (Action::Open, "open"),
            (Action::Pause, "Pause"),
            (Action::Resume, "Resume"),
            (Action::Next, "Next"),
            (Action::LoginOn, "login true"),
            (Action::LoginOff, "login false"),
            (Action::Quit, "quit"),
        ] {
            perform(&fake, action);
            assert_eq!(fake.calls().last().unwrap(), expected);
        }
        // A refused request or registry write is logged, not a panic.
        *fake.fail.lock().unwrap() = true;
        for action in [Action::Pause, Action::LoginOn, Action::Open, Action::Quit] {
            perform(&fake, action);
        }
        assert_eq!(fake.calls().len(), 11);
    }

    #[test]
    fn repeated_stale_entries_converge_instead_of_flipping() {
        let fake = Fake::default();
        *fake.login.lock().unwrap() = Some(State::Off);
        // The same "Start with Windows" and "Pause" clicks, twice each.
        for _ in 0..2 {
            perform(&fake, Action::LoginOn);
            perform(&fake, Action::Pause);
        }
        assert_eq!(fake.login().unwrap(), State::On);
        let pauses = fake.calls().iter().filter(|c| *c == "Pause").count();
        assert_eq!(pauses, 2, "each click is the same explicit request");
        assert!(!fake.calls().contains(&"Resume".to_string()));
    }

    #[test]
    fn menu_is_read_from_current_state_each_time_and_quit_skips_the_queue() {
        let fake = Arc::new(Fake::default());
        *fake.login.lock().unwrap() = Some(State::Off);
        let mut menu = Menu::new(fake.clone()).unwrap();
        let first = menu.menu();
        assert!(first.iter().any(|i| i.action == Some(Action::Pause)));
        // Settings (or another caller) turned login on and playback paused.
        *fake.login.lock().unwrap() = Some(State::On);
        *fake.paused.lock().unwrap() = true;
        let second = menu.menu();
        assert!(second.iter().any(|i| i.action == Some(Action::Resume)));
        assert!(
            second
                .iter()
                .any(|i| i.action == Some(Action::LoginOff) && i.checked)
        );
        // Quit is handled inline, even when the worker is busy or gone.
        menu.run(Action::Quit);
        assert_eq!(fake.calls(), ["quit"]);
    }

    #[test]
    fn quit_can_be_retried_on_failure_but_is_terminal_on_success() {
        let fake = Arc::new(Fake::default());
        let mut menu = Menu::new(fake.clone()).unwrap();
        *fake.fail.lock().unwrap() = true;
        menu.run(Action::Quit);
        *fake.fail.lock().unwrap() = false;
        menu.run(Action::Quit);
        menu.run(Action::Quit);
        assert_eq!(fake.calls(), ["quit", "quit"]);
    }

    #[test]
    fn menu_commands_run_in_order_off_the_caller_thread() {
        let fake = Arc::new(Fake::default());
        let mut menu = Menu::new(fake.clone()).unwrap();
        menu.run(Action::Pause);
        menu.run(Action::Next);
        menu.run(Action::Resume);
        for _ in 0..200 {
            if fake.calls().len() == 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fake.calls(), ["Pause", "Next", "Resume"]);
    }

    #[test]
    fn open_requests_close_together_become_one_launch() {
        let mut open = Debounce::default();
        let t = Instant::now();
        assert!(open.admit(t));
        assert!(!open.admit(t + Duration::from_millis(100)));
        assert!(!open.admit(t + Duration::from_millis(700)));
        assert!(open.admit(t + Duration::from_millis(800)));
        // The window is measured from the last admitted request.
        assert!(!open.admit(t + Duration::from_millis(900)));
    }

    #[test]
    fn disabled_tray_starts_nothing_and_enabling_twice_makes_one_icon() {
        struct Icon<'a>(&'a Cell<u32>, bool);
        impl Drop for Icon<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() - 1);
            }
        }
        let live = Cell::new(0);
        let start = || {
            live.set(live.get() + 1);
            Ok(Icon(&live, true))
        };
        let alive = |icon: &Icon| icon.1;
        let mut slot = None;
        reconcile(&mut slot, false, alive, start);
        assert!(slot.is_none() && live.get() == 0, "disabled: no icon");
        reconcile(&mut slot, true, alive, start);
        reconcile(&mut slot, true, alive, start);
        assert_eq!(live.get(), 1, "no duplicate icon");
        // Its thread ended: replaced, not stacked.
        slot.as_mut().unwrap().1 = false;
        reconcile(&mut slot, true, alive, start);
        assert_eq!(live.get(), 1);
        assert!(slot.is_some());
        reconcile(&mut slot, false, alive, start);
        assert!(slot.is_none() && live.get() == 0, "turned off removes it");
        // A failed start leaves nothing and is retried next time.
        reconcile(&mut slot, true, alive, || -> io::Result<Icon> {
            Err(io::Error::other("no shell"))
        });
        assert!(slot.is_none());
        reconcile(&mut slot, true, alive, start);
        assert_eq!(live.get(), 1);
    }

    fn server(dir: &std::path::Path) -> (Endpoint, Server, mpsc::Receiver<Work>) {
        let endpoint = Endpoint::in_directory(dir.join("ipc")).unwrap();
        let (work, inbox) = mpsc::channel();
        let server = Server::start(endpoint.clone(), Arc::new(Live::new()), work).unwrap();
        (endpoint, server, inbox)
    }

    #[test]
    fn requests_reach_only_their_own_profile() {
        let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, _a_server, a_inbox) = server(a_dir.path());
        let (_b, _b_server, b_inbox) = server(b_dir.path());
        let sent = std::thread::spawn(move || deliver(&a, Request::Next));
        let Work::Ipc(request, pending) = a_inbox.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!("expected a request");
        };
        assert!(matches!(request, Request::Next));
        pending.success();
        sent.join().unwrap().unwrap();
        assert!(b_inbox.try_recv().is_err(), "profile B was not controlled");
    }

    #[test]
    fn an_unreachable_daemon_is_an_error_not_a_hang() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
        assert!(deliver(&endpoint, Request::Next).is_err());
    }
}
