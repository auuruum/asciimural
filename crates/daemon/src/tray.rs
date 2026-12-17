//! The optional tray icon, owned by the daemon so it outlives the manager.
//! Playback commands use the same IPC path as the CLI. Quit wakes the
//! backend directly, even when playback is paused.
//!
//! Linux: StatusNotifierItem. Windows: a notification-area icon
//! (`asciimural_platform::tray`) with the behavior in `windows`. macOS
//! still logs that it is not supported yet.

use std::sync::Arc;

use asciimural_ipc::Endpoint;
use asciimural_platform::Waker;

use crate::live::Live;

#[cfg(any(windows, test))]
mod windows;

/// Starts and stops the tray icon to follow `system.tray`.
pub(crate) struct Tray {
    endpoint: Endpoint,
    live: Arc<Live>,
    waker: Waker,
    #[cfg(all(unix, not(target_os = "macos")))]
    handle: Option<ksni::blocking::Handle<sni::Icon>>,
    #[cfg(windows)]
    icon: Option<asciimural_platform::tray::Tray>,
    #[cfg(windows)]
    portable: bool,
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    warned: bool,
}

impl Tray {
    pub fn new(endpoint: Endpoint, live: Arc<Live>, waker: Waker, portable: bool) -> Self {
        #[cfg(not(windows))]
        let _ = portable;
        Tray {
            endpoint,
            live,
            waker,
            #[cfg(all(unix, not(target_os = "macos")))]
            handle: None,
            #[cfg(windows)]
            icon: None,
            #[cfg(windows)]
            portable,
            #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
            warned: false,
        }
    }

    /// Record the terminal event before waking the desktop. Also used by
    /// IPC Quit when the optional tray is disabled or unavailable.
    pub fn quit(&self) -> std::io::Result<()> {
        quit(&self.endpoint, &self.live, &self.waker)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn enable(&mut self, on: bool) {
        if self.handle.as_ref().is_some_and(|h| h.is_closed()) {
            self.handle = None;
        }
        match (on, self.handle.take()) {
            (true, Some(handle)) => self.handle = Some(handle),
            (true, None) => {
                match sni::start(self.endpoint.clone(), self.live.clone(), self.waker.clone()) {
                    Ok(handle) => self.handle = Some(handle),
                    Err(e) => log::warn!("no tray icon: {e}"),
                }
            }
            (false, Some(handle)) => {
                handle.shutdown().wait();
            }
            (false, None) => {}
        }
    }

    #[cfg(windows)]
    pub fn notify(&self, notification: asciimural_platform::notify::Notification) {
        if let Some(icon) = &self.icon
            && let Err(error) = icon.notify(notification)
        {
            log::debug!("desktop wallpaper notification not queued: {error}");
        }
    }

    /// Follows `system.tray`. Turning it off removes the icon; a lost shell
    /// is handled inside the icon, a lost icon thread by starting a new one.
    #[cfg(windows)]
    pub fn enable(&mut self, on: bool) {
        use asciimural_platform::login::WindowsStartup;

        let start = || {
            let exe = std::env::current_exe()?;
            let exe = exe
                .to_str()
                .ok_or_else(|| std::io::Error::other("the executable path isn't valid Unicode"))?;
            let backend = windows::System {
                endpoint: self.endpoint.clone(),
                live: self.live.clone(),
                waker: self.waker.clone(),
                startup: WindowsStartup::new(exe, self.portable),
            };
            let icon = asciimural_platform::tray::start(windows::Menu::new(Arc::new(backend))?)?;
            log::info!("tray icon on");
            Ok(icon)
        };
        windows::reconcile(&mut self.icon, on, |icon| icon.is_alive(), start);
    }

    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    pub fn enable(&mut self, on: bool) {
        let _ = (&self.endpoint, &self.live, &self.waker);
        if on && !std::mem::replace(&mut self.warned, true) {
            log::info!(
                "the tray icon is not supported yet on this platform \
                 (planned with the Windows and macOS backends)"
            );
        }
    }
}

/// Record the terminal event before waking the desktop.
fn quit(endpoint: &Endpoint, live: &Live, waker: &Waker) -> std::io::Result<()> {
    endpoint.signal_app_quit()?;
    live.quit();
    waker.wake();
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sni {
    use std::sync::Arc;

    use asciimural_ipc::{Endpoint, Event, Request};
    use asciimural_platform::Waker;
    use asciimural_render_cpu::Font;
    use ksni::blocking::TrayMethods;
    use ksni::menu::StandardItem;

    use crate::live::Live;

    /// Sends `request` to this daemon from a short-lived thread.
    fn send(endpoint: Endpoint, request: Request) {
        let _ = std::thread::Builder::new()
            .name("tray-command".into())
            .spawn(move || {
                let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    runtime.block_on(async {
                        asciimural_ipc::Client::connect(&endpoint)
                            .await?
                            .request(request)
                            .await
                    })?;
                    Ok(())
                })();
                if let Err(e) = result {
                    log::warn!("tray: {e}");
                }
            });
    }

    /// Opens the app, detached from the daemon.
    fn open_app() {
        let result = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
        });
        match result {
            // Reap it so it doesn't linger as a zombie.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => log::warn!("tray: can't open the app: {e}"),
        }
    }

    pub struct Icon {
        live: Arc<Live>,
        waker: Waker,
        endpoint: Endpoint,
    }

    pub fn start(
        endpoint: Endpoint,
        live: Arc<Live>,
        waker: Waker,
    ) -> Result<ksni::blocking::Handle<Icon>, Box<dyn std::error::Error>> {
        let (_, mut events) = live.subscribe();
        let handle = Icon {
            live,
            waker,
            endpoint,
        }
        .spawn()?;
        // Relabel Pause/Resume when playback changes.
        let watcher = handle.clone();
        let _ = std::thread::Builder::new()
            .name("tray-status".into())
            .spawn(move || {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    match events.blocking_recv() {
                        Ok(Event::PlaybackChanged { .. }) | Err(RecvError::Lagged(_)) => {
                            if watcher.update(|_| ()).is_none() {
                                break;
                            }
                        }
                        Ok(Event::Quit) => break,
                        Ok(_) if watcher.is_closed() => break,
                        Ok(_) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
        log::info!("tray icon on");
        Ok(handle)
    }

    impl ksni::Tray for Icon {
        fn id(&self) -> String {
            "asciimural".into()
        }

        fn title(&self) -> String {
            "asciimural".into()
        }

        fn icon_name(&self) -> String {
            "asciimural".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            [22, 32, 48].into_iter().map(icon).collect()
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            open_app();
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let paused = self.live.status().paused;
            vec![
                StandardItem {
                    label: if paused { "Resume" } else { "Pause" }.into(),
                    activate: Box::new(move |icon: &mut Icon| {
                        send(
                            icon.endpoint.clone(),
                            if paused {
                                Request::Resume
                            } else {
                                Request::Pause
                            },
                        )
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Next wallpaper".into(),
                    activate: Box::new(|icon: &mut Icon| {
                        send(icon.endpoint.clone(), Request::Next)
                    }),
                    ..Default::default()
                }
                .into(),
                ksni::MenuItem::Separator,
                StandardItem {
                    label: "Open asciimural".into(),
                    activate: Box::new(|_: &mut Icon| open_app()),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Quit asciimural".into(),
                    activate: Box::new(|icon: &mut Icon| {
                        // Mark Quit before any window can see it and exit, so
                        // a window opened later never inherits the marker.
                        if let Err(e) = icon.endpoint.signal_app_quit() {
                            log::warn!("tray: can't record Quit for the app: {e}");
                        }
                        icon.live.quit();
                        icon.waker.wake();
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    #[tokio::test]
    async fn quit_wakes_paused_desktop_and_reaches_app_before_shutdown() {
        use asciimural_ipc::{Client, Endpoint};
        use ksni::Tray;
        use std::sync::mpsc;

        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_directory(dir.path().join("ipc")).unwrap();
        let live = Arc::new(Live::new());
        live.pause(true);
        let (work, _inbox) = mpsc::channel();
        let server = crate::server::Server::start(endpoint.clone(), live.clone(), work).unwrap();
        let client = Client::connect(&endpoint).await.unwrap();
        let (status, mut app) = client.subscribe().await.unwrap();
        assert!(status.paused);

        let (wake, woken) = mpsc::channel();
        let window = endpoint.try_lock_app().unwrap().unwrap();
        let mut icon = Icon {
            live,
            waker: Waker::new(move || wake.send(()).unwrap()),
            endpoint: endpoint.clone(),
        };
        let Some(ksni::MenuItem::Standard(quit)) = icon.menu().pop() else {
            panic!("expected Quit at the bottom of the tray menu");
        };
        assert_eq!(quit.label, "Quit asciimural");
        (quit.activate)(&mut icon);
        woken.try_recv().unwrap();
        assert!(icon.live.quitting());
        // The marker exists before the window can see Quit.
        assert!(endpoint.app_quit_requested());
        assert_eq!(app.next_event().await.unwrap(), Event::Quit);
        drop(server);
        assert!(app.next_event().await.is_err());
        // A disconnected window still sees it after a restart,
        let _restart = endpoint.bind().await.unwrap();
        assert!(endpoint.app_quit_requested());
        // and the shutdown writes nothing for the window that replaces it.
        drop(window);
        let _next_window = endpoint.try_lock_app().unwrap().unwrap();
        assert!(!endpoint.app_quit_requested());
    }

    /// An `@` in JetBrains Mono, light grey on transparent, `size` pixels
    /// square, as ARGB32 in network byte order.
    fn icon(size: i32) -> ksni::Icon {
        let font = Font::bundled();
        let px = size as f32 * 0.95;
        let (m, coverage) = font.rasterize('@', px);
        let mut data = vec![0u8; (size * size * 4) as usize];
        let ox = (size - m.width as i32) / 2;
        let oy = (size - m.height as i32) / 2;
        for y in 0..m.height as i32 {
            for x in 0..m.width as i32 {
                let (tx, ty) = (x + ox, y + oy);
                if !(0..size).contains(&tx) || !(0..size).contains(&ty) {
                    continue;
                }
                let a = coverage[(y * m.width as i32 + x) as usize];
                let i = ((ty * size + tx) * 4) as usize;
                data[i..i + 4].copy_from_slice(&[a, 0xed, 0xed, 0xed]);
            }
        }
        ksni::Icon {
            width: size,
            height: size,
            data,
        }
    }
}
