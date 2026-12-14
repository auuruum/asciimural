//! Keep cross-process window operations off the Host thread. Even creating a
//! child can wait on Explorer. There is at most one canvas in flight.

mod shell;

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use asciimural_render_cpu::{Canvas, Font, PixelFormat, Renderer};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};

use crate::{
    ActiveRenderer, Drawn, Error, Host, Picture, RendererMode, Screen, ScreenId, Waker, process,
};

const PRIMARY: ScreenId = 1;

enum Event {
    Wake,
    Attached(Screen, u32, mpsc::Sender<Option<Canvas>>),
    Invalidate,
    Presented(Canvas),
    Failed(&'static str),
    Quit,
}

struct Desktop {
    thread_id: u32,
    frames: mpsc::Sender<Option<Canvas>>,
    renderer: Renderer,
    canvas: Option<Canvas>,
    started: Option<Duration>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: ask the pump to destroy its own child, even if it is idle.
        // A disconnected receiver means the worker has already stopped.
        if self.frames.send(None).is_ok() {
            unsafe { PostThreadMessageW(self.thread_id, WM_APP, 0, 0) };
        }
    }
}

impl Desktop {
    fn draw(&mut self, host: &mut dyn Host, now: Instant) -> Result<(), &'static str> {
        if host.renderer_mode(PRIMARY) == RendererMode::Gpu {
            return Err(
                "Windows playback needs CPU or Auto. Change renderer and restart the daemon.",
            );
        }
        if host.shows_shader(PRIMARY) {
            host.shader_failed(
                PRIMARY,
                "Windows shader playback isn't available yet. Choose a static wallpaper.",
            );
        }
        self.started = process::cpu_time();
        let Some(frame) = host.frame(PRIMARY, now) else {
            return Ok(());
        };
        let Picture::Grid(grid) = frame.picture else {
            return Err("Choose a static wallpaper and restart the daemon.");
        };
        let mut canvas = self
            .canvas
            .take()
            .expect("only draw with a returned canvas");
        self.renderer
            .draw(grid, &frame.placement, frame.background, &mut canvas);
        self.frames.send(Some(canvas)).map_err(|_| shell::LOST)?;
        // SAFETY: the worker created its message queue before Attached. No
        // pointers or resources are passed through the OS message queue.
        if unsafe { PostThreadMessageW(self.thread_id, WM_APP, 0, 0) } == 0 {
            return Err(shell::LOST);
        }
        Ok(())
    }
}

pub fn run(mut host: Box<dyn Host>) -> Result<(), Error> {
    let (send, events) = mpsc::channel();
    let wake = send.clone();
    host.started(Waker::new(move || {
        let _ = wake.send(Event::Wake);
    }))?;
    let (finished, stopped) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("Explorer wallpaper".into())
        .spawn(move || {
            let result = shell::run(&send);
            let _ = finished.send(());
            let _ = send.send(match result {
                Ok(()) => Event::Quit,
                Err(reason) => Event::Failed(reason),
            });
        })
        .map_err(|e| Error::Failed(format!("can't start desktop thread: {e}")))?;
    let mut desktop: Option<Desktop> = None;
    let mut probe_deadline = Some(Instant::now() + Duration::from_secs(3));
    while !host.should_quit() {
        let now = Instant::now();
        let due = desktop
            .as_ref()
            .and_then(|d| d.canvas.as_ref())
            .and_then(|_| host.next_frame(PRIMARY, now))
            .or(probe_deadline);
        let event = match due {
            None => events.recv().ok(),
            Some(deadline) => match events.recv_timeout(deadline.saturating_duration_since(now)) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Disconnected) => None,
                Err(RecvTimeoutError::Timeout) => {
                    let Some(d) = desktop.as_mut() else {
                        host.desktop_error(
                            "Explorer isn't responding. Restart Explorer and the daemon.",
                        );
                        probe_deadline = None;
                        continue;
                    };
                    if let Err(message) = d.draw(&mut *host, Instant::now()) {
                        Some(Event::Failed(message))
                    } else {
                        continue;
                    }
                }
            },
        };
        match event {
            Some(Event::Wake) => host.woken(),
            Some(Event::Attached(screen, thread_id, frames)) => {
                probe_deadline = None;
                host.screen(&screen);
                host.renderer_changed(PRIMARY, Some(ActiveRenderer::Cpu));
                desktop = Some(Desktop {
                    thread_id,
                    frames,
                    renderer: Renderer::new(Font::bundled()),
                    canvas: Some(Canvas::new(screen.width, screen.height, PixelFormat::Bgra)),
                    started: None,
                });
            }
            Some(Event::Invalidate) if desktop.is_some() => host.redraw(PRIMARY),
            Some(Event::Presented(canvas)) if desktop.is_some() => {
                let d = desktop.as_mut().unwrap();
                d.canvas = Some(canvas);
                let cpu = process::cpu_time()
                    .zip(d.started)
                    .map(|(end, start)| end.saturating_sub(start))
                    .unwrap_or_default();
                host.shown(
                    PRIMARY,
                    Instant::now(),
                    Drawn {
                        presented: true,
                        cpu,
                        ..Default::default()
                    },
                );
            }
            Some(Event::Failed(message)) => {
                if desktop.take().is_some() {
                    host.screen_removed(PRIMARY);
                }
                host.desktop_error(message);
                // No desktop left, but IPC and the daemon waker stay live.
                while !host.should_quit() {
                    match events.recv() {
                        Ok(Event::Wake) => host.woken(),
                        Ok(_) => continue,
                        Err(_) => break,
                    }
                }
                break;
            }
            Some(Event::Quit) | None => break,
            _ => {}
        }
    }
    drop(desktop);
    // Never hold shutdown hostage to a hung shell. Windows destroys the
    // thread's windows on process exit even if it can't pump messages.
    if stopped.recv_timeout(Duration::from_millis(250)).is_ok() {
        let _ = worker.join();
    }
    Ok(())
}
