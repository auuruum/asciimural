//! Exercise the shipped command against isolated profiles and local endpoints.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use asciimural_ipc::{Lines, Profile, Request, RequestFrame, Stream};
use serde_json::{Value, json};
use tokio::time::timeout;

/// Copies the binary when the scratch directory is on another filesystem.
/// `cp` holds the writable file, not this process: a child that a parallel
/// test forks meanwhile would inherit it, and running the copy would fail
/// with "Text file busy".
#[cfg(unix)]
fn copy_exe(source: &Path, exe: &Path) -> std::io::Result<()> {
    let status = Command::new("cp").arg(source).arg(exe).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("cp: {status}")))
    }
}

#[cfg(windows)]
fn copy_exe(source: &Path, exe: &Path) -> std::io::Result<()> {
    fs::copy(source, exe).map(|_| ())
}

struct Copy {
    root: tempfile::TempDir,
    exe: PathBuf,
}

impl Copy {
    fn new() -> Self {
        // Keep the derived socket inside the scratch directory even on macOS,
        // where the default temporary path can exceed the socket path limit.
        #[cfg(unix)]
        let root = tempfile::tempdir_in("/tmp").unwrap();
        #[cfg(windows)]
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private-user 墨");
        fs::create_dir(&dir).unwrap();
        let source = Path::new(env!("CARGO_BIN_EXE_asciimural"));
        let exe = dir.join(source.file_name().unwrap());
        fs::hard_link(source, &exe)
            .or_else(|_| copy_exe(source, &exe))
            .unwrap();
        fs::write(dir.join("portable.flag"), b"").unwrap();
        Self { root, exe }
    }

    fn data(&self) -> PathBuf {
        self.exe.parent().unwrap().join("data")
    }

    fn runtime(&self) -> PathBuf {
        self.root.path().join("scratch-ipc")
    }

    fn doctor(&self) -> Command {
        let mut command = Command::new(&self.exe);
        command
            .current_dir(self.root.path())
            .env("ASCIIMURAL_RUNTIME_DIR", self.runtime())
            .arg("doctor");
        command
    }
}

// Use the real local transport, with a controlled peer instead of a desktop.
async fn doctor_request(copy: &Copy) -> (tokio::process::Child, Lines<Stream>, RequestFrame) {
    use std::process::Stdio;

    let profile = Profile::for_executable(&copy.exe, Some(copy.runtime())).unwrap();
    let listener = profile.endpoint().bind().await.unwrap();
    let mut command = copy.doctor();
    command.arg("--json");
    let child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (lines, request) = timeout(Duration::from_secs(8), async {
        let mut lines = Lines::new(listener.accept().await.unwrap());
        let line = lines.read().await.unwrap().unwrap();
        let request = RequestFrame::decode(&line).unwrap();
        (lines, request)
    })
    .await
    .expect("doctor did not send a local IPC request");
    assert!(matches!(request.request, Request::Status));
    (child, lines, request)
}

fn report(output: &Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == id)
        .unwrap_or_else(|| panic!("missing {id} check: {report}"))
}

#[test]
fn doctor_reports_a_missing_profile_offline_without_initializing_it() {
    let copy = Copy::new();
    let output = copy.doctor().arg("--json").output().unwrap();
    let value = report(&output, 0);
    assert_eq!(value["version"], 1);
    assert_eq!(value["os"], std::env::consts::OS);
    assert_eq!(value["arch"], std::env::consts::ARCH);
    for (id, state) in [
        ("config", "missing"),
        ("library", "missing"),
        ("ipc", "offline"),
    ] {
        let check = check(&value, id);
        assert_eq!(check["state"], state, "{check}");
        assert_eq!(check["severity"], "info");
        assert!(check["suggestion"].is_string());
    }
    assert!(!copy.data().exists());
    assert!(!copy.runtime().exists());
    assert_eq!(fs::read_dir(copy.root.path()).unwrap().count(), 1);
}

#[test]
fn doctor_reports_an_unresolvable_profile_without_guessing_at_its_data() {
    let copy = Copy::new();
    let output = copy
        .doctor()
        .arg("--json")
        .env("ASCIIMURAL_RUNTIME_DIR", "relative-private-runtime")
        .output()
        .unwrap();
    let value = report(&output, 1);
    for id in ["profile", "config", "library", "ipc"] {
        let result = check(&value, id);
        assert_eq!(result["state"], "unavailable");
        assert!(result["suggestion"].is_string());
    }
    assert!(!String::from_utf8_lossy(&output.stdout).contains("relative-private-runtime"));
    assert!(!copy.data().exists());
    assert_eq!(fs::read_dir(copy.root.path()).unwrap().count(), 1);
}

#[test]
fn doctor_reports_invalid_settings_in_both_formats_without_exposing_or_fixing_them() {
    let copy = Copy::new();
    let library = copy.data().join("wallpapers");
    fs::create_dir_all(&library).unwrap();
    let config = copy.data().join("config.toml");
    let settings = b"renderer = \"private-setting C:/Users/private-user\"\n";
    fs::write(&config, settings).unwrap();
    let wallpaper = library.join("private-filename.asc");
    fs::write(&wallpaper, b"private-wallpaper-source").unwrap();

    let json = copy.doctor().arg("--json").output().unwrap();
    let value = report(&json, 1);
    let config_check = check(&value, "config");
    assert_eq!(config_check["state"], "invalid");
    assert_eq!(config_check["severity"], "error");
    assert_eq!(check(&value, "library")["state"], "ok");
    let text = copy.doctor().output().unwrap();
    assert_eq!(text.status.code(), Some(1));
    assert!(text.stderr.is_empty());
    assert!(String::from_utf8_lossy(&text.stdout).contains("[error] config:"));
    for output in [json, text] {
        let stdout = String::from_utf8(output.stdout).unwrap();
        for secret in [
            "private-user",
            "private-setting",
            "private-filename",
            "private-wallpaper-source",
        ] {
            assert!(!stdout.contains(secret), "{stdout}");
        }
        assert!(stdout.contains("config.toml"), "{stdout}");
    }
    assert_eq!(fs::read(config).unwrap(), settings);
    assert_eq!(fs::read(wallpaper).unwrap(), b"private-wallpaper-source");
    assert_eq!(fs::read_dir(copy.data()).unwrap().count(), 2);
    assert_eq!(fs::read_dir(library).unwrap().count(), 1);
    assert!(!copy.runtime().exists());
}

fn diagnostics_harness(
    profile: Profile,
) -> (
    egui_kittest::Harness<'static, asciimural_ui::App>,
    std::sync::mpsc::Receiver<()>,
) {
    use asciimural_ui::{App, Clock, Link, Remote, Tab};
    use egui_kittest::Harness;
    use std::{sync::mpsc, thread, time::Instant};

    let mut remote = Remote::fixed(
        asciimural_ipc::Status {
            paused: false,
            screens: vec![],
            desktop_error: None,
        },
        "",
        vec![],
    );
    remote.link = Link::Down("not running".into());
    remote.disk_error = Some("private-raw-settings-error".into());
    let mut app = App::new(remote, Clock::Frozen(Instant::now()));
    app.tab = Tab::Settings;
    app.config_path = "~/private-folder/config.toml".into();
    let (wake, ready) = mpsc::channel();
    let ui_thread = thread::current().id();
    let h = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_context_setup(move |ctx| {
            asciimural_ui::setup(ctx);
            ctx.set_repaint_observer(move |_| {
                if thread::current().id() != ui_thread {
                    let _ = wake.send(());
                }
            });
        })
        .build_eframe(|_| app.with_diagnostics_profile(profile));
    (h, ready)
}

#[test]
fn settings_copy_matches_both_doctor_formats_without_exposing_profile_data() {
    use egui::OutputCommand;
    use egui_kittest::kittest::Queryable;

    let copy = Copy::new();
    let profile = Profile::for_executable(&copy.exe, Some(copy.runtime())).unwrap();
    fs::create_dir_all(profile.library()).unwrap();
    let settings = "renderer = 'private-setting'";
    fs::write(profile.config(), settings).unwrap();
    fs::write(profile.library().join("private-file.asc"), "private-source").unwrap();
    let cli = copy.doctor().output().unwrap();
    assert_eq!(cli.status.code(), Some(1));
    let cli = String::from_utf8(cli.stdout).unwrap();
    let json = report(&copy.doctor().arg("--json").output().unwrap(), 1);

    let (mut h, ready) = diagnostics_harness(profile.clone());
    h.get_by_label("Run diagnostics").click();
    h.step();
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    h.step();
    assert!(h.output().platform_output.commands.is_empty());
    assert!(h.query_by_label("renderer_cpu · ok · info").is_none());
    h.get_by_label("Show native checks").click();
    h.run();
    for check in json["checks"].as_array().unwrap() {
        let caption = format!(
            "{} · {} · {}",
            check["id"].as_str().unwrap(),
            check["state"].as_str().unwrap(),
            check["severity"].as_str().unwrap()
        );
        h.get_by_label(&caption);
        assert!(
            h.query_all_by_label(check["summary"].as_str().unwrap())
                .next()
                .is_some()
        );
        if let Some(suggestion) = check["suggestion"].as_str() {
            assert!(h.query_all_by_label(suggestion).next().is_some());
        }
    }
    h.get_by_label("Hide native checks").click();
    h.run();
    assert!(h.query_by_label("renderer_cpu · ok · info").is_none());
    h.get_by_label("Copy report").click();
    h.step();
    let [OutputCommand::CopyText(copied)] = h.output().platform_output.commands.as_slice() else {
        panic!("expected one explicit clipboard write");
    };
    assert_eq!(copied, &cli);
    assert!(!copied.contains("private-"));
    assert!(!json.to_string().contains("private-"));
    assert_eq!(fs::read_to_string(profile.config()).unwrap(), settings);
    assert_eq!(
        fs::read_dir(profile.config().parent().unwrap())
            .unwrap()
            .count(),
        2
    );
    assert!(!copy.runtime().exists());
}

#[tokio::test]
async fn settings_stays_responsive_while_diagnostics_waits_for_ipc() {
    use asciimural_ui::Tab;
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;

    let copy = Copy::new();
    let profile = Profile::for_executable(&copy.exe, Some(copy.runtime())).unwrap();
    let listener = profile.endpoint().bind().await.unwrap();
    let (mut h, ready) = diagnostics_harness(profile);
    h.get_by_label("Run diagnostics").click();
    h.step();
    h.get_by_label("Checking this profile…");
    let (mut lines, request) = timeout(Duration::from_secs(8), async {
        let mut lines = Lines::new(listener.accept().await.unwrap());
        let request = RequestFrame::decode(&lines.read().await.unwrap().unwrap()).unwrap();
        (lines, request)
    })
    .await
    .unwrap();
    assert!(matches!(request.request, Request::Status));
    h.get_by_role_and_label(Role::Tab, "Screens").click();
    h.step();
    assert_eq!(h.state().tab, Tab::Screens);
    lines
        .write(&json!({
            "version": request.version,
            "id": request.id,
            "message": "response",
            "response": {"kind": "status", "status": {"paused": false, "screens": []}}
        }))
        .await
        .unwrap();
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    h.get_by_role_and_label(Role::Tab, "Settings").click();
    h.run();
    h.get_by_label("ipc · ok · info");
    assert!(!copy.data().exists());
}

#[tokio::test]
async fn doctor_distinguishes_incompatible_ipc_and_redacts_peer_details() {
    for different_version in [true, false] {
        let copy = Copy::new();
        let (child, mut lines, request) = doctor_request(&copy).await;
        let version = if different_version {
            request.version + 1
        } else {
            request.version
        };
        lines
            .write(&json!({
                "version": version,
                "id": request.id,
                "message": "error",
                "error": {
                    "code": if different_version { "future_error" } else { "version" },
                    "detail": "private-peer-command --settings C:/Users/private-user"
                }
            }))
            .await
            .unwrap();
        let output = timeout(Duration::from_secs(8), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        let value = report(&output, 1);
        let ipc = check(&value, "ipc");
        assert_eq!(ipc["state"], "incompatible");
        assert_eq!(ipc["severity"], "error");
        assert!(ipc["suggestion"].is_string());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("private-"));
        assert!(!copy.data().exists());
    }
}

#[tokio::test]
async fn doctor_does_not_wait_for_the_normal_command_timeout() {
    let copy = Copy::new();
    // Keep the connection open without answering the request. The client
    // must return promptly, rather than detecting EOF or waiting 12 seconds.
    let (child, _lines, _) = doctor_request(&copy).await;
    let output = timeout(Duration::from_secs(6), child.wait_with_output())
        .await
        .expect("doctor did not return promptly from a stalled local peer")
        .unwrap();
    let value = report(&output, 0);
    let ipc = check(&value, "ipc");
    assert_eq!(ipc["state"], "unavailable");
    assert_eq!(ipc["severity"], "warning");
    assert!(ipc["suggestion"].is_string());
    assert!(!copy.data().exists());
}

#[tokio::test]
async fn doctor_reports_compatible_ipc_without_exporting_daemon_status() {
    let copy = Copy::new();
    let (child, mut lines, request) = doctor_request(&copy).await;
    lines
        .write(&json!({
            "version": request.version,
            "id": request.id,
            "message": "response",
            "response": {"kind": "status", "status": {
                "desktop_error": "private-desktop-diagnostic",
                "paused": false,
                "screens": []
            }}
        }))
        .await
        .unwrap();
    let output = timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let value = report(&output, 0);
    assert_eq!(check(&value, "ipc")["state"], "ok");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("private-"));
    assert!(!copy.data().exists());
}

#[test]
fn doctor_reads_a_read_only_profile_without_repairing_it_or_starting_the_daemon() {
    let copy = Copy::new();
    let data = copy.data();
    let library = data.join("wallpapers");
    fs::create_dir_all(&library).unwrap();
    let config = data.join("config.toml");
    let settings = b"renderer = \"cpu\"\n";
    fs::write(&config, settings).unwrap();
    let modified = fs::metadata(&config).unwrap().modified().unwrap();

    set_profile_read_only(&data, true);
    let can_create = tempfile::NamedTempFile::new_in(&data).is_ok();
    let can_edit = fs::OpenOptions::new().write(true).open(&config).is_ok();
    let output = copy.doctor().arg("--json").output();
    set_profile_read_only(&data, false);

    // Container root can bypass Unix mode bits. Ordinary native test users
    // (including administrators on Windows) must be denied by the fixture.
    if cfg!(windows) || !can_create {
        assert!(!can_create && !can_edit, "profile was not read-only");
    }
    let value = report(&output.unwrap(), 0);
    for (id, state) in [
        ("profile", "ok"),
        ("config", "ok"),
        ("library", "ok"),
        ("ipc", "offline"),
    ] {
        assert_eq!(check(&value, id)["state"], state);
    }
    assert_eq!(fs::read(&config).unwrap(), settings);
    assert_eq!(fs::metadata(config).unwrap().modified().unwrap(), modified);
    assert_eq!(fs::read_dir(data).unwrap().count(), 2);
    assert_eq!(fs::read_dir(library).unwrap().count(), 0);
    assert_eq!(fs::read_dir(copy.root.path()).unwrap().count(), 1);
}

#[cfg(unix)]
fn set_profile_read_only(data: &Path, read_only: bool) {
    use std::os::unix::fs::PermissionsExt;

    let file_mode = if read_only { 0o444 } else { 0o644 };
    let dir_mode = if read_only { 0o555 } else { 0o755 };
    fs::set_permissions(
        data.join("config.toml"),
        fs::Permissions::from_mode(file_mode),
    )
    .unwrap();
    fs::set_permissions(
        data.join("wallpapers"),
        fs::Permissions::from_mode(dir_mode),
    )
    .unwrap();
    fs::set_permissions(data, fs::Permissions::from_mode(dir_mode)).unwrap();
}

#[cfg(windows)]
fn set_profile_read_only(data: &Path, read_only: bool) {
    // Use a real inherited DACL, not the directory's Read-only attribute.
    // Deny only write rights (not SYNCHRONIZE, which readers also request).
    // Everyone's SID is independent of the OS language.
    let args = if read_only {
        ["/deny", "*S-1-1-0:(OI)(CI)(WD,AD,WEA,WA)"]
    } else {
        ["/remove:d", "*S-1-1-0"]
    };
    let result = Command::new("icacls.exe")
        .arg(data)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[cfg(target_os = "linux")]
fn native_doctor(copy: &Copy) -> Command {
    let mut command = copy.doctor();
    command
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env_remove("XDG_CURRENT_DESKTOP")
        .env("XDG_RUNTIME_DIR", copy.runtime())
        // No real driver or desktop needed; noop is not a playback backend.
        .env("WGPU_BACKEND", "noop");
    command
}

#[cfg(target_os = "linux")]
#[test]
fn headless_doctor_reports_missing_evidence_and_offline_renderers_in_both_formats() {
    let copy = Copy::new();
    let value = report(&native_doctor(&copy).arg("--json").output().unwrap(), 0);
    for (id, state) in [
        ("session", "missing"),
        ("desktop_host", "unavailable"),
        ("displays", "unavailable"),
        ("renderer_cpu", "ok"),
        ("adapter_hardware", "missing"),
        ("adapter_software", "missing"),
        ("login", "unsupported"),
        ("ipc", "offline"),
    ] {
        assert_eq!(check(&value, id)["state"], state, "{id}: {value}");
    }
    let text = native_doctor(&copy).output().unwrap();
    assert!(text.status.success());
    assert!(text.stderr.is_empty());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("[warning] session: (missing)"), "{text}");
    assert!(text.contains("adapter_hardware: (missing)"), "{text}");
    assert!(!copy.data().exists());
    assert!(!copy.runtime().exists());
}

#[cfg(target_os = "linux")]
async fn wayland_doctor(
    copy: &Copy,
    json: bool,
) -> (tokio::process::Child, tokio::net::UnixStream) {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    let socket = copy.root.path().join(if json {
        "wayland-json"
    } else {
        "wayland-human"
    });
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let mut command = native_doctor(copy);
    command
        .env("WAYLAND_DISPLAY", socket)
        .env("XDG_CURRENT_DESKTOP", "GNOME:private-desktop");
    if json {
        command.arg("--json");
    }
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let peer = timeout(Duration::from_secs(5), async {
        tokio::select! {
            peer = listener.accept() => peer.unwrap().0,
            status = child.wait() => panic!("doctor exited without contacting the Wayland registry: {status:?}"),
        }
    }).await.unwrap();
    let mut peer = peer;
    let mut requests = [0; 24];
    // wl_display.get_registry and wl_display.sync, 12 bytes each.
    timeout(Duration::from_secs(1), peer.read_exact(&mut requests))
        .await
        .unwrap()
        .unwrap();
    (child, peer)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn wayland_native_timeout_preserves_offline_and_graphics_checks() {
    for json in [true, false] {
        let copy = Copy::new();
        let (child, _stalled) = wayland_doctor(&copy, json).await;
        let output = timeout(Duration::from_secs(5), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        if json {
            let value = report(&output, 0);
            let session = check(&value, "session");
            assert_eq!(session["state"], "timed_out");
            assert!(session["suggestion"].is_string());
            assert_eq!(check(&value, "ipc")["state"], "offline");
            assert_eq!(check(&value, "adapter_hardware")["state"], "missing");
        } else {
            assert!(output.status.success());
            assert!(output.stderr.is_empty());
            assert!(String::from_utf8_lossy(&output.stdout).contains("session: (timed_out)"));
        }
        assert!(!copy.data().exists());
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn wayland_native_error_is_failed_not_unsupported_and_does_not_leak() {
    use tokio::io::AsyncWriteExt;

    for json in [true, false] {
        let copy = Copy::new();
        fs::create_dir(copy.data()).unwrap();
        fs::write(
            copy.data().join("config.toml"),
            "renderer = 'private-config'",
        )
        .unwrap();
        let (child, mut peer) = wayland_doctor(&copy, json).await;
        // A genuine wl_display.error with intentionally sensitive server text.
        let reason = b"private-user at /private/native/path\0";
        let len = (20 + reason.len()).next_multiple_of(4);
        let mut event = Vec::new();
        for word in [1u32, (len as u32) << 16, 1, 0, reason.len() as u32] {
            event.extend(word.to_ne_bytes());
        }
        event.extend(reason);
        event.resize(len, 0);
        peer.write_all(&event).await.unwrap();
        let output = timeout(Duration::from_secs(5), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        if json {
            let value = report(&output, 1);
            assert_eq!(check(&value, "session")["state"], "failed");
            assert_eq!(check(&value, "desktop_host")["state"], "unavailable");
            assert_eq!(check(&value, "config")["state"], "invalid");
        } else {
            assert_eq!(output.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&output.stdout).contains("session: (failed)"));
        }
        assert!(output.stderr.is_empty(), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("private-"));
        assert!(!copy.runtime().exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn x11_forwarding_is_not_probed_and_does_not_make_x11_playback_supported() {
    let copy = Copy::new();
    let output = native_doctor(&copy)
        .env("DISPLAY", "private-ssh-host:10.0")
        .arg("--json")
        .output()
        .unwrap();
    let value = report(&output, 0);
    assert_eq!(check(&value, "session")["state"], "unavailable");
    assert_eq!(check(&value, "desktop_host")["state"], "unsupported");
    assert_eq!(check(&value, "displays")["state"], "unavailable");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("private-ssh-host"));
}

#[cfg(target_os = "linux")]
#[test]
fn doctor_reports_xdg_login_registration_without_starting_or_exporting_it() {
    let copy = Copy::new();
    fs::remove_file(copy.exe.parent().unwrap().join("portable.flag")).unwrap();
    let config = copy.root.path().join("private-config-home");
    let autostart = config.join("autostart");
    fs::create_dir_all(&autostart).unwrap();
    let startup = autostart.join("asciimural.desktop");
    let contents = b"[Desktop Entry]\nType=Application\nExec=/private-exe daemon\n";
    fs::write(&startup, contents).unwrap();
    let run = || {
        native_doctor(&copy)
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_DATA_HOME", copy.root.path().join("unused-data"))
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .arg("--json")
            .output()
            .unwrap()
    };
    let output = run();
    assert_eq!(check(&report(&output, 0), "login")["state"], "ok");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("private-"));
    assert_eq!(fs::read(&startup).unwrap(), contents);
    fs::write(&startup, [contents.as_slice(), b"Hidden=true\n"].concat()).unwrap();
    assert_eq!(check(&report(&run(), 0), "login")["state"], "missing");
    assert!(!copy.runtime().exists());
}

#[cfg(target_os = "linux")]
#[test]
fn doctor_explains_a_missing_saved_gpu_without_exporting_its_name() {
    let copy = Copy::new();
    fs::create_dir(copy.data()).unwrap();
    fs::write(
        copy.data().join("config.toml"),
        "renderer = 'gpu'\ngpu = 'private adapter name'\n",
    )
    .unwrap();
    let output = native_doctor(&copy).arg("--json").output().unwrap();
    let value = report(&output, 0);
    assert_eq!(check(&value, "config")["state"], "ok");
    assert_eq!(check(&value, "adapter_preferred")["state"], "missing");
    assert!(check(&value, "adapter_preferred")["suggestion"].is_string());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("private adapter name"));
    let output = native_doctor(&copy).output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("adapter_preferred: (missing)"));
    assert!(!text.contains("private adapter name"));
}
