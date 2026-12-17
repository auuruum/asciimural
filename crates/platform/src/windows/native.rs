//! Keep cross-process window operations off the Host thread. Even creating a
//! child can wait on Explorer. At most one canvas per output is in flight.
//!
//! The Host thread draws. CPU frames travel to the shell thread as canvases
//! for GDI. GPU frames are presented here, into a window the shell thread
//! owns and pumps; the shell never waits for this thread, so DXGI's
//! synchronous window messages can't deadlock (docs/research/windows/
//! graphics.md). The shell destroys a GPU window only after this thread
//! released its swapchain.

mod graphics;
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
    ActiveRenderer, Adapters, Drawn, Error, Host, Picture, RendererMode, Screen, ScreenId, Waker,
    process,
};
use graphics::{Api, Failure, Graphics, Kind, NativeWindow};
use topology::{DisplayPath, Outputs};

/// Wait this long before asking again for a swapchain image that timed out
/// or is occluded.
const GPU_RETRY: Duration = Duration::from_millis(16);

/// Consecutive lost swapchains on one screen before giving up on the GPU
/// there. A window Explorer destroys is replaced; a window that never
/// presents must not loop.
const SURFACE_LOSSES: u8 = 3;

enum Event {
    Wake,
    Mouse,
    Ready(Pump),
    Suspended,
    Resumed(u64),
    Screen(Screen),
    Removed(ScreenId),
    Detached(ScreenId),
    /// A window was attached for the screen: its `attachment` number.
    Restored(ScreenId, u64, NativeWindow),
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

/// What the Host thread asks of the shell thread, besides GDI frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    /// Attach the screen with a fresh window of this kind from now on.
    Window(ScreenId, Kind),
    /// The Host closed its swapchain on this GPU window (or never opened
    /// one): the shell may destroy it.
    Release(usize),
    /// The screen's swapchain was lost: attach a fresh window of the same
    /// kind.
    Replace(ScreenId),
}

struct Pump {
    frames: mpsc::Sender<Option<Submission>>,
    requests: mpsc::Sender<Request>,
    wake: Box<dyn Fn() -> bool + Send>,
}

const WORKER_STOPPED: &str = "The wallpaper worker stopped. Restart the daemon.";

impl Pump {
    fn send(&self, frame: Option<Submission>) -> Result<(), &'static str> {
        if self.frames.send(frame).is_ok() && (self.wake)() {
            Ok(())
        } else {
            Err(WORKER_STOPPED)
        }
    }

    fn request(&self, request: Request) -> Result<(), &'static str> {
        if self.requests.send(request).is_ok() && (self.wake)() {
            Ok(())
        } else {
            Err(WORKER_STOPPED)
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        let _ = self.send(None);
    }
}

/// How an output presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Path {
    /// GDI canvases on a layered window.
    Cpu,
    /// Waiting for a window for this API.
    Waiting(Api),
    /// A swapchain on the current attachment's window.
    Gpu(Api),
}

struct Output {
    attachment: Option<u64>,
    /// The current attachment's window, while the Host may present to it.
    window: Option<NativeWindow>,
    size: (u32, u32),
    canvas: Option<Canvas>,
    /// The canvas is with the shell thread.
    in_flight: bool,
    rasterized: Option<Shown>,
    repaint: bool,
    refresh_period: Option<Duration>,
    last_frame: Option<Instant>,
    started: Option<Duration>,
    path: Path,
    /// The renderer setting last applied.
    mode: Option<RendererMode>,
    /// Hardware APIs that failed on this screen since the setting changed.
    tried: Vec<Api>,
    /// No swapchain image was available; ask again at this time.
    retry_at: Option<Instant>,
    /// Swapchains lost since the last presented frame.
    surface_losses: u8,
}

impl Output {
    fn new((width, height): (u32, u32)) -> Self {
        Output {
            attachment: Some(0),
            window: Some(NativeWindow {
                hwnd: 0,
                kind: Kind::Gdi,
            }),
            size: (width, height),
            canvas: Some(Canvas::new(width, height, PixelFormat::Bgra)),
            in_flight: false,
            rasterized: None,
            repaint: true,
            refresh_period: None,
            last_frame: None,
            started: None,
            path: Path::Cpu,
            mode: None,
            tried: Vec::new(),
            retry_at: None,
            surface_losses: 0,
        }
    }

    fn ready(&self) -> bool {
        self.attachment.is_some()
            && match self.path {
                Path::Cpu => {
                    self.canvas.is_some() && self.window.is_some_and(|w| w.kind == Kind::Gdi)
                }
                Path::Waiting(_) => false,
                Path::Gpu(_) => true,
            }
    }

    fn deadline(&self, scene: Instant) -> Instant {
        // Neither GDI nor a mailbox swapchain paces against vblank. Never
        // schedule faster than the current view's refresh rate, and don't
        // replay missed intervals.
        let at = self
            .last_frame
            .zip(self.refresh_period)
            .map_or(scene, |(last, period)| scene.max(last + period));
        self.retry_at.map_or(at, |retry| at.max(retry))
    }

    fn drawn(&mut self, presented: bool, video_memory: u64) -> Drawn {
        let cpu = process::cpu_time()
            .zip(self.started.take())
            .map(|(end, start)| end.saturating_sub(start))
            .unwrap_or_default();
        Drawn {
            presented,
            cpu,
            video_memory,
            ..Default::default()
        }
    }

    /// Lets go of the current window. The shell may destroy a GPU window
    /// once the Host released it.
    fn release_window(&mut self, pump: Option<&Pump>) {
        if let Some(window) = self.window.take()
            && window.kind != Kind::Gdi
            && let Some(pump) = pump
        {
            let _ = pump.request(Request::Release(window.hwnd));
        }
    }
}

/// The Host thread's drawing state, shared by every output.
struct Painter {
    cpu: Renderer,
    graphics: Box<dyn Graphics>,
    pump: Option<Pump>,
    generation: u64,
    /// What [`Host::adapters`] was last told.
    reported: Adapters,
}

impl Painter {
    fn report_adapters(&mut self, host: &mut dyn Host) {
        let now = self.graphics.adapters();
        if now != self.reported {
            self.reported = now.clone();
            host.adapters(now);
        }
    }

    fn request(&self, request: Request) -> Result<(), &'static str> {
        self.pump.as_ref().ok_or(WORKER_STOPPED)?.request(request)
    }

    /// Applies a changed renderer setting. `gpu` presents through a
    /// hardware swapchain; `cpu` and `auto` draw with GDI (automatic
    /// promotion is not implemented on Windows yet).
    fn apply_mode(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        let mode = host.renderer_mode(id);
        if out.mode == Some(mode) {
            return Ok(());
        }
        out.mode = Some(mode);
        out.tried.clear();
        out.surface_losses = 0;
        match (mode, out.path) {
            (RendererMode::Gpu, Path::Cpu) => self.start_gpu(id, out, host, None),
            (RendererMode::Gpu, _) | (_, Path::Cpu) => Ok(()),
            (_, _) => {
                log::info!("screen {id}: renderer setting is now {mode}");
                self.use_cpu(id, out, host)
            }
        }
    }

    /// Asks the shell for a window for the next untried hardware API.
    fn start_gpu(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        error: Option<String>,
    ) -> Result<(), &'static str> {
        let Some(api) = self.graphics.next_api(&out.tried) else {
            let error = error
                .unwrap_or_else(|| "no DirectX 12 or Vulkan hardware GPU is available".to_owned());
            return self.fail_gpu(id, out, host, &error);
        };
        out.path = Path::Waiting(api);
        out.retry_at = None;
        host.renderer_changed(id, None);
        self.request(Request::Window(id, api.window()))
    }

    /// Opens the swapchain once the window for `api` is attached.
    fn open_gpu(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        api: Api,
        window: NativeWindow,
    ) -> Result<(), &'static str> {
        match self.graphics.open(id, api, window) {
            Ok(()) => {
                log::info!("screen {id}: presenting with {}", api.name());
                out.path = Path::Gpu(api);
                out.repaint = true;
                out.rasterized = None;
                if !out.in_flight {
                    out.canvas = None;
                }
                host.renderer_changed(id, Some(ActiveRenderer::Gpu));
                host.redraw(id);
                self.report_adapters(host);
                Ok(())
            }
            Err(error) => {
                log::warn!("screen {id}: {} can't present: {error}", api.name());
                out.tried.push(api);
                out.release_window(self.pump.as_ref());
                self.start_gpu(id, out, host, Some(error))
            }
        }
    }

    /// The `gpu` setting can't be honoured: show why and keep the screen
    /// alive with GDI until the setting changes. Never silently switch
    /// classes, and don't retry every frame.
    fn fail_gpu(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        error: &str,
    ) -> Result<(), &'static str> {
        log::error!("screen {id}: GPU renderer unavailable: {error}");
        host.wallpaper_failed(
            id,
            &format!(
                "The GPU renderer can't draw on this display: {error}. \
                 Choose CPU or Auto in the renderer setting."
            ),
        );
        self.use_cpu(id, out, host)
    }

    fn use_cpu(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        if matches!(out.path, Path::Gpu(_)) {
            self.graphics.close(id);
            self.report_adapters(host);
        }
        out.path = Path::Cpu;
        out.retry_at = None;
        out.repaint = true;
        if out.canvas.is_none() && !out.in_flight {
            out.canvas = Some(Canvas::new(out.size.0, out.size.1, PixelFormat::Bgra));
        }
        if out.window.is_some_and(|w| w.kind == Kind::Gdi) && out.attachment.is_some() {
            host.renderer_changed(id, Some(ActiveRenderer::Cpu));
            host.redraw(id);
            return Ok(());
        }
        out.release_window(self.pump.as_ref());
        host.renderer_changed(id, None);
        self.request(Request::Window(id, Kind::Gdi))
    }

    fn attached(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        attachment: u64,
        window: NativeWindow,
    ) -> Result<(), &'static str> {
        if let Path::Gpu(api) = out.path {
            self.graphics.close(id);
            out.path = Path::Waiting(api);
        }
        out.release_window(self.pump.as_ref());
        out.attachment = Some(attachment);
        out.window = Some(window);
        out.repaint = true;
        out.retry_at = None;
        match out.path {
            Path::Cpu if window.kind == Kind::Gdi => {
                host.renderer_changed(id, Some(ActiveRenderer::Cpu));
                host.redraw(id);
                Ok(())
            }
            Path::Waiting(api) if window.kind == api.window() => {
                self.open_gpu(id, out, host, api, window)
            }
            // Attached before the shell saw our last request; a window of
            // the right kind follows.
            _ => {
                out.release_window(self.pump.as_ref());
                Ok(())
            }
        }
    }

    fn detached(&mut self, id: ScreenId, out: &mut Output, host: &mut dyn Host) {
        if let Path::Gpu(api) = out.path {
            self.graphics.close(id);
            out.path = Path::Waiting(api);
            self.report_adapters(host);
        }
        out.release_window(self.pump.as_ref());
        out.attachment = None;
        host.renderer_changed(id, None);
    }

    fn draw(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        if host.shows_shader(id) {
            host.wallpaper_failed(
                id,
                "Windows shader playback isn't available yet. Choose a static, frame or script wallpaper.",
            );
        }
        out.started = process::cpu_time();
        out.retry_at = None;
        let now = Instant::now();
        let Some(frame) = host.frame(id, now) else {
            return Ok(());
        };
        let Picture::Grid(grid) = frame.picture else {
            host.wallpaper_failed(id, "Choose a static, frame or script wallpaper.");
            host.redraw(id);
            return Ok(());
        };
        out.last_frame = Some(now);
        if let Path::Gpu(api) = out.path {
            let force = std::mem::take(&mut out.repaint);
            let result = self.graphics.draw(id, &frame, out.size, force);
            return match result {
                Ok(graphics::Shown::Later) => {
                    out.repaint |= force;
                    out.retry_at = Some(now + GPU_RETRY);
                    host.redraw(id);
                    Ok(())
                }
                Ok(shown) => {
                    let presented = shown == graphics::Shown::Presented;
                    if presented {
                        out.surface_losses = 0;
                    }
                    let drawn = out.drawn(presented, self.graphics.video_memory(id));
                    host.shown(id, now, drawn);
                    Ok(())
                }
                Err(Failure::Surface(error)) => self.surface_lost(id, out, host, api, &error),
                Err(Failure::Device(error)) => self.fail_gpu(id, out, host, &error),
            };
        }
        let canvas = out
            .canvas
            .as_mut()
            .expect("only draw with a returned canvas");
        let damage = self.cpu.draw_update(
            grid,
            &frame.placement,
            frame.background,
            &mut canvas.target(),
            &mut out.rasterized,
        );
        // The canvas survives a GDI copy. Explorer damage still needs a
        // submission, even when none of the pixels in our canvas changed.
        if !std::mem::take(&mut out.repaint) && matches!(damage, Damage::None) {
            let drawn = out.drawn(false, 0);
            host.shown(id, now, drawn);
            return Ok(());
        }
        out.in_flight = true;
        self.pump
            .as_ref()
            .ok_or(WORKER_STOPPED)?
            .send(Some(Submission {
                id,
                generation: self.generation,
                attachment: out.attachment.unwrap(),
                canvas: out.canvas.take().unwrap(),
            }))
    }

    /// Replaces a lost swapchain's window, a bounded number of times.
    fn surface_lost(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        api: Api,
        error: &str,
    ) -> Result<(), &'static str> {
        self.graphics.close(id);
        self.report_adapters(host);
        out.path = Path::Waiting(api);
        out.surface_losses += 1;
        if out.surface_losses >= SURFACE_LOSSES {
            out.surface_losses = 0;
            return self.fail_gpu(id, out, host, error);
        }
        log::warn!("screen {id}: GPU surface failed ({error}); trying a fresh window");
        out.repaint = true;
        out.release_window(self.pump.as_ref());
        host.renderer_changed(id, None);
        host.redraw(id);
        self.request(Request::Replace(id))
    }

    /// Fails the screens whose GPU device stopped working.
    fn check_devices(
        &mut self,
        outputs: &mut BTreeMap<ScreenId, Output>,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        for (id, error) in self.graphics.failures() {
            if let Some(out) = outputs.get_mut(&id)
                && matches!(out.path, Path::Gpu(_))
            {
                // The device already closed this swapchain.
                out.path = Path::Cpu;
                self.fail_gpu(id, out, host, &error)?;
            }
        }
        self.report_adapters(host);
        Ok(())
    }
}

#[cfg(windows)]
pub fn run(mut host: Box<dyn Host>) -> Result<(), Error> {
    let (send, events) = mpsc::channel();
    let wake = send.clone();
    let waker = Waker::new(move || {
        let _ = wake.send(Event::Wake);
    });
    host.started(waker.clone())?;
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
    serve_with(
        &mut *host,
        events,
        Some(&input),
        Box::new(graphics::Hardware::new(waker)),
    );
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
    serve_with(host, events, None, Box::new(graphics::NoGraphics));
}

fn serve_with(
    host: &mut dyn Host,
    events: mpsc::Receiver<Event>,
    input: Option<&pointer::Input>,
    graphics: Box<dyn Graphics>,
) {
    let mut delivery = pointer::Delivery::default();
    let mut outputs = BTreeMap::<ScreenId, Output>::new();
    let mut painter = Painter {
        cpu: Renderer::new(Font::bundled()),
        graphics,
        pump: None,
        generation: 0,
        reported: Adapters::default(),
    };
    let mut suspended = false;
    let mut probe_deadline = Some(Instant::now() + Duration::from_secs(3));
    while !host.should_quit() {
        let now = Instant::now();
        let next = outputs
            .iter()
            .filter(|(_, out)| !suspended && out.ready())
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
                        match painter.draw(id, out, host) {
                            Ok(()) => continue,
                            Err(message) => Some(Event::Failed(message)),
                        }
                    }
                }
            }
        };
        let result = match event {
            Some(Event::Wake) => {
                host.woken();
                if let Some(input) = input {
                    input.set_mode(host.mouse_mode());
                }
                outputs
                    .iter_mut()
                    .try_for_each(|(&id, out)| painter.apply_mode(id, out, host))
                    .and_then(|()| painter.check_devices(&mut outputs, host))
            }
            Some(Event::Mouse) => {
                if let Some(input) = input {
                    input.dispatch(host, &mut delivery);
                }
                Ok(())
            }
            Some(Event::Ready(worker)) => {
                painter.pump = Some(worker);
                Ok(())
            }
            Some(Event::Suspended) => {
                suspended = true;
                probe_deadline = None;
                host.suspended(true);
                if let Some(input) = input {
                    input.set_mode(crate::MouseMode::Off);
                }
                Ok(())
            }
            Some(Event::Resumed(current)) => {
                suspended = false;
                painter.generation = current;
                host.suspended(false);
                if let Some(input) = input {
                    input.set_mode(host.mouse_mode());
                }
                for (&id, output) in &mut outputs {
                    output.repaint = true;
                    host.redraw(id);
                }
                Ok(())
            }
            Some(Event::Screen(screen)) => {
                probe_deadline = None;
                host.screen(&screen);
                let size = (screen.width, screen.height);
                let mut result = Ok(());
                let out = outputs
                    .entry(screen.id)
                    .or_insert_with(|| Output::new(size));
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
                if out.mode.is_none() {
                    result = painter.apply_mode(screen.id, out, host);
                }
                result
            }
            Some(Event::Removed(id)) => {
                if let Some(mut out) = outputs.remove(&id) {
                    if matches!(out.path, Path::Gpu(_)) {
                        painter.graphics.close(id);
                        painter.report_adapters(host);
                    }
                    out.release_window(painter.pump.as_ref());
                }
                host.screen_removed(id);
                Ok(())
            }
            Some(Event::Detached(id)) => {
                if let Some(out) = outputs.get_mut(&id) {
                    painter.detached(id, out, host);
                }
                Ok(())
            }
            Some(Event::Restored(id, attachment, window)) => match outputs.get_mut(&id) {
                Some(out) => painter.attached(id, out, host, attachment, window),
                None => {
                    // The screen is gone; the shell still waits for this.
                    if window.kind != Kind::Gdi {
                        let _ = painter.request(Request::Release(window.hwnd));
                    }
                    Ok(())
                }
            },
            Some(Event::Invalidate(id)) => {
                // Swapchain images survive Explorer damage; only GDI
                // windows need a new submission.
                if let Some(out) = outputs.get_mut(&id)
                    && out.path == Path::Cpu
                {
                    out.repaint = true;
                    host.redraw(id);
                }
                Ok(())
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
                d.in_flight = false;
                if d.path != Path::Cpu {
                    // Not needed on the GPU path; free its memory.
                    continue;
                }
                if d.size != (canvas.width(), canvas.height()) {
                    d.canvas = Some(Canvas::new(d.size.0, d.size.1, PixelFormat::Bgra));
                    d.rasterized = None;
                    host.redraw(id);
                    continue;
                }
                d.canvas = Some(canvas);
                if !suspended
                    && submitted == painter.generation
                    && presented
                    && d.attachment == Some(attachment)
                {
                    let drawn = d.drawn(true, 0);
                    host.shown(id, Instant::now(), drawn);
                } else {
                    d.started = None;
                    d.repaint = true;
                    host.redraw(id);
                }
                Ok(())
            }
            Some(Event::DesktopStatus(problem)) => {
                probe_deadline = None;
                host.desktop_error(problem);
                Ok(())
            }
            Some(Event::Failed(message)) => Err(message),
            #[cfg(windows)]
            Some(Event::Quit) => break,
            None => break,
        };
        if let Err(message) = result {
            delivery.leave(&mut |id, event| host.pointer(id, event, Instant::now()));
            if let Some(input) = input {
                input.stop();
            }
            for (id, out) in std::mem::take(&mut outputs) {
                if matches!(out.path, Path::Gpu(_)) {
                    painter.graphics.close(id);
                }
                host.screen_removed(id);
            }
            painter.report_adapters(host);
            painter.pump.take();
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
    }
    for (id, out) in outputs {
        if matches!(out.path, Path::Gpu(_)) {
            painter.graphics.close(id);
        }
    }
}
