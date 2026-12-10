//! Exercise the tray's no-argument launch path without touching the desktop.

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Child, Command};
use std::time::Duration;

use tokio::net::UnixListener;
use tokio::time::{sleep, timeout};

const DEADLINE: Duration = Duration::from_secs(5);

struct App(Child);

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

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn repeated_launches_only_start_one_app() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let display = UnixListener::bind(dir.join("test-display")).unwrap();

    // Park the first app at the Wayland handshake so no window is shown.
    let first = App::launch(dir);
    let connection = timeout(DEADLINE, display.accept()).await.unwrap().unwrap();
    let mut second = App::launch(dir);
    let wait = async {
        loop {
            if let Some(status) = second.0.try_wait().unwrap() {
                break status;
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
    drop(connection);
    let _reopened = App::launch(dir);
    let _connection = timeout(DEADLINE, display.accept()).await.unwrap().unwrap();
}
