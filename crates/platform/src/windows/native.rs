//! Keep cross-process window operations off the Host thread. Even creating a
//! child can wait on Explorer. There is at most one canvas in flight.

#[cfg(windows)]
mod shell;
#[cfg(test)]
mod tests;

use std::sync::mpsc::{self, RecvTimeoutError};
#[cfg(windows)]
use std::thread;
use std::time::{Duration, Instant};

use asciimural_render_cpu::{Canvas, Font, PixelFormat, Renderer};

use crate::{
    ActiveRenderer, Drawn, Error, Host, Picture, RendererMode, Screen, ScreenId, Waker, process,
};

const PRIMARY: ScreenId = 1;

enum Event {
    Wake,
    Attached(Screen, Pump),
    Invalidate,
    Presented(Canvas),
    Failed(&'static str),
    #[cfg(windows)]
    Quit,
}

struct Pump {
    frames: mpsc::Sender<Option<Canvas>>,
    wake: Box<dyn Fn() -> bool + Send>,
}

impl Pump {
    fn send(&self, frame: Option<Canvas>) -> Result<(), &'static str> {
        if self.frames.send(frame).is_ok() && (self.wake)() {
            Ok(())
        } else {
            Err("Lost the wallpaper window. Restart Explorer and the daemon.")
        }
    }
}

struct Desktop {
    pump: Pump,
    renderer: Renderer,
    canvas: Option<Canvas>,
    started: Option<Duration>,
}

impl Drop for Pump {
    fn drop(&mut self) {
        let _ = self.send(None);
    }
}

impl Desktop {
    fn draw(&mut self, host: &mut dyn Host, now: Instant) -> Result<(), &'static str> {
        if host.renderer_mode(PRIMARY) == RendererMode::Gpu {
            host.wallpaper_failed(
                PRIMARY,
                "Windows playback needs CPU or Auto. Change the renderer setting.",
            );
        } else if host.shows_shader(PRIMARY) {
            host.wallpaper_failed(
                PRIMARY,
                "Windows shader playback isn't available yet. Choose a static wallpaper.",
            );
        }
        self.started = process::cpu_time();
        let Some(frame) = host.frame(PRIMARY, now) else {
            return Ok(());
        };
        let Picture::Grid(grid) = frame.picture else {
            host.wallpaper_failed(PRIMARY, "Choose a static wallpaper for Windows playback.");
            host.redraw(PRIMARY);
            return Ok(());
        };
        let mut canvas = self
            .canvas
            .take()
            .expect("only draw with a returned canvas");
        self.renderer
            .draw(grid, &frame.placement, frame.background, &mut canvas);
        self.pump.send(Some(canvas))
    }
}

#[cfg(windows)]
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
    serve(&mut *host, events);
    // Never hold shutdown hostage to a hung shell. Windows destroys the
    // thread's windows on process exit even if it can't pump messages.
    if stopped.recv_timeout(Duration::from_millis(250)).is_ok() {
        let _ = worker.join();
    }
    Ok(())
}

fn serve(host: &mut dyn Host, events: mpsc::Receiver<Event>) {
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
                    if let Err(message) = d.draw(host, Instant::now()) {
                        Some(Event::Failed(message))
                    } else {
                        continue;
                    }
                }
            },
        };
        match event {
            Some(Event::Wake) => host.woken(),
            Some(Event::Attached(screen, pump)) => {
                probe_deadline = None;
                host.screen(&screen);
                host.renderer_changed(PRIMARY, Some(ActiveRenderer::Cpu));
                desktop = Some(Desktop {
                    pump,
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
            #[cfg(windows)]
            Some(Event::Quit) => break,
            None => break,
            _ => {}
        }
    }
}
