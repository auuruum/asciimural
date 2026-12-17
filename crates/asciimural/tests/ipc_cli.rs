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
