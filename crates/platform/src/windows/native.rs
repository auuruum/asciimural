//! Keep cross-process window operations off the Host thread. Even creating a
//! child can wait on Explorer. At most one canvas per output is in flight.

mod pointer;
mod recovery;
mod session;
#[cfg(windows)]
mod shell;
#[cfg(test)]
mod tests;
mod topology;

use std::collections::BTreeMap;
#[cfg(windows)]
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
#[cfg(windows)]
use std::thread;
use std::time::{Duration, Instant};

use asciimural_render_cpu::{Canvas, Damage, Font, PixelFormat, Renderer, Shown};

use crate::{
    ActiveRenderer, Drawn, Error, Host, Picture, RendererMode, Screen, ScreenId, Waker, process,
};
use topology::{DisplayPath, Outputs};

enum Event {
    Wake,
    Mouse,
    Ready(Pump),
    Suspended,
    Resumed(u64),
    Screen(Screen),
    Removed(ScreenId),
    Detached(ScreenId),
    Restored(ScreenId, u64),
    Invalidate(ScreenId),
    Returned(Submission, bool),
    DesktopStatus(Option<&'static str>),
    Failed(&'static str),
    #[cfg(windows)]
    Quit,
}

struct Submission {
    id: ScreenId,
    generation: u64,
    attachment: u64,
    canvas: Canvas,
}

struct Pump {
    frames: mpsc::Sender<Option<Submission>>,
    wake: Box<dyn Fn() -> bool + Send>,
}

impl Pump {
    fn send(&self, frame: Option<Submission>) -> Result<(), &'static str> {
        if self.frames.send(frame).is_ok() && (self.wake)() {
            Ok(())
        } else {
            Err("The wallpaper worker stopped. Restart the daemon.")
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        let _ = self.send(None);
    }
}

struct Output {
    attachment: Option<u64>,
    size: (u32, u32),
    canvas: Option<Canvas>,
    rasterized: Option<Shown>,
    repaint: bool,
    refresh_period: Option<Duration>,
    last_frame: Option<Instant>,
    started: Option<Duration>,
}

impl Output {
    fn deadline(&self, scene: Instant) -> Instant {
        // GDI doesn't pace against vblank. Never schedule faster than the
        // current view's refresh rate, and don't replay missed intervals.
        self.last_frame
            .zip(self.refresh_period)
            .map_or(scene, |(last, period)| scene.max(last + period))
    }

    fn drawn(&mut self, presented: bool) -> Drawn {
        let cpu = process::cpu_time()
            .zip(self.started.take())
            .map(|(end, start)| end.saturating_sub(start))
            .unwrap_or_default();
        Drawn {
            presented,
            cpu,
            ..Default::default()
        }
    }

    fn draw(
        &mut self,
        id: ScreenId,
        host: &mut dyn Host,
        renderer: &mut Renderer,
        pump: &Pump,
        generation: u64,
    ) -> Result<(), &'static str> {
        if host.renderer_mode(id) == RendererMode::Gpu {
            host.wallpaper_failed(
                id,
                "Windows playback needs CPU or Auto. Change the renderer setting.",
            );
        } else if host.shows_shader(id) {
            host.wallpaper_failed(
                id,
                "Windows shader playback isn't available yet. Choose a static, frame or script wallpaper.",
            );
        }
        self.started = process::cpu_time();
        let now = Instant::now();
        let Some(frame) = host.frame(id, now) else {
            return Ok(());
        };
        let Picture::Grid(grid) = frame.picture else {
            host.wallpaper_failed(id, "Choose a static, frame or script wallpaper.");
            host.redraw(id);
            return Ok(());
        };
        self.last_frame = Some(now);
        let canvas = self
            .canvas
            .as_mut()
            .expect("only draw with a returned canvas");
        let damage = renderer.draw_update(
            grid,
            &frame.placement,
            frame.background,
            &mut canvas.target(),
            &mut self.rasterized,
        );
        // The canvas survives a GDI copy. Explorer damage still needs a
        // submission, even when none of the pixels in our canvas changed.
        if !std::mem::take(&mut self.repaint) && matches!(damage, Damage::None) {
            host.shown(id, now, self.drawn(false));
            return Ok(());
        }
        pump.send(Some(Submission {
            id,
            generation,
            attachment: self.attachment.unwrap(),
            canvas: self.canvas.take().unwrap(),
        }))
    }
}

#[cfg(windows)]
pub fn run(mut host: Box<dyn Host>) -> Result<(), Error> {
    let (send, events) = mpsc::channel();
    let wake = send.clone();
    host.started(Waker::new(move || {
        let _ = wake.send(Event::Wake);
    }))?;
    let input = Arc::new(pointer::Input::new(host.mouse_mode(), send.clone()));
    let shell_input = Arc::clone(&input);
    let (finished, stopped) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("Explorer wallpaper".into())
        .spawn(move || {
            let result = shell::run(&send, shell_input);
            let _ = finished.send(());
            let _ = send.send(match result {
                Ok(()) => Event::Quit,
                Err(reason) => Event::Failed(reason),
            });
        })
        .map_err(|e| Error::Failed(format!("can't start desktop thread: {e}")))?;
    serve_with_input(&mut *host, events, Some(&input));
    input.stop();
    // Never hold shutdown hostage to a hung shell. Windows destroys the
    // thread's windows on process exit even if it can't pump messages.
    if stopped.recv_timeout(Duration::from_millis(250)).is_ok() {
        let _ = worker.join();
    }
    Ok(())
}

#[cfg(test)]
fn serve(host: &mut dyn Host, events: mpsc::Receiver<Event>) {
    serve_with_input(host, events, None);
}

fn serve_with_input(
    host: &mut dyn Host,
    events: mpsc::Receiver<Event>,
    input: Option<&pointer::Input>,
) {
    let mut delivery = pointer::Delivery::default();
    let mut outputs = BTreeMap::<ScreenId, Output>::new();
    let mut renderer = Renderer::new(Font::bundled());
    let mut pump = None;
    let mut suspended = false;
    let mut generation = 0;
    let mut probe_deadline = Some(Instant::now() + Duration::from_secs(3));
    while !host.should_quit() {
        let now = Instant::now();
        let next = outputs
            .iter()
            .filter(|(_, out)| !suspended && out.attachment.is_some() && out.canvas.is_some())
            .filter_map(|(&id, out)| {
                host.next_frame(id, now)
                    .map(|time| (out.deadline(time), id))
            })
            .min();
        let due = next.map(|(time, _)| time).or(probe_deadline);
        let event = match due {
            None => events.recv().ok(),
            Some(deadline) => {
                match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Disconnected) => None,
                    Err(RecvTimeoutError::Timeout) => {
                        let Some((_, id)) = next else {
                            host.desktop_error(Some(
                            "Explorer isn't responding. Restart Windows Explorer to restore wallpapers.",
                        ));
                            probe_deadline = None;
                            continue;
                        };
                        let out = outputs.get_mut(&id).unwrap();
                        if let Err(message) =
                            out.draw(id, host, &mut renderer, pump.as_ref().unwrap(), generation)
                        {
                            Some(Event::Failed(message))
                        } else {
                            continue;
                        }
                    }
                }
            }
        };
        match event {
            Some(Event::Wake) => {
                host.woken();
                if let Some(input) = input {
                    input.set_mode(host.mouse_mode());
                }
            }
            Some(Event::Mouse) => {
                if let Some(input) = input {
                    input.dispatch(host, &mut delivery);
                }
            }
            Some(Event::Ready(worker)) => pump = Some(worker),
            Some(Event::Suspended) => {
                suspended = true;
                probe_deadline = None;
                host.suspended(true);
                if let Some(input) = input {
                    input.set_mode(crate::MouseMode::Off);
                }
            }
            Some(Event::Resumed(current)) => {
                suspended = false;
                generation = current;
                host.suspended(false);
                if let Some(input) = input {
                    input.set_mode(host.mouse_mode());
                }
                for (&id, output) in &mut outputs {
                    output.repaint = true;
                    host.redraw(id);
                }
            }
            Some(Event::Screen(screen)) => {
                probe_deadline = None;
                host.screen(&screen);
                let size = (screen.width, screen.height);
                let out = outputs.entry(screen.id).or_insert_with(|| {
                    host.renderer_changed(screen.id, Some(ActiveRenderer::Cpu));
                    Output {
                        attachment: Some(0),
                        size,
                        canvas: Some(Canvas::new(screen.width, screen.height, PixelFormat::Bgra)),
                        rasterized: None,
                        repaint: true,
                        refresh_period: None,
                        last_frame: None,
                        started: None,
                    }
                });
                if out.size != size {
                    out.rasterized = None;
                    if out.canvas.is_some() {
                        out.canvas =
                            Some(Canvas::new(screen.width, screen.height, PixelFormat::Bgra));
                    }
                }
                out.size = size;
                out.repaint = true;
                out.refresh_period = screen
                    .refresh_mhz
                    .filter(|&rate| rate != 0)
                    .map(|rate| Duration::from_secs_f64(1000.0 / f64::from(rate)));
            }
            Some(Event::Removed(id)) => {
                outputs.remove(&id);
                host.screen_removed(id);
            }
            Some(Event::Detached(id)) => {
                if let Some(out) = outputs.get_mut(&id) {
                    out.attachment = None;
                    host.renderer_changed(id, None);
                }
            }
            Some(Event::Restored(id, attachment)) => {
                if let Some(out) = outputs.get_mut(&id) {
                    out.attachment = Some(attachment);
                    out.repaint = true;
                    host.renderer_changed(id, Some(ActiveRenderer::Cpu));
                    host.redraw(id);
                }
            }
            Some(Event::Invalidate(id)) => {
                if let Some(out) = outputs.get_mut(&id) {
                    out.repaint = true;
                    host.redraw(id);
                }
            }
            Some(Event::Returned(
                Submission {
                    id,
                    attachment,
                    generation: submitted,
                    canvas,
                },
                presented,
            )) => {
                let Some(d) = outputs.get_mut(&id) else {
                    continue;
                };
                if d.size != (canvas.width(), canvas.height()) {
                    d.canvas = Some(Canvas::new(d.size.0, d.size.1, PixelFormat::Bgra));
                    d.rasterized = None;
                    host.redraw(id);
                    continue;
                }
                d.canvas = Some(canvas);
                if !suspended
                    && submitted == generation
                    && presented
                    && d.attachment == Some(attachment)
                {
                    host.shown(id, Instant::now(), d.drawn(true));
                } else {
                    d.started = None;
                    d.repaint = true;
                    host.redraw(id);
                }
            }
            Some(Event::DesktopStatus(problem)) => {
                probe_deadline = None;
                host.desktop_error(problem);
            }
            Some(Event::Failed(message)) => {
                delivery.leave(&mut |id, event| host.pointer(id, event, Instant::now()));
                if let Some(input) = input {
                    input.stop();
                }
                for id in outputs.keys() {
                    host.screen_removed(*id);
                }
                outputs.clear();
                pump.take();
                host.desktop_error(Some(message));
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
