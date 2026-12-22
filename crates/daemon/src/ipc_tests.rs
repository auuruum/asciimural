//! Real IPC and daemon, driven through Host by a headless desktop.

use super::*;
use crate::script_tests::screen;
use asciimural_core::config::DEFAULT_WALLPAPER;
use asciimural_ipc::{
    Client, ClientError, ErrorCode, Event, Lines, MAX_LINE_BYTES, Message, Request, Response,
    ServerFrame, Status, Subscription,
};
use asciimural_platform::{AdapterId, GpuBackend, GpuClass};
use std::{fs, path::Path};
use tokio::io::AsyncWriteExt;
use tokio::time::timeout;

pub(super) const WAIT: Duration = Duration::from_secs(8);

enum DesktopEvent {
    Wake,
    Call(Box<dyn FnOnce(&mut Daemon) + Send>),
    Quit,
}

pub(super) struct Desktop {
    pub(super) endpoint: Endpoint,
    send: Sender<DesktopEvent>,
    thread: Option<thread::JoinHandle<()>>,
    server: Option<server::Server>,
}

impl Desktop {
    pub(super) fn start(dir: &Path) -> Self {
        let endpoint = Endpoint::in_directory(dir.join("ipc")).unwrap();
        Self::start_at(endpoint, dir.join("config.toml"), dir.join("wallpapers"))
    }

    pub(super) fn start_at(endpoint: Endpoint, config: PathBuf, library: PathBuf) -> Self {
        Self::start_with_notices(endpoint, config, library, Notices::default())
    }

    fn start_with_notices(
        endpoint: Endpoint,
        config: PathBuf,
        library: PathBuf,
        notices: Notices,
    ) -> Self {
        let (work, inbox) = mpsc::channel();
        let live = Arc::new(Live::new());
        let server = server::Server::start(endpoint.clone(), live.clone(), work.clone()).unwrap();
        let settings = Settings::open(config).unwrap();
        let mut daemon = Daemon::new(settings, library, endpoint.clone(), live, work, inbox);
        daemon.notices = notices;
        let (send, events) = mpsc::channel();
        let wake = send.clone();
        let thread = thread::spawn(move || {
            daemon
                .started(Waker::new(move || {
                    let _ = wake.send(DesktopEvent::Wake);
                }))
                .unwrap();
            while let Ok(event) = events.recv() {
                match event {
                    DesktopEvent::Wake => daemon.woken(),
                    DesktopEvent::Call(f) => f(&mut daemon),
                    DesktopEvent::Quit => break,
                }
            }
        });
        Self {
            endpoint,
            send,
            thread: Some(thread),
            server: Some(server),
        }
    }

    pub(super) fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Daemon) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send
            .send(DesktopEvent::Call(Box::new(move |daemon| {
                let _ = tx.send(f(daemon));
            })))
            .unwrap();
        rx.recv_timeout(WAIT).unwrap()
    }

    pub(super) async fn connect(&self) -> Client {
        Client::connect(&self.endpoint).await.unwrap()
    }

    pub(super) async fn draw(&self, id: u32, n: usize) {
        timeout(WAIT, async {
            loop {
                if self.call(move |host| {
                    for i in 0..n {
                        let now = Instant::now();
                        if host.frame(id, now).is_none() {
                            return false;
                        }
                        // One duplicate is displayed but not submitted.
                        host.shown(
                            id,
                            now,
                            asciimural_platform::Drawn {
                                presented: i != 0,
                                ..Default::default()
                            },
                        );
                    }
                    true
                }) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.send.send(DesktopEvent::Quit);
        let joined = self.thread.take().unwrap().join();
        if !thread::panicking() {
            joined.unwrap();
        }
        self.server.take();
    }
}

pub(super) async fn event(sub: &mut Subscription, want: impl Fn(&Event) -> bool) -> Event {
    timeout(WAIT, async {
        loop {
            let event = sub.next_event().await.unwrap();
            if want(&event) {
                return event;
            }
        }
    })
    .await
    .expect("expected subscription event")
}

pub(super) async fn status(client: &mut Client) -> Status {
    let Response::Status { status } = client.request(Request::Status).await.unwrap() else {
        panic!("expected status")
    };
    status
}

pub(super) async fn ok(client: &mut Client, request: Request) {
    assert!(matches!(
        client.request(request).await.unwrap(),
        Response::Ok
    ));
}

pub(super) async fn rejected(client: &mut Client, request: Request, code: ErrorCode) {
    match client.request(request).await {
        Err(ClientError::Rejected(f)) => assert_eq!(f.code, code, "{f}"),
        _ => panic!("expected {code:?} rejection"),
    }
}

#[tokio::test]
async fn notification_failures_leave_each_screen_diagnosable_without_retrying() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "[screens.default]\nwallpaper = 'fire'\n[screens.DP-3]\nwallpaper = 'moon'\n",
    )
    .unwrap();
    let (observed, attempts) = mpsc::channel();
    for failure in [
        None, // no delivery channel configured
        Some("Windows notifications disabled"),
        Some("notification area unavailable"),
        Some("delivery refused"),
        Some("delivery refused"), // a new session can notify again
    ] {
        let observed = observed.clone();
        let notices = if let Some(reason) = failure {
            Notices::new(move |notification| {
                observed.send(notification).unwrap();
                Err(reason.into())
            })
        } else {
            Notices::default()
        };
        let desktop = Desktop::start_with_notices(
            Endpoint::in_directory(dir.path().join("ipc")).unwrap(),
            dir.path().join("config.toml"),
            dir.path().join("wallpapers"),
            notices,
        );
        for id in 1..=3 {
            desktop.call(move |host| host.screen(&screen(id)));
            desktop.draw(id, 1).await;
        }
        desktop.call(|host| {
            host.wallpaper_failed(1, "compute failed");
            host.wallpaper_failed(1, "compute failed again");
            host.wallpaper_failed(2, "GPU unavailable");
            host.wallpaper_failed(3, "renderer failed");
        });
        if failure.is_some() {
            let first = attempts.try_recv().unwrap();
            assert!(first.summary.contains("DP-1"), "{first:?}");
            assert!(first.body.contains("Screens"), "{first:?}");
            let second = attempts.try_recv().unwrap();
            assert!(second.summary.contains("DP-3"), "{second:?}");
        }
        assert!(attempts.try_recv().is_err());
        let mut client = desktop.connect().await;
        let current = status(&mut client).await;
        assert_eq!(current.screens.len(), 3);
        for (screen, detail) in current.screens.iter().zip([
            "compute failed again",
            "GPU unavailable",
            "renderer failed",
        ]) {
            let wallpaper = screen.wallpaper.as_ref().unwrap();
            assert!(wallpaper.error);
            assert!(wallpaper.warning.as_deref().unwrap().contains(detail));
        }
    }
}

#[tokio::test]
async fn first_launch_plays_the_default_and_profile_quit_preserves_the_saved_selection() {
    let root = tempfile::tempdir().unwrap();
    let unrelated_root = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(root.path());
    let unrelated = Desktop::start(unrelated_root.path());
    let app = desktop.endpoint.try_lock_app().unwrap().unwrap();
    let _other_app = unrelated.endpoint.try_lock_app().unwrap().unwrap();
    desktop.call(|host| host.screen(&screen(1)));
    desktop.draw(1, 1).await;
    let mut client = desktop.connect().await;
    assert_eq!(
        status(&mut client).await.screens[0]
            .wallpaper
            .as_ref()
            .unwrap()
            .selection,
        DEFAULT_WALLPAPER
    );
    drop(app); // Closing the manager does not stop or change playback.
    assert!(!desktop.call(|host| host.should_quit()));
    ok(
        &mut client,
        Request::Set {
            wallpaper: "moon".into(),
            screen: None,
            checked: None,
        },
    )
    .await;
    ok(&mut client, Request::Pause).await;
    let saved = fs::read_to_string(root.path().join("config.toml")).unwrap();
    let (_, mut subscription) = desktop.connect().await.subscribe().await.unwrap();
    ok(&mut client, Request::Quit).await;
    assert_eq!(
        timeout(WAIT, subscription.next_event())
            .await
            .unwrap()
            .unwrap(),
        Event::Quit
    );
    assert!(desktop.endpoint.app_quit_requested());
    assert!(desktop.call(|host| host.should_quit()));
    assert!(!unrelated.endpoint.app_quit_requested());
    assert!(!unrelated.call(|host| host.should_quit()));
    assert!(matches!(
        unrelated
            .connect()
            .await
            .request(Request::Status)
            .await
            .unwrap(),
        Response::Status { .. }
    ));
    assert_eq!(
        fs::read_to_string(root.path().join("config.toml")).unwrap(),
        saved
    );
    drop(client);
    drop(subscription);
    drop(desktop);

    let reopened = Desktop::start(root.path());
    reopened.call(|host| host.screen(&screen(1)));
    reopened.draw(1, 1).await;
    assert_eq!(
        status(&mut reopened.connect().await).await.screens[0]
            .wallpaper
            .as_ref()
            .unwrap()
            .selection,
        "moon"
    );
}

#[tokio::test]
async fn library_selection_next_and_live_settings_preserve_hand_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let initial = "# a hand edit\nfuture = true\n[screens.default]\nwallpaper = 'fire'\n[screens.DP-1]\nwallpaper = 'moon'\nfit = 'fit'\n[screens.DP-9]\nwallpaper = 'donut'\ncolor = '#123456'\n";
    fs::write(&path, initial).unwrap();
    let library = dir.path().join("wallpapers");
    fs::create_dir(&library).unwrap();
    let mut art = asciimural_core::builtin::get("moon").unwrap();
    art.meta.name = "Nébuleuse".into();
    fs::write(library.join("nebula.asc"), art.to_asc().unwrap()).unwrap();
    fs::write(library.join("invalid.asc"), "not an .asc file").unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| host.screen(&screen(1)));
    let mut client = desktop.connect().await;
    let Response::Library { wallpapers } = client.request(Request::List).await.unwrap() else {
        panic!("expected library")
    };
    assert_eq!(
        wallpapers
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        [
            "fire",
            "moon",
            "donut",
            "fire-shader",
            "planet",
            "earth",
            "ouranos",
            "Nébuleuse"
        ]
    );
    let set = |wallpaper: &str, screen: &str| Request::Set {
        wallpaper: wallpaper.into(),
        screen: Some(screen.into()),
        checked: None,
    };
    rejected(&mut client, set("moon", "DP-404"), ErrorCode::UnknownScreen).await;
    rejected(
        &mut client,
        set("unknown", "DP-1"),
        ErrorCode::InvalidWallpaper,
    )
    .await;
    assert_eq!(fs::read_to_string(&path).unwrap(), initial);

    ok(&mut client, set("Nébuleuse", "DP-1")).await;
    desktop.draw(1, 1).await;
    assert_eq!(
        status(&mut client).await.screens[0]
            .wallpaper
            .as_ref()
            .unwrap()
            .name,
        "Nébuleuse"
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# a hand edit\nfuture = true"));
    let parsed = Config::parse(&text).unwrap().config;
    assert_eq!(parsed.default_screen.wallpaper, "fire");
    assert_eq!(
        parsed.screen("DP-1").wallpaper,
        library.join("nebula.asc").to_str().unwrap()
    );
    assert_eq!(parsed.screen("DP-1").fit, asciimural_core::Fit::Fit);

    ok(&mut client, Request::Next).await;
    let text = fs::read_to_string(&path).unwrap();
    let parsed = Config::parse(&text).unwrap().config;
    assert_eq!(parsed.screen("DP-9").wallpaper, "moon");
    assert_eq!(parsed.screen("DP-9").color.to_string(), "#123456");
    let Response::Settings { toml, disk_error } =
        client.request(Request::GetSettings).await.unwrap()
    else {
        panic!("expected settings")
    };
    assert_eq!(toml, text);
    assert!(disk_error.is_none());
    rejected(
        &mut client,
        Request::SetSettings {
            expected: text.clone(),
            toml: "renderer = 'unknown'".into(),
        },
        ErrorCode::InvalidSettings,
    )
    .await;

    let (_, mut sub) = desktop.connect().await.subscribe().await.unwrap();
    fs::write(&path, "[playback]\nfps_cap = 'fast'\n").unwrap();
    event(&mut sub, |e| {
        matches!(
            e,
            Event::SettingsChanged {
                disk_error: Some(_)
            }
        )
    })
    .await;
    let Response::Settings { toml, disk_error } =
        client.request(Request::GetSettings).await.unwrap()
    else {
        panic!("expected settings")
    };
    assert_eq!(toml, text);
    assert!(disk_error.unwrap().contains("line 2"));
    rejected(&mut client, Request::Next, ErrorCode::SettingsConflict).await;

    let edited = "renderer = 'cpu'\n[screens.default]\nwallpaper = 'donut'\n";
    fs::write(&path, edited).unwrap();
    event(&mut sub, |e| {
        matches!(e, Event::SettingsChanged { disk_error: None })
    })
    .await;
    rejected(
        &mut client,
        Request::SetSettings {
            expected: text,
            toml: "".into(),
        },
        ErrorCode::SettingsConflict,
    )
    .await;
    ok(
        &mut client,
        Request::SetSettings {
            expected: edited.into(),
            toml: "renderer = 'cpu'\n[mouse]\nmode = 'off'\n".into(),
        },
    )
    .await;
    assert_eq!(desktop.call(|host| host.mouse_mode()), MouseMode::Off);
}

#[tokio::test]
async fn saving_an_active_file_keeps_the_last_good_version_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.asc");
    let source = include_str!("../../../examples/shaders/plasma.asc");
    fs::write(&path, source).unwrap();
    fs::write(
        dir.path().join("config.toml"),
        format!(
            "[system]\ntray = false\n[screens.default]\nwallpaper = '{}'\n",
            path.display()
        ),
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| host.screen(&screen(1)));
    desktop.draw(1, 1).await;
    let (initial, mut sub) = desktop.connect().await.subscribe().await.unwrap();
    let w = initial.screens[0].wallpaper.as_ref().unwrap();
    assert_eq!(w.kind.as_deref(), Some("shader"));
    let current = || {
        desktop.call(|host| {
            host.view_mut(1)
                .unwrap()
                .wallpaper
                .shader()
                .unwrap()
                .clone()
        })
    };
    let old = current();

    // Replace the file like an editor, then repair it in place. The watch
    // must survive the replacement and see writes to the new file.
    let draft = dir.path().join("live.asc.tmp");
    fs::write(&draft, source.replace("fn cell", "fn invalid")).unwrap();
    fs::rename(draft, &path).unwrap();
    eprintln!("waiting for the invalid shader warning after replacement");
    event(&mut sub, |e| {
        matches!(e, Event::WallpaperChanged { id: 1, wallpaper }
            if wallpaper.warning.is_some() && !wallpaper.error)
    })
    .await;
    assert!(Arc::ptr_eq(&old, &current()));
    // Clients previewing it get the version on screen, not the file.
    let mut client = desktop.connect().await;
    let spec = path.display().to_string();
    let Response::Source { text } = client
        .request(Request::Source {
            wallpaper: spec.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected the source")
    };
    assert_eq!(text, source);
    rejected(
        &mut client,
        Request::Source {
            wallpaper: "moon".into(),
        },
        ErrorCode::Unavailable,
    )
    .await;

    fs::write(&path, source).unwrap();
    eprintln!("waiting for the warning to clear after an in-place repair");
    event(&mut sub, |e| {
        matches!(e, Event::WallpaperChanged { id: 1, wallpaper }
            if wallpaper.warning.is_none() && !wallpaper.error)
    })
    .await;
    assert!(!Arc::ptr_eq(&old, &current()));
}

#[tokio::test]
async fn set_refuses_a_file_changed_since_it_was_checked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checked.asc");
    let source = include_str!("../../../examples/shaders/plasma.asc");
    fs::write(&path, source).unwrap();
    fs::write(dir.path().join("config.toml"), "[system]\ntray = false\n").unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| host.screen(&screen(1)));
    let mut client = desktop.connect().await;
    let set = |checked: &str| Request::Set {
        wallpaper: path.display().to_string(),
        screen: None,
        checked: Some(checked.into()),
    };
    let measured = crate::revision(source);
    fs::write(&path, format!("{source}\n// saved after the check\n")).unwrap();
    rejected(&mut client, set(&measured), ErrorCode::InvalidWallpaper).await;
    fs::write(&path, source).unwrap();
    ok(&mut client, set(&measured)).await;
}

#[tokio::test]
async fn inline_screen_settings_can_be_patched_without_reformatting_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "screens = { default = { fit = 'fit' } } # keep this\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| host.screen(&screen(1)));
    let mut client = desktop.connect().await;
    ok(
        &mut client,
        Request::Set {
            wallpaper: "moon".into(),
            screen: Some("DP-1".into()),
            checked: None,
        },
    )
    .await;
    let text = fs::read_to_string(path).unwrap();
    let parsed = Config::parse(&text).unwrap().config;
    assert!(text.contains("# keep this"));
    assert_eq!(parsed.default_screen.wallpaper, DEFAULT_WALLPAPER);
    assert_eq!(parsed.screen("DP-1").wallpaper, "moon");
    assert_eq!(parsed.screen("DP-1").fit, asciimural_core::Fit::Fit);
}

#[tokio::test]
async fn a_full_server_reports_busy_and_recovers_when_clients_leave() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let mut subscriptions = Vec::new();
    for _ in 0..16 {
        subscriptions.push(desktop.connect().await.subscribe().await.unwrap().1);
    }
    let mut extra = desktop.connect().await;
    rejected(&mut extra, Request::Status, ErrorCode::Busy).await;
    drop(extra);
    drop(subscriptions);
    // Existing slots are returned by the event loop as disconnects arrive.
    timeout(WAIT, async {
        loop {
            if let Ok(mut client) = Client::connect(&desktop.endpoint).await
                && matches!(
                    client.request(Request::Status).await,
                    Ok(Response::Status { .. })
                )
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn set_all_reaches_a_covered_screen_when_it_becomes_visible() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let mut client = desktop.connect().await;
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    desktop.draw(1, 1).await;
    desktop.draw(2, 1).await;
    desktop.call(|host| host.covered(2, true));
    ok(
        &mut client,
        Request::Set {
            wallpaper: "planet".into(),
            screen: None,
            checked: None,
        },
    )
    .await;
    desktop.draw(1, 1).await;

    // Settings describe the assignment; status describes the last frame.
    let Response::Settings { toml, .. } = client.request(Request::GetSettings).await.unwrap()
    else {
        panic!("expected settings")
    };
    let config = Config::parse(&toml).unwrap().config;
    assert_eq!(config.screen("DP-2").wallpaper, "planet");
    let current = status(&mut client).await;
    assert_eq!(
        current.screens[0].wallpaper.as_ref().unwrap().selection,
        "planet"
    );
    assert_eq!(
        current.screens[1].wallpaper.as_ref().unwrap().selection,
        DEFAULT_WALLPAPER
    );
    desktop.call(|host| {
        let now = Instant::now();
        assert!(host.next_frame(2, now).is_none());
        host.covered(2, false);
        assert_eq!(host.next_frame(2, now), Some(now));
    });
    desktop.draw(2, 1).await;
    let current = status(&mut client).await;
    assert_eq!(
        current.screens[1].wallpaper.as_ref().unwrap().selection,
        "planet"
    );
}

#[tokio::test]
async fn unidentified_displays_warn_and_ignore_even_hand_written_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let settings = "[screens.default]\nwallpaper='moon'\n[screens.Unknown-1]\nwallpaper='planet'\nrenderer='gpu'\n";
    fs::write(&config, settings).unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&Screen {
            name: "Unknown-1".into(),
            assignment_warning: Some("Ambiguous display; using defaults".into()),
            ..screen(1)
        })
    });
    let mut client = desktop.connect().await;
    desktop.draw(1, 1).await;
    let snapshot = status(&mut client).await;
    let view = &snapshot.screens[0];
    assert_eq!(
        view.assignment_warning.as_deref(),
        Some("Ambiguous display; using defaults")
    );
    assert_eq!(view.wallpaper.as_ref().unwrap().selection, "moon");
    assert_eq!(
        desktop.call(|host| host.renderer_mode(1)),
        asciimural_platform::RendererMode::Auto
    );
    rejected(
        &mut client,
        Request::Set {
            wallpaper: "fire".into(),
            screen: Some(view.name.clone()),
            checked: None,
        },
        ErrorCode::UnknownScreen,
    )
    .await;
    assert_eq!(fs::read_to_string(config).unwrap(), settings);
}

#[tokio::test]
async fn primary_switch_and_redocking_keep_assignments_by_output_not_connection() {
    const A: &str = "W-559aead08264d579";
    const B: &str = "W-df7e70e5021544f4";
    fn panel(id: u32, name: &str, primary: bool) -> Screen {
        Screen {
            name: name.into(),
            primary,
            ..screen(id)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let mut client = desktop.connect().await;
    desktop.call(|host| {
        host.screen(&panel(1, A, true));
        host.screen(&panel(2, B, false));
    });
    let set = |name: &str, wallpaper: &str| Request::Set {
        wallpaper: wallpaper.into(),
        screen: Some(name.into()),
        checked: None,
    };
    ok(&mut client, set(A, "moon")).await;
    ok(&mut client, set(B, "planet")).await;
    desktop.call(|host| {
        host.screen(&panel(1, A, false));
        host.screen(&Screen {
            width: 1080,
            height: 1920,
            refresh_mhz: Some(120_000),
            area: Some(asciimural_platform::Area {
                x: 0,
                y: 0,
                width: 720,
                height: 1280,
            }),
            ..panel(2, B, true)
        });
    });
    desktop.draw(1, 1).await;
    desktop.draw(2, 1).await;
    let snapshot = status(&mut client).await;
    let [first, second] = snapshot.screens.as_slice() else {
        panic!()
    };
    assert_eq!(first.name, B);
    assert_eq!(
        (first.width, first.height, first.refresh_mhz),
        (1080, 1920, Some(120_000))
    );
    assert_eq!(first.area.unwrap().width, 720);
    assert_eq!(first.wallpaper.as_ref().unwrap().selection, "planet");
    assert_eq!(second.wallpaper.as_ref().unwrap().selection, "moon");
    desktop.call(|host| host.screen_removed(1));
    rejected(&mut client, set(A, "fire"), ErrorCode::UnknownScreen).await;
    ok(&mut client, set(B, "donut")).await;
    drop(client);
    drop(desktop);

    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&panel(8, B, true));
        host.screen(&panel(9, A, false));
    });
    desktop.draw(8, 1).await;
    desktop.draw(9, 1).await;
    let snapshot = status(&mut desktop.connect().await).await;
    let selections: Vec<_> = snapshot
        .screens
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.wallpaper.as_ref().unwrap().selection.as_str(),
            )
        })
        .collect();
    assert_eq!(selections, [(B, "donut"), (A, "moon")]);
}

#[tokio::test]
async fn global_selection_while_undocked_preserves_disconnected_windows_assignments() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(&config, "[screens.W-559aead08264d579]\nwallpaper='moon'\n[screens.W-df7e70e5021544f4]\nwallpaper='planet'\n").unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&Screen {
            name: "W-559aead08264d579".into(),
            ..screen(1)
        })
    });
    let mut client = desktop.connect().await;
    ok(
        &mut client,
        Request::Set {
            wallpaper: "fire".into(),
            screen: None,
            checked: None,
        },
    )
    .await;
    let Response::Settings { toml, .. } = client.request(Request::GetSettings).await.unwrap()
    else {
        panic!()
    };
    let config = Config::parse(&toml).unwrap().config;
    assert_eq!(config.screen("W-559aead08264d579").wallpaper, "fire");
    assert_eq!(config.screen("W-df7e70e5021544f4").wallpaper, "planet");
}

#[tokio::test]
async fn static_cpu_screen_sleeps_until_invalidated() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "renderer = 'cpu'\n[screens.default]\nwallpaper = 'moon'\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.renderer_changed(1, Some(ActiveRenderer::Cpu));
    });
    desktop.draw(1, 1).await;
    desktop.call(|host| {
        let now = Instant::now() + Duration::from_secs(1);
        assert_eq!(host.next_frame(1, now), None);
        host.redraw(1);
        assert_eq!(host.next_frame(1, now), Some(now));
        assert!(matches!(
            host.frame(1, now).unwrap().picture,
            asciimural_platform::Picture::Grid(_)
        ));
        host.shown(
            1,
            now,
            Drawn {
                presented: true,
                ..Default::default()
            },
        );
        let moved = now + Duration::from_secs(1);
        host.pointer(1, PointerEvent::Moved { x: 100.0, y: 80.0 }, moved);
        assert_eq!(host.next_frame(1, moved), Some(moved));
        host.frame(1, moved + Duration::from_secs(1)).unwrap();
        let left = moved + Duration::from_secs(2);
        host.pointer(1, PointerEvent::Left, left);
        let settled = left + Duration::from_secs(2);
        host.frame(1, settled).unwrap();
        assert_eq!(host.next_frame(1, settled), None);
    });
}

#[tokio::test]
async fn cpu_playback_matches_frame_goldens() {
    use asciimural_render_cpu::{Canvas, PixelFormat, Renderer};

    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "renderer = 'cpu'\n[screens.default]\nwallpaper = 'fire'\nfit = 'fit'\neffects = []\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&Screen {
            width: 640,
            height: 360,
            ..screen(1)
        })
    });
    desktop.draw(1, 1).await;
    desktop.call(|host| {
        let mut renderer = Renderer::new(Font::bundled());
        let mut canvas = Canvas::new(640, 360, PixelFormat::Bgra);
        for (elapsed, reference) in [
            (
                Duration::ZERO,
                &include_bytes!("../../render-cpu/tests/golden/fire-t0.png")[..],
            ),
            (
                Duration::from_millis(1300),
                &include_bytes!("../../render-cpu/tests/golden/fire-t1.3.png")[..],
            ),
        ] {
            let frame = host.frame(1, host.start + elapsed).unwrap();
            let asciimural_platform::Picture::Grid(grid) = frame.picture else {
                panic!("expected a CPU grid")
            };
            renderer.draw(grid, &frame.placement, frame.background, &mut canvas);
            let mut reader = png::Decoder::new(std::io::Cursor::new(reference))
                .read_info()
                .unwrap();
            let mut expected = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut expected).unwrap();
            assert_eq!(
                (info.width, info.height, info.color_type),
                (640, 360, png::ColorType::Rgba)
            );
            let actual = canvas.to_rgba();
            let bad = actual
                .as_chunks::<4>()
                .0
                .iter()
                .zip(expected.as_chunks::<4>().0)
                .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 2))
                .count();
            assert!(
                bad as f64 / (640.0 * 360.0) <= 0.002,
                "{bad} pixels differ from the CPU reference at {elapsed:?}"
            );
        }
    });
}

/// WARP and lavapipe are measured by CPU time. The guard slows a shader
/// that is over budget there, then stops it, on its own screen only.
#[tokio::test]
async fn an_over_budget_software_shader_is_stopped_on_its_own_screen() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "renderer = 'cpu'\n[screens.default]\nwallpaper = 'planet'\n",
    )
    .unwrap();
    let (observed, notifications) = mpsc::channel();
    let desktop = Desktop::start_with_notices(
        Endpoint::in_directory(dir.path().join("ipc")).unwrap(),
        dir.path().join("config.toml"),
        dir.path().join("wallpapers"),
        Notices::new(move |notification| {
            observed.send(notification).unwrap();
            Ok(())
        }),
    );
    desktop.call(|host| {
        for id in [1, 2] {
            host.screen(&screen(id));
            host.renderer_changed(id, Some(ActiveRenderer::Cpu));
        }
    });
    desktop.draw(1, 1).await;
    desktop.draw(2, 1).await;
    // Screen 1 uses 60% of a core, screen 2 a twentieth of that.
    let play = |seconds: u32, from: u32| {
        desktop.call(move |host| {
            let start = Instant::now() + Duration::from_secs(u64::from(from));
            for frame in 0..seconds * 10 {
                let now = start + Duration::from_millis(u64::from(frame) * 100);
                for (id, cpu) in [(1, 60), (2, 3)] {
                    host.frame(id, now).unwrap();
                    let drawn = Drawn {
                        presented: true,
                        cpu: Duration::from_millis(cpu),
                        software: true,
                        ..Drawn::default()
                    };
                    host.shown(id, now, drawn);
                }
            }
            [1, 2].map(|id| host.shows_shader(id))
        })
    };
    assert_eq!(play(5, 1), [true, true], "slowed down first");
    let mut client = desktop.connect().await;
    let now = status(&mut client).await;
    let warning = |s: &Status, name: &str| {
        let screen = s.screens.iter().find(|s| s.name == name).unwrap();
        screen.wallpaper.as_ref().unwrap().warning.clone()
    };
    let slowed = warning(&now, "DP-1").unwrap();
    assert!(slowed.contains("on the software adapter"), "{slowed}");
    let first = notifications
        .try_recv()
        .expect("warn at the first slowdown");
    assert!(first.summary.contains("DP-1"), "{first:?}");
    assert!(first.body.contains("lower the frame rate"), "{first:?}");
    assert_eq!(play(20, 6), [false, true], "then stopped");
    let now = status(&mut client).await;
    let stopped = warning(&now, "DP-1").unwrap();
    assert!(stopped.contains("too slow for this screen"), "{stopped}");
    assert_eq!(warning(&now, "DP-2"), None);
    let escalated = notifications
        .try_recv()
        .expect("stopping escalates the slowdown warning once");
    assert_eq!(escalated.urgency, Urgency::Critical, "{escalated:?}");
    assert!(
        escalated.summary.contains("stopped on DP-1"),
        "{escalated:?}"
    );
    assert_eq!(play(5, 27), [false, true], "stays stopped");
    assert!(
        notifications.try_recv().is_err(),
        "a stopped wallpaper isn't told again"
    );
}

#[tokio::test]
async fn resuming_playback_keeps_coverage_and_caps_independent() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "renderer = 'cpu'\n[playback]\nfps_cap = 8\n[screens.default]\nwallpaper = 'fire'\nfps = 60\neffects = []\n[screens.DP-2]\nfps = 2\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    desktop.draw(1, 1).await;
    desktop.draw(2, 1).await;
    let at = desktop.call(|host| {
        let at = host.start + Duration::from_secs(1);
        for id in [1, 2] {
            host.frame(id, at).unwrap();
        }
        assert_eq!(
            host.next_frame(1, at),
            Some(at + Duration::from_millis(125))
        );
        assert_eq!(
            host.next_frame(2, at),
            Some(at + Duration::from_millis(500))
        );
        host.covered(2, true);
        at
    });
    let mut client = desktop.connect().await;
    ok(&mut client, Request::Pause).await;
    assert!(status(&mut client).await.paused);
    desktop.call(move |host| {
        host.redraw(1);
        assert_eq!(host.next_frame(1, at), None);
        assert_eq!(host.next_frame(2, at), None);
    });
    ok(&mut client, Request::Resume).await;
    assert!(!status(&mut client).await.paused);
    desktop.call(move |host| {
        let cap = Duration::from_millis(125);
        let now = at + Duration::from_millis(20);
        assert_eq!(host.next_frame(1, now), Some(at + cap));
        assert_eq!(host.next_frame(2, now), None);
        let late = at + Duration::from_secs(10);
        assert!(host.next_frame(1, late).unwrap() <= late);
        host.frame(1, late).unwrap();
        assert!(host.next_frame(1, late).unwrap() >= late + cap);
        host.covered(2, false);
        assert_eq!(host.next_frame(2, late), Some(late));
    });
}

#[tokio::test]
async fn battery_changes_the_frame_deadline_without_raising_a_lower_screen_cap() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "renderer = 'cpu'\n[playback]\nsave_battery = true\nfps_cap = 20\n[screens.default]\nwallpaper = 'fire'\nfps = 60\neffects = []\n[screens.DP-2]\nfps = 5\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&Screen {
            width: 1920,
            height: 1080,
            ..screen(1)
        });
        host.screen(&Screen {
            width: 3840,
            height: 2160,
            ..screen(2)
        });
    });
    desktop.draw(1, 1).await;
    desktop.draw(2, 1).await;
    desktop.call(|host| {
        // Start on a frame boundary for both animations.
        let at = host.start + Duration::from_secs(1);
        for id in [1, 2] {
            host.frame(id, at).unwrap();
        }
        // Inject only the power notification. Check the deadlines the real
        // backends use, without a laptop, real-time sleeps or measuring jitter.
        for (battery, fast_ms) in [(false, 50), (true, 100), (false, 50)] {
            host.tx.send(Msg::Battery(battery)).unwrap();
            host.woken();
            for (id, interval) in [(1, fast_ms), (2, 200)] {
                assert_eq!(
                    host.next_frame(id, at),
                    Some(at + Duration::from_millis(interval)),
                    "screen {id}, battery: {battery}"
                );
            }
        }
    });
}

#[tokio::test]
async fn unavailable_desktop_reports_the_problem_without_stopping_control() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| host.desktop_error(Some("Can't verify Explorer. Restart the daemon.")));
    let mut client = desktop.connect().await;
    ok(&mut client, Request::Pause).await;
    let snapshot = status(&mut client).await;
    assert!(snapshot.paused && snapshot.screens.is_empty());
    assert_eq!(
        snapshot.desktop_error.as_deref(),
        Some("Can't verify Explorer. Restart the daemon.")
    );
}

#[tokio::test]
async fn session_suspension_is_independent_of_manual_pause_and_coverage() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "[screens.default]\nwallpaper = 'moon'\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.renderer_changed(1, Some(ActiveRenderer::Cpu));
    });
    desktop.draw(1, 2).await;
    let mut client = desktop.connect().await;
    desktop.call(|host| {
        host.suspended(true);
        assert_eq!(host.mouse_mode(), MouseMode::Off);
        host.redraw(1);
        assert_eq!(host.next_frame(1, Instant::now()), None);
        assert!(host.frame(1, Instant::now()).is_none());
    });
    let suspended = status(&mut client).await;
    assert!(!suspended.paused && !suspended.screens[0].covered);
    assert_eq!(suspended.screens[0].fps, 0.0);
    ok(&mut client, Request::Pause).await;
    desktop.call(|host| {
        host.suspended(false);
        assert_eq!(host.next_frame(1, Instant::now()), None);
        host.covered(1, true);
    });
    assert!(status(&mut client).await.paused);
    ok(&mut client, Request::Resume).await;
    desktop.call(|host| {
        // Advance beyond the previous frame's cap; uncover cannot bypass it.
        let now = Instant::now() + Duration::from_secs(1);
        assert_eq!(host.next_frame(1, now), None);
        host.covered(1, false);
        assert_eq!(host.next_frame(1, now), Some(now));
    });
}

#[tokio::test]
async fn desktop_recovery_keeps_pause_and_assignments_on_the_same_ipc_connection() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "[screens.DP-1]\nwallpaper = 'moon'\n[screens.DP-3]\nwallpaper = 'donut'\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        for id in [1, 2] {
            host.screen(&screen(id));
            host.renderer_changed(id, Some(ActiveRenderer::Cpu));
        }
    });
    desktop.draw(1, 2).await;
    let mut client = desktop.connect().await;
    let before = status(&mut client).await;
    assert!(before.screens[0].fps > 0.0);
    assert_eq!(
        before.screens[0].wallpaper.as_ref().unwrap().selection,
        "moon"
    );

    desktop.call(|host| {
        host.renderer_changed(1, None);
        host.renderer_changed(2, None);
        host.desktop_error(Some("Start Windows Explorer to restore wallpapers."));
    });
    let absent = status(&mut client).await;
    assert_eq!(absent.screens[0].fps, 0.0);
    assert!(absent.screens.iter().all(|s| s.renderer.is_none()));
    assert_eq!(
        absent.desktop_error.as_deref(),
        Some("Start Windows Explorer to restore wallpapers.")
    );
    ok(&mut client, Request::Pause).await;
    desktop.call(|host| {
        host.screen_removed(2);
        host.screen(&screen(3));
        host.renderer_changed(3, Some(ActiveRenderer::Cpu));
    });
    // Adding a screen doesn't prove its neighbour's presentation recovered.
    assert_eq!(
        status(&mut client).await.desktop_error,
        absent.desktop_error
    );
    desktop.call(|host| {
        host.renderer_changed(1, Some(ActiveRenderer::Cpu));
        host.redraw(1);
        host.desktop_error(None);
        assert_eq!(host.next_frame(1, Instant::now()), None);
    });
    let recovered = status(&mut client).await;
    assert!(recovered.paused && recovered.desktop_error.is_none());
    assert_eq!(
        recovered.screens.iter().map(|s| s.id).collect::<Vec<_>>(),
        [1, 3]
    );
    assert_eq!(recovered.screens[0].wallpaper, before.screens[0].wallpaper);
    ok(&mut client, Request::Resume).await;
    desktop.draw(3, 1).await;
    let resumed = status(&mut client).await;
    assert!(!resumed.paused);
    assert_eq!(
        resumed.screens[1].wallpaper.as_ref().unwrap().selection,
        "donut"
    );
}

fn gpu(name: &str, backend: GpuBackend, class: GpuClass) -> AdapterId {
    AdapterId {
        name: name.into(),
        backend,
        class,
    }
}

async fn resources(client: &mut Client) -> asciimural_ipc::Resources {
    match client.request(Request::Resources).await.unwrap() {
        Response::Resources { resources } => resources,
        other => panic!("{other:?}"),
    }
}

/// Two screens on one GPU and one on the software adapter; then the GPU is
/// lost, screens go, and nothing of them stays.
#[tokio::test]
async fn resources_name_each_screens_adapter_and_forget_what_is_gone() {
    use asciimural_platform::{Drawn, ScreenGpu};
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let mut client = desktop.connect().await;
    let geforce = || gpu("GeForce", GpuBackend::Dx12, GpuClass::DiscreteGpu);
    let warp = || gpu("WARP", GpuBackend::Dx12, GpuClass::Cpu);
    desktop.call(|host| {
        for id in [1, 2, 3, 4] {
            host.screen(&screen(id));
        }
    });
    // Installing a prepared scene starts its numbers afresh: report frames
    // only after every screen has one, as a backend would.
    timeout(WAIT, async {
        while !desktop.call(|host| (1..=4).all(|id| host.view_mut(id).is_some())) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("scenes prepared");
    desktop.call(move |host| {
        for id in [1, 2] {
            host.gpu_changed(id, ScreenGpu::Used(geforce()));
            host.renderer_changed(id, Some(ActiveRenderer::Gpu));
        }
        for id in [3, 4] {
            host.renderer_changed(id, Some(ActiveRenderer::Cpu));
        }
        host.adapters(Adapters {
            gpu: Some(geforce().to_string()),
            gpu_memory: 5,
            software: Some(warp()),
        });
        for (id, software, video_memory) in [(1, false, 100), (2, false, 30), (3, true, 0)] {
            let drawn = Drawn {
                presented: true,
                software,
                video_memory,
                ..Drawn::default()
            };
            host.shown(id, Instant::now(), drawn);
        }
    });
    let all = resources(&mut client).await;
    let adapters: Vec<_> = all
        .screens
        .iter()
        .map(|s| s.adapter.as_ref().map(ToString::to_string))
        .collect();
    let on_gpu = Some("GeForce · DirectX 12 · discrete".to_owned());
    assert_eq!(
        adapters,
        [
            on_gpu.clone(),
            on_gpu,
            Some("WARP · DirectX 12 · software".into()),
            None
        ]
    );
    let adapter = all.screens[0].adapter.as_ref().unwrap();
    assert_eq!((&*adapter.backend, &*adapter.kind), ("dx12", "discrete"));
    assert!(all.screens[0].fps > 0.0);
    assert_eq!(all.video_bytes, 135, "the shared device counts once");
    let video = all.daemon.video.as_ref().unwrap();
    assert_eq!(all.daemon.video_driver_bytes, video.local());

    // The GPU is lost. Both screens wait for another path.
    desktop.call(|host| {
        for id in [1, 2] {
            host.gpu_changed(id, ScreenGpu::Unused);
            host.renderer_changed(id, None);
        }
        host.adapters(Adapters::default());
    });
    let lost = resources(&mut client).await;
    assert_eq!((lost.gpu, lost.software, lost.video_bytes), (None, None, 0));
    for s in &lost.screens {
        assert_eq!((&s.adapter, s.video_bytes), (&None, 0), "{}", s.name);
    }
    assert_eq!(lost.screens[0].fps, 0.0);

    // An unplugged screen takes its numbers along, and a late report about
    // it doesn't bring them back.
    desktop.call(move |host| {
        host.gpu_changed(1, ScreenGpu::Used(geforce()));
        host.renderer_changed(1, Some(ActiveRenderer::Gpu));
        host.screen_removed(1);
        host.gpu_changed(1, ScreenGpu::Used(geforce()));
        host.shown(
            1,
            Instant::now(),
            Drawn {
                presented: true,
                video_memory: 100,
                ..Drawn::default()
            },
        );
        host.screen(&screen(1));
        host.renderer_changed(1, Some(ActiveRenderer::Gpu));
    });
    let back = resources(&mut client).await;
    let first = back.screens.iter().find(|s| s.id == 1).unwrap();
    assert_eq!((&first.adapter, first.video_bytes), (&None, 0));
    assert_eq!(first.video_estimate(), None, "unknown until it draws");
}

#[tokio::test]
async fn the_gpu_setting_reaches_the_host_and_status_says_what_really_runs() {
    use asciimural_platform::{GpuPreference, ScreenGpu};
    let iris = || ScreenGpu::Used(gpu("Iris", GpuBackend::Vulkan, GpuClass::IntegratedGpu));
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let (_, mut sub) = desktop.connect().await.subscribe().await.unwrap();
    let mut client = desktop.connect().await;
    desktop.call(move |host| {
        assert_eq!(*host.gpu_preference(), GpuPreference::Auto);
        host.screen(&screen(1));
        host.gpu_changed(1, iris());
        host.renderer_changed(1, Some(ActiveRenderer::Gpu));
    });
    let current = status(&mut client).await;
    let shown = (&current.screens[0].gpu, &current.screens[0].gpu_problem);
    assert_eq!(shown, (&Some("Iris (Vulkan, IntegratedGpu)".into()), &None));

    let Response::Settings { toml, .. } = client.request(Request::GetSettings).await.unwrap()
    else {
        panic!("settings")
    };
    let edited = toml.replace("gpu = \"auto\"", "gpu = \"Radeon\"");
    assert_ne!(edited, toml);
    let set = Request::SetSettings {
        expected: toml,
        toml: edited,
    };
    ok(&mut client, set).await;
    let applied = desktop.call(|host| (host.gpu_preference().clone(), host.renderer_mode(1)));
    let named = GpuPreference::Named("Radeon".into());
    assert_eq!(applied, (named, RendererMode::Auto), "nothing else changed");

    desktop.call(|host| {
        host.gpu_changed(1, ScreenGpu::Unavailable("\"Radeon\" was not found".into()));
        host.renderer_changed(1, Some(ActiveRenderer::Cpu));
    });
    event(&mut sub, |e| {
        matches!(e, Event::ScreenChanged { screen }
            if screen.gpu.is_none()
                && screen.gpu_problem.as_deref() == Some("\"Radeon\" was not found"))
    })
    .await;
    desktop.call(|host| host.gpu_changed(1, ScreenGpu::Unused));
    let current = status(&mut client).await;
    assert_eq!(current.screens[0].gpu_problem, None);
}

#[tokio::test]
async fn status_observes_presentations_and_subscribers_can_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let (observed, warnings) = mpsc::channel();
    let desktop = Desktop::start_with_notices(
        Endpoint::in_directory(dir.path().join("ipc")).unwrap(),
        dir.path().join("config.toml"),
        dir.path().join("wallpapers"),
        Notices::new(move |notification| {
            observed.send(notification).unwrap();
            Ok(())
        }),
    );
    let (initial, mut sub) = desktop.connect().await.subscribe().await.unwrap();
    assert!(initial.screens.is_empty());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
        host.renderer_changed(1, Some(ActiveRenderer::Cpu));
        host.renderer_changed(2, Some(ActiveRenderer::Gpu));
    });
    event(
        &mut sub,
        |e| matches!(e, Event::ScreenAdded { screen } if screen.id == 1),
    )
    .await;
    desktop.draw(1, 7).await;
    desktop.draw(2, 1).await;
    event(&mut sub, |e| {
        matches!(e, Event::WallpaperChanged { id: 2, .. })
    })
    .await;
    event(
        &mut sub,
        |e| matches!(e, Event::Fps { id: 1, fps } if *fps > 0.0),
    )
    .await;
    let mut client = desktop.connect().await;
    let current = status(&mut client).await;
    let Response::Resources { resources } = client.request(Request::Resources).await.unwrap()
    else {
        panic!("missing resources");
    };
    assert_eq!(resources.daemon.pid, std::process::id());
    assert_eq!(resources.screens.len(), 2);
    assert_eq!(resources.screens[0].wallpaper, current.screens[0].wallpaper);
    assert_eq!(resources.screens[1].renderer, Some(Renderer::Gpu));
    assert_eq!(
        current.screens[0].wallpaper.as_ref().unwrap().selection,
        DEFAULT_WALLPAPER
    );
    assert_eq!(current.screens[0].renderer, Some(Renderer::Cpu));
    assert_eq!(current.screens[1].renderer, Some(Renderer::Gpu));
    // Six presented frames. Whether they read 3.0 or 2.5 depends on when
    // in the current 250 ms bucket the status is taken (see
    // `live::tests::a_burst_reads_by_the_time_passed_in_the_current_bucket`).
    let fps = current.screens[0].fps;
    assert!(fps == 3.0 || fps == 2.5, "six frames read {fps} fps");
    assert_eq!(current.screens[1].fps, 0.0);
    event(
        &mut sub,
        |e| matches!(e, Event::Fps { id: 1, fps } if *fps == 0.0),
    )
    .await;
    assert_eq!(status(&mut client).await.screens[0].fps, 0.0);

    ok(&mut client, Request::Pause).await;
    event(&mut sub, |e| {
        matches!(e, Event::PlaybackChanged { paused: true })
    })
    .await;
    assert!(desktop.call(|host| host.next_frame(1, Instant::now()).is_none()));
    let missing = dir.path().join("missing.asc");
    let edited = format!("[screens.DP-1]\nwallpaper = '{}'\n", missing.display());
    fs::write(dir.path().join("config.toml"), edited).unwrap();
    event(&mut sub, |e| {
        matches!(e, Event::SettingsChanged { disk_error: None })
    })
    .await;
    assert_eq!(
        status(&mut client).await.screens[0]
            .wallpaper
            .as_ref()
            .unwrap()
            .selection,
        DEFAULT_WALLPAPER
    );
    assert!(
        warnings.try_recv().is_err(),
        "the assignment has not played yet"
    );
    ok(&mut client, Request::Resume).await;
    assert!(desktop.call(|host| host.next_frame(1, Instant::now()).is_some()));
    desktop.draw(1, 2).await;
    let warning = warnings
        .try_recv()
        .expect("warn after reporting the error wallpaper");
    assert!(warning.summary.contains("DP-1"), "{warning:?}");
    event(
        &mut sub,
        |e| matches!(e, Event::WallpaperChanged { id: 1, wallpaper } if wallpaper.error),
    )
    .await;
    assert_eq!(
        status(&mut client).await.screens[0]
            .wallpaper
            .as_ref()
            .unwrap()
            .name,
        "error"
    );
    desktop.call(|host| {
        host.renderer_changed(2, Some(ActiveRenderer::Cpu));
        host.screen_removed(1);
    });
    event(&mut sub, |e| {
        matches!(
            e,
            Event::RendererChanged {
                id: 2,
                renderer: Some(Renderer::Cpu)
            }
        )
    })
    .await;
    event(&mut sub, |e| matches!(e, Event::ScreenRemoved { id: 1 })).await;
    let (current, _) = desktop.connect().await.subscribe().await.unwrap();
    assert_eq!(current.screens.len(), 1);
    assert_eq!(current.screens[0].id, 2);
    drop(desktop);
    assert!(
        timeout(WAIT, async { while sub.next_event().await.is_ok() {} })
            .await
            .is_ok()
    );
    let restarted = Desktop::start(dir.path());
    let (current, _) = restarted.connect().await.subscribe().await.unwrap();
    assert!(!current.paused);
    assert!(current.screens.is_empty());
}

#[tokio::test]
async fn protocol_errors_and_partial_clients_do_not_stop_the_service() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let frames = [
        (
            br#"{"version":99,"id":14,"request":"future_command"}
"#
            .as_slice(),
            ErrorCode::Version,
            Some(14),
        ),
        (
            b"{\"version\":3,\"id\":15,\"request\":\"unknown\"}\n",
            ErrorCode::Protocol,
            Some(15),
        ),
        (
            b"{\"version\":3,\"id\":16,\"request\":\"status\",\"ignored\":\"\xff\"}\n",
            ErrorCode::Protocol,
            None,
        ),
    ];
    for (line, code, id) in frames {
        let mut stream = desktop.endpoint.connect().await.unwrap();
        stream.write_all(line).await.unwrap();
        let mut lines = Lines::new(stream);
        let reply = timeout(WAIT, lines.read()).await.unwrap().unwrap().unwrap();
        let ServerFrame {
            version,
            id: got,
            message,
        } = serde_json::from_slice(&reply).unwrap();
        assert_eq!(version, asciimural_ipc::PROTOCOL_VERSION);
        assert_eq!(got, id);
        assert!(matches!(message, Message::Error { error } if error.code == code));
    }
    let mut partial = desktop.endpoint.connect().await.unwrap();
    partial.write_all(b"{\"version\":3,").await.unwrap();
    assert!(
        status(&mut desktop.connect().await)
            .await
            .screens
            .is_empty()
    );
    partial
        .write_all(
            b"\"id\":1,\"request\":\"status\"}\n{\"version\":3,\"id\":2,\"request\":\"status\"}\n",
        )
        .await
        .unwrap();
    let mut lines = Lines::new(partial);
    for id in 1..=2 {
        let reply = timeout(WAIT, lines.read()).await.unwrap().unwrap().unwrap();
        let ServerFrame {
            id: got, message, ..
        } = serde_json::from_slice(&reply).unwrap();
        assert_eq!(got, Some(id));
        assert!(matches!(
            message,
            Message::Response {
                response: Response::Status { .. }
            }
        ));
    }
    let mut stream = desktop.endpoint.connect().await.unwrap();
    timeout(WAIT, stream.write_all(&vec![b'x'; MAX_LINE_BYTES + 1]))
        .await
        .unwrap()
        .unwrap();
    let reply = timeout(WAIT, Lines::new(stream).read())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8(reply).unwrap().contains("exceeds"));
    assert!(
        status(&mut desktop.connect().await)
            .await
            .screens
            .is_empty()
    );
}

#[tokio::test]
async fn coverage_pauses_only_with_the_switch_on_and_forgets_unplugged_screens() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "[playback]\npause_behind_fullscreen = false\n",
    )
    .unwrap();
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    desktop.draw(1, 1).await;
    desktop.draw(2, 1).await;
    let later = || Instant::now() + Duration::from_secs(1);
    desktop.call(move |host| {
        host.covered(2, true);
        assert!(host.next_frame(2, later()).is_some(), "the switch is off");
    });
    let mut client = desktop.connect().await;
    let covered = |s: &Status, id| s.screens.iter().find(|v| v.id == id).unwrap().covered;
    assert!(covered(&status(&mut client).await, 2));
    let Response::Settings { toml, .. } = client.request(Request::GetSettings).await.unwrap()
    else {
        panic!("expected settings")
    };
    let edited = toml.replace(
        "pause_behind_fullscreen = false",
        "pause_behind_fullscreen = true",
    );
    assert_ne!(edited, toml);
    let set = Request::SetSettings {
        expected: toml,
        toml: edited,
    };
    ok(&mut client, set).await;
    desktop.call(move |host| {
        assert_eq!(host.next_frame(2, later()), None);
        assert!(host.next_frame(1, later()).is_some());
        // Unplugged while covered, then back as a new screen.
        host.screen_removed(2);
        host.screen(&screen(3));
    });
    desktop.draw(3, 1).await;
    let now = status(&mut client).await;
    assert!(!covered(&now, 3) && now.screens.iter().all(|s| s.id != 2));
    desktop.call(move |host| assert!(host.next_frame(3, later()).is_some()));
}
