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
        (&["next"][..], ""),
        (&["pause"][..], ""),
        (&["resume"][..], ""),
        (&["list"][..], "moon"),
        (&["status"][..], "DP-1 (1920x1080): moon, cpu, 0.0 fps"),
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
                    paused: false,
                    screens: vec![ScreenStatus {
                        id: 1,
                        name: "DP-1".into(),
                        description: "".into(),
                        width: 1920,
                        height: 1080,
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
                        covered: false,
                        fps: 0.0,
                        heavy: None,
                    }],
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
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .trim_end()
                .ends_with(expected)
        );
    }
}
