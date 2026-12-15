//! Keep cross-process window operations off the Host thread. Even creating a
//! child can wait on Explorer. At most one canvas per output is in flight.

#[cfg(windows)]
mod shell;
#[cfg(test)]
mod tests;
mod topology;

use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError};
#[cfg(windows)]
use std::thread;
use std::time::{Duration, Instant};

use asciimural_render_cpu::{Canvas, Font, PixelFormat, Renderer};

use crate::{
    ActiveRenderer, Drawn, Error, Host, Picture, RendererMode, Screen, ScreenId, Waker, process,
};
use topology::{DisplayPath, Outputs};

enum Event {
    Wake,
    Ready(Pump),
    Screen(Screen),
    Removed(ScreenId),
    Invalidate(ScreenId),
    Presented(ScreenId, Canvas),
    Failed(&'static str),
    #[cfg(windows)]
    Quit,
}

struct Pump {
    frames: mpsc::Sender<Option<(ScreenId, Canvas)>>,
    wake: Box<dyn Fn() -> bool + Send>,
}

impl Pump {
    fn send(&self, frame: Option<(ScreenId, Canvas)>) -> Result<(), &'static str> {
        if self.frames.send(frame).is_ok() && (self.wake)() {
            Ok(())
        } else {
            Err("Lost the wallpaper window. Restart Explorer and the daemon.")
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        let _ = self.send(None);
    }
}

struct Output {
    size: (u32, u32),
    canvas: Option<Canvas>,
    started: Option<Duration>,
}

impl Output {
    fn draw(
        &mut self,
        id: ScreenId,
        host: &mut dyn Host,
        renderer: &mut Renderer,
        pump: &Pump,
    ) -> Result<(), &'static str> {
        if host.renderer_mode(id) == RendererMode::Gpu {
            host.wallpaper_failed(
                id,
                "Windows playback needs CPU or Auto. Change the renderer setting.",
            );
        } else if host.shows_shader(id) {
            host.wallpaper_failed(
                id,
                "Windows shader playback isn't available yet. Choose a static wallpaper.",
            );
        }
        self.started = process::cpu_time();
        let Some(frame) = host.frame(id, Instant::now()) else {
            return Ok(());
        };
        let Picture::Grid(grid) = frame.picture else {
            host.wallpaper_failed(id, "Choose a static wallpaper for Windows playback.");
            host.redraw(id);
            return Ok(());
        };
        let mut canvas = self
            .canvas
            .take()
            .expect("only draw with a returned canvas");
        renderer.draw(grid, &frame.placement, frame.background, &mut canvas);
        pump.send(Some((id, canvas)))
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
    let mut outputs = BTreeMap::<ScreenId, Output>::new();
    let mut renderer = Renderer::new(Font::bundled());
    let mut pump = None;
    let mut probe_deadline = Some(Instant::now() + Duration::from_secs(3));
    while !host.should_quit() {
        let now = Instant::now();
        let next = outputs
            .iter()
            .filter(|(_, out)| out.canvas.is_some())
            .filter_map(|(&id, _)| host.next_frame(id, now).map(|time| (time, id)))
            .min();
        let due = next.map(|(time, _)| time).or(probe_deadline);
        let event = match due {
            None => events.recv().ok(),
            Some(deadline) => match events.recv_timeout(deadline.saturating_duration_since(now)) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Disconnected) => None,
                Err(RecvTimeoutError::Timeout) => {
                    let Some((_, id)) = next else {
                        host.desktop_error(
                            "Explorer isn't responding. Restart Explorer and the daemon.",
                        );
                        probe_deadline = None;
                        continue;
                    };
                    let out = outputs.get_mut(&id).unwrap();
                    if let Err(message) = out.draw(id, host, &mut renderer, pump.as_ref().unwrap())
                    {
                        Some(Event::Failed(message))
                    } else {
                        continue;
                    }
                }
            },
        };
        match event {
            Some(Event::Wake) => host.woken(),
            Some(Event::Ready(worker)) => pump = Some(worker),
            Some(Event::Screen(screen)) => {
                probe_deadline = None;
                host.screen(&screen);
                let size = (screen.width, screen.height);
                let out = outputs.entry(screen.id).or_insert_with(|| {
                    host.renderer_changed(screen.id, Some(ActiveRenderer::Cpu));
                    Output {
                        size,
                        canvas: Some(Canvas::new(screen.width, screen.height, PixelFormat::Bgra)),
                        started: None,
                    }
                });
                if out.size != size && out.canvas.is_some() {
                    out.canvas = Some(Canvas::new(screen.width, screen.height, PixelFormat::Bgra));
                }
                out.size = size;
            }
            Some(Event::Removed(id)) => {
                outputs.remove(&id);
                host.screen_removed(id);
            }
            Some(Event::Invalidate(id)) => host.redraw(id),
            Some(Event::Presented(id, canvas)) => {
                let Some(d) = outputs.get_mut(&id) else {
                    continue;
                };
                if d.size != (canvas.width(), canvas.height()) {
                    d.canvas = Some(Canvas::new(d.size.0, d.size.1, PixelFormat::Bgra));
                    host.redraw(id);
                    continue;
                }
                d.canvas = Some(canvas);
                let cpu = process::cpu_time()
                    .zip(d.started)
                    .map(|(end, start)| end.saturating_sub(start))
                    .unwrap_or_default();
                host.shown(
                    id,
                    Instant::now(),
                    Drawn {
                        presented: true,
                        cpu,
                        ..Default::default()
                    },
                );
            }
            Some(Event::Failed(message)) => {
                for id in outputs.keys() {
                    host.screen_removed(*id);
                }
                outputs.clear();
                pump.take();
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
        }
    }
}
