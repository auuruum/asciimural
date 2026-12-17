//! Exercise the shipped binary without starting a wallpaper or depending on
//! any daemon listening on the user's endpoint.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use asciimural_ipc::{
    Endpoint, LibraryEntry, Lines, Message, Renderer, Request, RequestFrame, Response,
    ScreenStatus, ServerFrame, Status, WallpaperStatus,
};

#[tokio::test]
async fn quit_controls_only_its_profile_and_also_closes_an_offline_manager() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(root.path().join("ipc")).unwrap();
    let other_endpoint = Endpoint::in_directory(other.path().join("ipc")).unwrap();
    let _app = endpoint.try_lock_app().unwrap().unwrap();
    let _other_app = other_endpoint.try_lock_app().unwrap().unwrap();
    let listener = endpoint.bind().await.unwrap();
    let mut cmd = command(root.path());
    cmd.arg("quit");
    let output = tokio::task::spawn_blocking(move || cmd.output().unwrap());
    let stream = tokio::time::timeout(Duration::from_secs(8), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut lines = Lines::new(stream);
    let request = RequestFrame::decode(&lines.read().await.unwrap().unwrap()).unwrap();
    assert!(matches!(request.request, Request::Quit));
    lines
        .write(&ServerFrame::new(
            Some(request.id),
            Message::Response {
                response: Response::Ok,
            },
        ))
        .await
        .unwrap();
    assert!(output.await.unwrap().status.success());
    drop(lines);
    drop(listener);
    let output = command(root.path()).arg("quit").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(endpoint.app_quit_requested());
    assert!(!other_endpoint.app_quit_requested());
    assert!(
        endpoint.connect().await.is_err(),
        "Quit never starts playback"
    );
}

#[tokio::test]
async fn resources_distinguishes_missing_from_idle_in_text_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
    let listener = endpoint.bind().await.unwrap();
    for (json, cpu) in [(false, None), (true, Some(0.0))] {
        let mut cmd = command(dir.path());
        cmd.arg("resources");
        if json {
            cmd.arg("--json");
        }
        let output = tokio::task::spawn_blocking(move || cmd.output().unwrap());
        let stream = tokio::time::timeout(Duration::from_secs(15), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut lines = Lines::new(stream);
        let line = lines.read().await.unwrap().unwrap();
        let request = RequestFrame::decode(&line).unwrap();
        assert!(matches!(request.request, Request::Resources));
        let resources = asciimural_ipc::Resources {
            daemon: asciimural_ipc::ProcessUsage {
                pid: 42,
                cpu_percent: cpu,
                memory_bytes: None,
                video_driver_bytes: None,
                video: None,
            },
            gpu: None,
            software: None,
            video_bytes: 0,
            screens: vec![],
        };
        lines
            .write(&ServerFrame::new(
                Some(request.id),
                Message::Response {
                    response: Response::Resources { resources },
                },
            ))
            .await
            .unwrap();
        let output = output.await.unwrap();
        assert!(output.status.success());
        if json {
            let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(value["daemon"]["daemon"]["cpu_percent"], 0.0);
            assert!(value["daemon"]["daemon"]["memory_bytes"].is_null());
        } else {
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(text.contains("CPU n/a"));
            assert!(text.contains("RAM n/a"));
        }
    }
}

/// Runs `resources` against a daemon that answers `resources`.
async fn resources_of(
    dir: &Path,
    listener: &asciimural_ipc::Listener,
    json: bool,
    resources: asciimural_ipc::Resources,
) -> String {
    let mut cmd = command(dir);
    cmd.arg("resources");
    if json {
        cmd.arg("--json");
    }
    let output = tokio::task::spawn_blocking(move || cmd.output().unwrap());
    let stream = tokio::time::timeout(Duration::from_secs(25), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut lines = Lines::new(stream);
    let request = RequestFrame::decode(&lines.read().await.unwrap().unwrap()).unwrap();
    let response = Response::Resources { resources };
    let message = Message::Response { response };
    let frame = ServerFrame::new(Some(request.id), message);
    lines.write(&frame).await.unwrap();
    let output = output.await.unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

fn gpu_resources(local: Option<u64>) -> asciimural_ipc::Resources {
    use asciimural_ipc::{
        AdapterMemory, MemorySegment, ProcessUsage, ScreenAdapter, ScreenUsage, VideoMemory,
        VideoState,
    };
    let segment = |used: u64, budget: u64| MemorySegment {
        used_bytes: used << 20,
        budget_bytes: Some(budget << 20),
    };
    let screen = |id: u32, renderer, video_bytes: u64, adapter| ScreenUsage {
        id,
        name: format!("DP-{id}"),
        wallpaper: None,
        renderer: Some(renderer),
        adapter,
        software: false,
        fps_target: 60.0,
        fps: 59.0,
        cpu_percent: 0.5,
        frame_cpu_ms: 0.1,
        frame_gpu_ms: None,
        video_bytes: video_bytes << 20,
        heavy: None,
    };
    let iris = Some(ScreenAdapter {
        // A driver's text never reaches the terminal as it is.
        name: "Iris\u{1b}[31m".into(),
        backend: "dx12".into(),
        kind: "integrated".into(),
    });
    asciimural_ipc::Resources {
        daemon: ProcessUsage {
            pid: 42,
            cpu_percent: Some(0.0),
            memory_bytes: Some(1 << 20),
            video_driver_bytes: local.map(|n| n << 20),
            video: Some(VideoMemory {
                state: VideoState::Measured,
                detail: None,
                adapters: vec![AdapterMemory {
                    id: "luid:1".into(),
                    name: "Iris".into(),
                    source: "dxgi".into(),
                    local: local.map(|n| segment(n, 7000)),
                    non_local: Some(segment(3, 900)),
                }],
            }),
        },
        gpu: Some("Iris (Dx12, IntegratedGpu)".into()),
        software: None,
        video_bytes: 55 << 20,
        screens: vec![
            screen(1, Renderer::Gpu, 25, iris.clone()),
            screen(2, Renderer::Gpu, 0, iris),
            screen(3, Renderer::Cpu, 0, None),
        ],
    }
}

#[tokio::test]
async fn resources_tells_measured_estimated_and_missing_gpu_memory_apart() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
    let listener = endpoint.bind().await.unwrap();

    let text = resources_of(dir.path(), &listener, false, gpu_resources(Some(70))).await;
    for part in [
        "VRAM 70 MiB (driver)",
        "Iris: 70 of 7000 MiB local · 3 of 900 MiB non-local",
        "Iris\\u{1b}[31m · DirectX 12 · integrated",
        "~25 MiB",
        "70 MiB VRAM\n",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let memory = |screen: &str| {
        let row = text.lines().find(|l| l.starts_with(screen)).unwrap();
        row.split_whitespace().last().unwrap().to_owned()
    };
    assert_eq!(memory("DP-2"), "—", "on the GPU, but not drawn yet");
    assert!(
        text.lines()
            .any(|l| l.starts_with("DP-3") && l.ends_with(" 0 MiB"))
    );

    let text = resources_of(dir.path(), &listener, false, gpu_resources(None)).await;
    assert!(
        text.contains("local not reported · 3 of 900 MiB non-local"),
        "{text}"
    );
    assert!(text.contains("~55 MiB VRAM (partial;"), "{text}");

    let json = resources_of(dir.path(), &listener, true, gpu_resources(None)).await;
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["resources"], 2, "only additions");
    let total = &value["total"];
    assert_eq!(total["video_bytes"], 55 << 20);
    assert_eq!(total["video_partial"], true);
    assert!(total["video_local_bytes"].is_null());
    assert_eq!(total["video_non_local_bytes"], 3 << 20);
    let screens = &value["daemon"]["screens"];
    assert_eq!(screens[0]["adapter"]["backend"], "dx12");
    assert_eq!(screens[0]["fps"], 59.0);
    assert!(screens[2].get("adapter").is_none());
}

/// The app is another process than the CLI that asks. Where the OS tells
/// only a process itself, the CLI must not pass off its own numbers.
#[tokio::test]
async fn the_apps_gpu_memory_is_never_the_querying_clis() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
    let listener = endpoint.bind().await.unwrap();
    let app = endpoint.try_lock_app().unwrap().unwrap();
    // This test process stands in for the app. It uses no GPU.
    app.publish(asciimural_ipc::AppIdentity {
        pid: std::process::id(),
        started: None,
    })
    .unwrap();
    let json = resources_of(dir.path(), &listener, true, gpu_resources(Some(70))).await;
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    let app = &value["app"][0];
    assert_eq!(app["pid"], std::process::id());
    let (state, bytes) = if cfg!(target_os = "linux") {
        ("measured", serde_json::json!(0))
    } else if cfg!(windows) {
        ("unsupported", serde_json::Value::Null)
    } else {
        ("unavailable", serde_json::Value::Null)
    };
    assert_eq!(app["video"]["state"], state);
    assert_eq!(app["video_driver_bytes"], bytes);
    // The daemon's number is the daemon's.
    assert_eq!(value["daemon"]["daemon"]["video_driver_bytes"], 70 << 20);
    let total = &value["total"];
    assert_eq!(total["video_partial"], bytes.is_null());
    assert_eq!(total["video_local_bytes"].is_null(), bytes.is_null());
}

#[test]
fn resources_reports_an_exited_app_without_scanning_other_processes() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
    let none = command(dir.path())
        .args(["resources", "--json"])
        .output()
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&none.stdout).unwrap();
    assert_eq!(value["app_state"], "none");
    assert_eq!(value["app"], serde_json::json!([]));

    // A killed app leaves a record naming a process that is gone.
    let lock = endpoint.try_lock_app().unwrap().unwrap();
    lock.publish(asciimural_ipc::AppIdentity {
        pid: u32::MAX,
        started: Some(1),
    })
    .unwrap();
    std::mem::forget(lock);
    let json = command(dir.path())
        .args(["resources", "--json"])
        .output()
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["app_state"], "exited");
    assert_eq!(value["app"], serde_json::json!([]));
    let text = command(dir.path()).arg("resources").output().unwrap();
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("exited"), "{text}");
}

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_asciimural"));
    cmd.current_dir(dir)
        .env("ASCIIMURAL_RUNTIME_DIR", dir.join("ipc"));
    cmd
}

#[tokio::test]
async fn shipped_commands_use_the_scratch_endpoint_and_render_replies() {
    let dir = tempfile::tempdir().unwrap();
    let wallpaper_path = dir.path().join("relative.asc");
    fs::write(&wallpaper_path, include_str!("../../../examples/moon.asc")).unwrap();
    let missing = command(dir.path()).arg("status").output().unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("start it with `asciimural daemon`"));

    let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
    let listener = endpoint.bind().await.unwrap();
    for (args, expected) in [
        (&["set", "relative.asc", "--screen", "DP-1"][..], ""),
        (&["set", "moon", "--screen", "W-559aead08264d579"][..], ""),
        (&["next"][..], ""),
        (&["pause"][..], ""),
        (&["resume"][..], ""),
        (&["list"][..], "moon"),
        (
            &["status"][..],
            "W-559aead08264d579 (1080x1920): moon, cpu, 0.0 fps\n  GPU: Iris (Dx12, IntegratedGpu)\nUnknown-2 (1920x1080): moon, cpu, 0.0 fps\n  GPU unavailable: the GPU \"Radeon\" was not found\n  warning: Ambiguous display; using defaults",
        ),
    ] {
        let mut cmd = command(dir.path());
        cmd.args(args);
        let output = tokio::task::spawn_blocking(move || cmd.output().unwrap());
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
        let RequestFrame { request, id, .. } = RequestFrame::decode(&line).unwrap();
        let response = match (args[0], request) {
            (
                "set",
                Request::Set {
                    wallpaper, screen, ..
                },
            ) => {
                if args[1] == "moon" {
                    assert_eq!(screen.as_deref(), Some("W-559aead08264d579"));
                    assert_eq!(wallpaper, "moon");
                } else {
                    assert_eq!(screen.as_deref(), Some("DP-1"));
                    // The CLI resolves relative paths against its own directory.
                    // The OS may return the physical path for a symlinked cwd.
                    let actual = Path::new(&wallpaper);
                    assert!(
                        actual.is_absolute(),
                        "expected an absolute path: {actual:?}"
                    );
                    assert_eq!(
                        actual.canonicalize().unwrap(),
                        wallpaper_path.canonicalize().unwrap()
                    );
                }
                Response::Ok
            }
            ("next", Request::Next) | ("pause", Request::Pause) | ("resume", Request::Resume) => {
                Response::Ok
            }
            ("list", Request::List) => Response::Library {
                wallpapers: vec![LibraryEntry {
                    name: "moon".into(),
                    wallpaper: "moon".into(),
                    builtin: true,
                }],
            },
            ("status", Request::Status) => Response::Status {
                status: Status {
                    desktop_error: None,
                    paused: false,
                    screens: [true, false]
                        .into_iter()
                        .map(|primary| ScreenStatus {
                            primary,
                            assignment_warning: (!primary)
                                .then(|| "Ambiguous display; using defaults".into()),
                            id: if primary { 1 } else { 2 },
                            name: if primary {
                                "W-559aead08264d579"
                            } else {
                                "Unknown-2"
                            }
                            .into(),
                            description: "".into(),
                            width: if primary { 1080 } else { 1920 },
                            height: if primary { 1920 } else { 1080 },
                            area: None,
                            refresh_mhz: None,
                            wallpaper: Some(WallpaperStatus {
                                selection: "moon".into(),
                                name: "moon".into(),
                                error: false,
                                kind: Some("static".into()),
                                warning: None,
                            }),
                            renderer: Some(Renderer::Cpu),
                            gpu: primary.then(|| "Iris (Dx12, IntegratedGpu)".into()),
                            gpu_problem: (!primary)
                                .then(|| "the GPU \"Radeon\" was not found".into()),
                            covered: false,
                            fps: 0.0,
                            heavy: None,
                        })
                        .collect(),
                },
            },
            pair => panic!("wrong command: {pair:?}"),
        };
        lines
            .write(&ServerFrame::new(Some(id), Message::Response { response }))
            .await
            .unwrap();
        let output = output.await.unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.trim_end().ends_with(expected), "{args:?}: {text}");
    }
}
