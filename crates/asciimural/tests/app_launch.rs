//! Exercise the tray's no-argument launch path without touching the desktop.

#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::process::Child;
use std::process::Command;
use std::time::Duration;

#[cfg(target_os = "linux")]
use tokio::net::UnixListener;
#[cfg(target_os = "linux")]
use tokio::time::sleep;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(5);

#[test]
fn quit_between_spawn_and_daemon_entry_cancels_manager_startup() {
    let scratch = tempfile::tempdir().unwrap();
    let endpoint = asciimural_ipc::Endpoint::in_directory(scratch.path().join("ipc")).unwrap();
    let _app = endpoint.try_lock_app().unwrap().unwrap();
    endpoint.signal_app_quit().unwrap();
    let config = scratch.path().join("must-not-be-created.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .args(["daemon", "--from-manager", "--config"])
        .arg(&config)
        .env("ASCIIMURAL_RUNTIME_DIR", scratch.path().join("ipc"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!config.exists());
}

#[tokio::test]
async fn simultaneous_relaunches_activate_only_the_owning_profile() {
    use asciimural_ipc::Endpoint;
    let scratch = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(scratch.path().join("ipc")).unwrap();
    let other = Endpoint::in_directory(scratch.path().join("other")).unwrap();
    let _app = endpoint.try_lock_app().unwrap().unwrap();
    let _unrelated = other.try_lock_app().unwrap().unwrap();
    let launch = || {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_asciimural"))
            .env("ASCIIMURAL_RUNTIME_DIR", scratch.path().join("ipc"))
            .env("XDG_ACTIVATION_TOKEN", "test-launch-token")
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    };
    let mut first = launch();
    let mut second = launch();
    let (a, b) = tokio::join!(
        timeout(DEADLINE, first.wait()),
        timeout(DEADLINE, second.wait()),
    );
    assert!(a.unwrap().unwrap().success());
    assert!(b.unwrap().unwrap().success());
    assert_eq!(
        endpoint.take_app_activation().unwrap(),
        Some("test-launch-token".into())
    );
    assert_eq!(other.take_app_activation().unwrap(), None);
    assert!(endpoint.try_lock_app().unwrap().is_none());
    assert!(
        endpoint.connect().await.is_err(),
        "relaunch must not start a daemon"
    );
}

#[cfg(target_os = "linux")]
struct App(Child);

#[cfg(target_os = "linux")]
impl App {
    fn launch(dir: &Path) -> Self {
        Self(
            Command::new(env!("CARGO_BIN_EXE_asciimural"))
                .env("ASCIIMURAL_RUNTIME_DIR", dir.join("asciimural"))
                .env("XDG_RUNTIME_DIR", dir)
                .env("WAYLAND_DISPLAY", "test-display")
                .env_remove("WAYLAND_SOCKET")
                .env_remove("DISPLAY")
                .spawn()
                .unwrap(),
        )
    }
}

#[cfg(target_os = "linux")]
impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn simultaneous_first_launches_only_start_one_app() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let display = UnixListener::bind(dir.join("test-display")).unwrap();

    // Race both first launches, parking the winner at the Wayland handshake
    // so neither creates a native window or starts a wallpaper daemon.
    let mut first = App::launch(dir);
    let mut second = App::launch(dir);
    let connection = timeout(DEADLINE, display.accept()).await.unwrap().unwrap();
    let wait = async {
        loop {
            match (first.0.try_wait().unwrap(), second.0.try_wait().unwrap()) {
                (Some(status), None) | (None, Some(status)) => break status,
                (Some(a), Some(b)) => panic!("both managers exited: {a}, {b}"),
                (None, None) => {}
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        result = display.accept() => panic!("a duplicate launch reached Wayland: {result:?}"),
        result = timeout(DEADLINE, wait) => assert!(result.unwrap().success()),
    }

    // A killed app must not leave the launcher locked out.
    drop(first);
    drop(second);
    drop(connection);
    let _reopened = App::launch(dir);
    let _connection = timeout(DEADLINE, display.accept()).await.unwrap().unwrap();
}
