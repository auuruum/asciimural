//! The optional tray icon: Pause or Resume, Next wallpaper, Open asciimural.
//! It runs on its own thread and sends its commands over the daemon's own
//! IPC socket, so they take the same path as the CLI's.

use std::sync::Arc;

use crate::live::Live;

/// Starts and stops the tray icon to follow `system.tray`.
pub(crate) struct Tray {
    live: Arc<Live>,
    #[cfg(all(unix, not(target_os = "macos")))]
    handle: Option<ksni::blocking::Handle<sni::Icon>>,
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    warned: bool,
}

impl Tray {
    pub fn new(live: Arc<Live>) -> Self {
        Tray {
            live,
            #[cfg(all(unix, not(target_os = "macos")))]
            handle: None,
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            warned: false,
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn enable(&mut self, on: bool) {
        if self.handle.as_ref().is_some_and(|h| h.is_closed()) {
            self.handle = None;
        }
        match (on, self.handle.take()) {
            (true, Some(handle)) => self.handle = Some(handle),
            (true, None) => match sni::start(self.live.clone()) {
                Ok(handle) => self.handle = Some(handle),
                Err(e) => log::warn!("no tray icon: {e}"),
            },
            (false, Some(handle)) => {
                handle.shutdown().wait();
            }
            (false, None) => {}
        }
    }

    #[cfg(not(all(unix, not(target_os = "macos"))))]
    pub fn enable(&mut self, on: bool) {
        let _ = &self.live;
        if on && !std::mem::replace(&mut self.warned, true) {
            log::info!(
                "the tray icon is not supported yet on this platform \
                 (planned with the Windows and macOS backends)"
            );
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sni {
    use std::sync::Arc;

    use asciimural_ipc::{Event, Request};
    use asciimural_render_cpu::Font;
    use ksni::blocking::TrayMethods;
    use ksni::menu::StandardItem;

    use crate::live::Live;

    /// Sends `request` to this daemon from a short-lived thread.
    fn send(request: Request) {
        let _ = std::thread::Builder::new()
            .name("tray-command".into())
            .spawn(move || {
                let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                    let endpoint = asciimural_ipc::Endpoint::current()?;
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
    }

    pub fn start(live: Arc<Live>) -> Result<ksni::blocking::Handle<Icon>, ksni::Error> {
        let (_, mut events) = live.subscribe();
        let handle = Icon { live }.spawn()?;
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
                    activate: Box::new(move |_: &mut Icon| {
                        send(if paused {
                            Request::Resume
                        } else {
                            Request::Pause
                        })
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Next wallpaper".into(),
                    activate: Box::new(|_: &mut Icon| send(Request::Next)),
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
            ]
        }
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
