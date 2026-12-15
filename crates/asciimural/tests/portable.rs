//! Exercise portable copies of the shipped binary without changing the user profile.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MOON: &str = include_str!("../../../examples/moon.asc");

fn portable(dir: &Path) -> PathBuf {
    fs::create_dir(dir).unwrap();
    let source = Path::new(env!("CARGO_BIN_EXE_asciimural"));
    let exe = dir.join(source.file_name().unwrap());
    fs::hard_link(source, &exe)
        .or_else(|_| fs::copy(source, &exe).map(|_| ()))
        .unwrap();
    fs::write(dir.join("portable.flag"), "").unwrap();
    exe
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn offline_list_uses_the_library_beside_the_executable_not_the_working_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let copy = root.join("portable 墨");
    let exe = portable(&copy);
    let library = copy.join("data/wallpapers");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("private.asc"),
        MOON.replace("Moon", "Portable Moon"),
    )
    .unwrap();
    fs::write(root.join("portable.flag"), "").unwrap();
    let listing = success(
        Command::new(exe)
            .current_dir(root)
            .env("ASCIIMURAL_RUNTIME_DIR", root.join("scratch-ipc"))
            .arg("list")
            .output()
            .unwrap(),
    );
    assert!(listing.contains("Portable Moon\t"), "{listing}");
    assert!(!root.join("data").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_marker_in_the_working_directory_does_not_change_installed_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let executable = root.join("installed binary");
    let exe = portable(&executable);
    fs::remove_file(executable.join("portable.flag")).unwrap();
    let library = root.join("user-data/asciimural/wallpapers");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("private.asc"),
        MOON.replace("Moon", "Installed Moon"),
    )
    .unwrap();
    fs::write(root.join("portable.flag"), "").unwrap();
    let listing = success(
        Command::new(exe)
            .current_dir(root)
            .env("XDG_DATA_HOME", root.join("user-data"))
            .env("ASCIIMURAL_RUNTIME_DIR", root.join("scratch-ipc"))
            .arg("list")
            .output()
            .unwrap(),
    );
    assert!(listing.contains("Installed Moon\t"), "{listing}");
    assert!(!root.join("data").exists());
    assert!(!executable.join("data").exists());
}

#[tokio::test]
async fn a_shared_runtime_override_does_not_redirect_a_portable_client() {
    use asciimural_ipc::{
        Lines, Message, Profile, Request, RequestFrame, Response, ServerFrame, Status,
    };
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let first = portable(&root.join("copy one"));
    let second = portable(&root.join("copy two"));
    let runtime = root.join("scratch-ipc");
    let profile = Profile::for_executable(&first, Some(runtime.clone())).unwrap();
    let listener = profile.endpoint().bind().await.unwrap();
    let command = |exe: &Path, runtime: &Path| {
        let mut cmd = Command::new(exe);
        cmd.current_dir(root)
            .env("ASCIIMURAL_RUNTIME_DIR", runtime)
            .arg("status");
        cmd
    };
    let mut client = command(&first, &runtime);
    let result = tokio::task::spawn_blocking(move || client.output().unwrap());
    let stream = tokio::time::timeout(Duration::from_secs(8), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut lines = Lines::new(stream);
    let line = tokio::time::timeout(Duration::from_secs(8), lines.read())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let request = RequestFrame::decode(&line).unwrap();
    assert!(matches!(request.request, Request::Status));
    lines
        .write(&ServerFrame::new(
            Some(request.id),
            Message::Response {
                response: Response::Status {
                    status: Status {
                        desktop_error: Some("first portable copy".into()),
                        paused: false,
                        screens: vec![],
                    },
                },
            },
        ))
        .await
        .unwrap();
    assert!(success(result.await.unwrap()).contains("first portable copy"));
    for (exe, override_dir) in [
        (&second, runtime.clone()),
        (&first, root.join("another-scratch-ipc")),
    ] {
        let output = command(exe, &override_dir).output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("start it with `asciimural daemon`")
        );
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_portable_profile_keeps_offline_reads_and_refuses_daemon_start() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let copy = root.join("read-only portable");
    let exe = portable(&copy);
    let data = copy.join("data");
    let library = data.join("wallpapers");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("existing.asc"),
        MOON.replace("Moon", "Read-only Moon"),
    )
    .unwrap();
    let settings = b"[system]\ntray = false\n";
    fs::write(data.join("config.toml"), settings).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(0o555)).unwrap();
    // Container root bypasses chmod. Test the actual permission boundary when
    // it applies, rather than expecting mode bits alone to determine access.
    if tempfile::NamedTempFile::new_in(&data).is_ok() {
        fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let command = |subcommand| {
        Command::new(&exe)
            .current_dir(root)
            .env("ASCIIMURAL_RUNTIME_DIR", root.join("scratch-ipc"))
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .arg(subcommand)
            .output()
    };
    let output = command("daemon");
    let listing = command("list");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).unwrap();
    let output = output.unwrap();
    assert_eq!(output.status.code(), Some(4));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("portable data directory") && error.contains("not writable"),
        "{error}"
    );
    assert_eq!(fs::read(data.join("config.toml")).unwrap(), settings);
    let listing = success(listing.unwrap());
    assert!(listing.contains("Read-only Moon\t"), "{listing}");
}

// The fake Wayland listeners in this process have the same compositor PID.
#[cfg(target_os = "linux")]
static DESKTOP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(target_os = "linux")]
struct Daemon(std::process::Child);

#[cfg(target_os = "linux")]
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn two_copies_do_not_share_the_daemons_endpoint_or_files() {
    let _desktop = DESKTOP.lock().await;
    use std::process::Stdio;
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let first = portable(&root.join("first portable 墨"));
    let second = portable(&root.join("second portable 墨"));
    let display = tokio::net::UnixListener::bind(root.join("test-display")).unwrap();
    let command = |exe: &Path| {
        let mut cmd = Command::new(exe);
        cmd.current_dir(root)
            .env_remove("ASCIIMURAL_RUNTIME_DIR")
            .env("XDG_RUNTIME_DIR", root)
            .env("WAYLAND_DISPLAY", "test-display")
            .env_remove("WAYLAND_SOCKET");
        cmd
    };
    // Park the backend at the compositor handshake without opening any windows.
    let _daemon = Daemon(
        command(&first)
            .args(["daemon", "--config", "scratch settings 墨.toml"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let _connection = tokio::time::timeout(Duration::from_secs(8), display.accept())
        .await
        .unwrap()
        .unwrap();
    assert!(
        success(wait_for_daemon(
            command(&first),
            &root.join("scratch settings 墨.toml")
        ))
        .contains("Running")
    );
    let other = command(&second).arg("status").output().unwrap();
    assert!(
        !other.status.success(),
        "second copy reached first copy's daemon"
    );
    assert!(root.join("scratch settings 墨.toml").is_file());
    assert!(!first.parent().unwrap().join("data/config.toml").exists());
    assert!(!second.parent().unwrap().join("data").exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn racing_profiles_do_not_take_over_and_the_loser_can_retry_after_exit() {
    let _desktop = DESKTOP.lock().await;
    use std::io::Read;
    use std::process::Stdio;
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let copies = [
        portable(&root.join("copy one")),
        portable(&root.join("copy two")),
    ];
    let display = tokio::net::UnixListener::bind(root.join("another-display")).unwrap();
    let command = |index: usize| {
        let mut cmd = Command::new(&copies[index]);
        cmd.current_dir(root)
            .env(
                "ASCIIMURAL_RUNTIME_DIR",
                root.join(format!("scratch-{index}")),
            )
            .env("WAYLAND_DISPLAY", root.join("another-display"))
            .env_remove("WAYLAND_SOCKET");
        cmd
    };
    let launch = |index: usize| {
        Daemon(
            command(index)
                .arg("daemon")
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    let mut daemons = [launch(0), launch(1)];
    let winner_or_loser = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            for (i, daemon) in daemons.iter_mut().enumerate() {
                if let Some(status) = daemon.0.try_wait().unwrap() {
                    return (i, status);
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let (loser, status) = winner_or_loser
        .expect("both profiles reached the desktop instead of one refusing ownership");
    let winner = 1 - loser;
    assert!(!status.success());
    let mut error = String::new();
    daemons[loser]
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(error.contains("Another asciimural profile"), "{error}");
    assert_eq!(status.code(), Some(3));
    let loser_data = copies[loser].parent().unwrap().join("data");
    assert!(!loser_data.exists());
    assert!(
        !command(loser)
            .arg("pause")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        success(wait_for_daemon(
            command(winner),
            &copies[winner].parent().unwrap().join("data/config.toml")
        ))
        .contains("Running")
    );

    fs::write(
        root.join("independent.asc"),
        MOON.replace("Moon", "Independent Moon"),
    )
    .unwrap();
    success(
        command(loser)
            .args(["import", "independent.asc"])
            .output()
            .unwrap(),
    );
    assert!(loser_data.join("wallpapers/independent.asc").is_file());
    assert!(success(command(loser).arg("list").output().unwrap()).contains("Independent Moon"));
    assert!(daemons[winner].0.try_wait().unwrap().is_none());
    drop(daemons);
    // The fake compositor parks the owner before it can serve queued library
    // commands. Once it exits, the winner's offline library must still be separate.
    assert!(!success(command(winner).arg("list").output().unwrap()).contains("Independent Moon"));

    // Use a fresh listening socket at the same address. No fake windows were
    // ever mapped, and the previous owner was killed rather than unlocking.
    drop(display);
    fs::remove_file(root.join("another-display")).unwrap();
    let display = tokio::net::UnixListener::bind(root.join("another-display")).unwrap();
    let _retried = launch(loser);
    let _connection = tokio::time::timeout(Duration::from_secs(8), display.accept())
        .await
        .unwrap()
        .unwrap();
    assert!(
        success(wait_for_daemon(
            command(loser),
            &loser_data.join("config.toml")
        ))
        .contains("Running")
    );
}

#[cfg(target_os = "linux")]
fn wait_for_daemon(mut cmd: Command, settings: &Path) -> Output {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(8);
    cmd.arg("status");
    loop {
        let output = cmd.output().unwrap();
        if output.status.success() && settings.is_file() {
            return output;
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not open {}: {:?}",
            settings.display(),
            output
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
