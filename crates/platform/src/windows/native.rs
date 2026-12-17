//! Keep cross-process window operations off the Host thread. Even creating a
//! child can wait on Explorer. At most one canvas per output is in flight.
//!
//! The Host thread draws. CPU frames travel to the shell thread as canvases
//! for GDI. GPU frames are presented here, into a window the shell thread
//! owns and pumps; the shell never waits for this thread, so DXGI's
//! synchronous window messages can't deadlock (docs/research/windows/
//! graphics.md). The shell destroys a GPU window only after this thread
//! released its swapchain.
//!
//! With `auto`, other wallpapers start on the CPU; the time both threads
//! spend on a screen decides when it moves to the GPU (ADR 0021).
//!
//! Shader wallpapers run on the hardware GPU that presents them, or on the
//! software adapter (WARP), whose cells the CPU path draws with GDI.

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
use asciimural_shader::Runner;

use crate::auto::{Cost, GPU_IDLE};
use crate::software::Software;
use crate::{
    ActiveRenderer, Adapters, Drawn, Error, Host, Picture, RendererMode, Screen, ScreenId, Waker,
    process, spent,
};
use graphics::{Api, Failure, Graphics, Kept, Kind, Lost, NativeWindow};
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
    /// How long the shell's GDI copy took.
    copied: Duration,
}

/// What the loop waits for when no event arrives. At the same moment a frame
/// comes first: it may end the idle time.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Due {
    Frame(ScreenId),
    /// The picture from before the renderer changed.
    Kept(ScreenId),
    /// `auto` releases the GPU.
    Idle(ScreenId),
    /// The shell thread still hasn't answered.
    Probe,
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

/// The CPU cost so far of a frame whose canvas is with the shell thread.
struct Flight {
    /// Preparing and rasterizing it, with the software adapter's threads.
    drawing: Duration,
    /// How long rasterizing it took, without the scene's own work.
    rasterizing: Duration,
    /// Process CPU time when it was submitted...
    submitted: Option<Duration>,
    /// ...and [`Painter::drawing`] then: what other screens draw until it
    /// returns is their cost.
    others: Duration,
}

struct Output {
    attachment: Option<u64>,
    /// The current attachment's window, while the Host may present to it.
    window: Option<NativeWindow>,
    /// The kind of window the shell was last asked for.
    requested: Kind,
    size: (u32, u32),
    canvas: Option<Canvas>,
    /// The canvas is with the shell thread.
    in_flight: bool,
    rasterized: Option<Shown>,
    repaint: bool,
    refresh_period: Option<Duration>,
    last_frame: Option<Instant>,
    flight: Option<Flight>,
    path: Path,
    /// The renderer setting last applied, and whether the screen showed a
    /// shader then.
    applied: Option<(RendererMode, bool)>,
    /// Hardware APIs that failed on this screen since the setting or the
    /// kind of wallpaper last asked for hardware.
    tried: Vec<Api>,
    /// Why `auto` gave up on hardware here, until the next setting or shader.
    no_hardware: Option<String>,
    /// What drawing here on the CPU costs, for `auto`.
    cost: Cost,
    /// When the GPU last had something to draw here.
    gpu_active: Option<Instant>,
    /// Shown before the renderer changed and not yet shown since.
    kept: Option<Kept>,
    /// The shader's state on the software adapter.
    runner: Runner,
    /// The last frame was a shader run on the software adapter.
    software: bool,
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
            requested: Kind::Gdi,
            size: (width, height),
            canvas: Some(Canvas::new(width, height, PixelFormat::Bgra)),
            in_flight: false,
            rasterized: None,
            repaint: true,
            refresh_period: None,
            last_frame: None,
            flight: None,
            path: Path::Cpu,
            applied: None,
            tried: Vec::new(),
            no_hardware: None,
            cost: Cost::default(),
            gpu_active: None,
            kept: None,
            runner: Runner::new(),
            software: false,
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

    /// When `auto` takes this screen off the GPU if it draws nothing until
    /// then. Shaders and the `gpu` setting keep it.
    fn idle_at(&self) -> Option<Instant> {
        let auto = self.applied == Some((RendererMode::Auto, false));
        (auto && matches!(self.path, Path::Gpu(_))).then_some(self.gpu_active? + GPU_IDLE)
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

/// What draws frames besides the CPU renderer. Tests supply their own.
struct Devices {
    graphics: Box<dyn Graphics>,
    software: Software,
    /// Process CPU time, all threads: the software adapter draws on worker
    /// threads of its own.
    cpu_time: Box<dyn Fn() -> Option<Duration>>,
    now: Box<dyn Fn() -> Instant>,
}

impl Devices {
    fn new(graphics: Box<dyn Graphics>) -> Self {
        Devices {
            graphics,
            software: Software::new(),
            cpu_time: Box::new(process::cpu_time),
            now: Box::new(Instant::now),
        }
    }
}

/// The Host thread's drawing state, shared by every output.
struct Painter {
    cpu: Renderer,
    graphics: Box<dyn Graphics>,
    software: Software,
    cpu_time: Box<dyn Fn() -> Option<Duration>>,
    now: Box<dyn Fn() -> Instant>,
    /// CPU time spent drawing on this thread so far, for every output.
    drawing: Duration,
    pump: Option<Pump>,
    generation: u64,
    /// What [`Host::adapters`] was last told.
    reported: Adapters,
}

impl Painter {
    fn report_adapters(&mut self, host: &mut dyn Host) {
        let now = Adapters {
            software: self.software.name(),
            ..self.graphics.adapters()
        };
        if now != self.reported {
            self.reported = now.clone();
            host.adapters(now);
        }
    }

    fn request(&self, request: Request) -> Result<(), &'static str> {
        self.pump.as_ref().ok_or(WORKER_STOPPED)?.request(request)
    }

    /// Asks for a fresh window for another presentation path.
    fn request_window(
        &self,
        id: ScreenId,
        out: &mut Output,
        kind: Kind,
    ) -> Result<(), &'static str> {
        out.requested = kind;
        self.request(Request::Window(id, kind))
    }

    /// Closes the software adapter when no screen runs a shader on it.
    fn release_software(&mut self, outputs: &BTreeMap<ScreenId, Output>, host: &mut dyn Host) {
        self.software
            .release_unless(outputs.values().any(|o| o.software));
        if self.reported.software.is_some() && self.software.name().is_none() {
            self.report_adapters(host);
        }
    }

    /// Applies a changed renderer setting or wallpaper kind. `gpu` presents
    /// through a hardware swapchain, and so does `auto` for shaders, until
    /// hardware fails; everything else starts with GDI, and `auto` may move
    /// it later (see [`Painter::measure`]).
    fn apply_mode(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        let (mode, shader) = (host.renderer_mode(id), host.shows_shader(id));
        let before = out.applied.replace((mode, shader));
        if before == Some((mode, shader)) {
            return Ok(());
        }
        out.cost.reset();
        let hardware = match mode {
            RendererMode::Gpu => true,
            RendererMode::Auto => shader,
            RendererMode::Cpu => false,
        };
        // A new setting or a newly chosen shader tries hardware again.
        let retry = before.is_none_or(|(old, was_shader)| old != mode || (shader && !was_shader));
        if retry {
            out.tried.clear();
            out.surface_losses = 0;
            out.no_hardware = None;
        }
        match (hardware, out.path) {
            (true, Path::Cpu) if retry => self.start_gpu(id, out, host, None),
            (true, _) | (false, Path::Cpu) => Ok(()),
            (false, _) => {
                log::info!("screen {id}: renderer setting is {mode}; drawing on the CPU");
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
        if out.path == Path::Cpu
            && let Some(shown) = &out.rasterized
        {
            let (grid, placement, background) = shown.picture();
            out.kept = Some(Kept {
                grid: grid.clone(),
                placement: *placement,
                background,
            });
        }
        out.path = Path::Waiting(api);
        out.retry_at = None;
        out.software = false;
        out.runner.reset();
        host.renderer_changed(id, None);
        self.request_window(id, out, api.window())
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
                out.gpu_active = Some((self.now)());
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

    /// Hardware can't draw this screen. With `auto` its shader moves to the
    /// software adapter and other wallpapers go on with the CPU. The `gpu`
    /// setting can't be honoured then: show why and keep the screen alive
    /// with GDI until the setting changes or another shader is chosen.
    /// Never silently switch classes, and don't retry every frame.
    fn fail_gpu(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        error: &str,
    ) -> Result<(), &'static str> {
        if let Some((RendererMode::Auto, shader)) = out.applied {
            if shader {
                log::warn!(
                    "screen {id}: no hardware GPU for the shader ({error}); trying the software adapter"
                );
            } else {
                log::warn!("screen {id}: GPU renderer failed ({error}); staying on the CPU");
            }
            out.no_hardware = Some(error.to_owned());
            return self.use_cpu(id, out, host);
        }
        log::error!("screen {id}: GPU renderer unavailable: {error}");
        host.wallpaper_failed(
            id,
            &format!(
                "The GPU renderer can't draw on this display: {error}. \
                 Choose CPU or Auto in the renderer setting."
            ),
        );
        // The error wallpaper replaced any shader.
        out.applied = Some((RendererMode::Gpu, false));
        self.use_cpu(id, out, host)
    }

    fn use_cpu(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        if out.path != Path::Cpu {
            out.kept = self.graphics.close(id).or(out.kept.take());
            self.report_adapters(host);
        }
        out.path = Path::Cpu;
        out.retry_at = None;
        out.repaint = true;
        out.cost.reset();
        if out.canvas.is_none() && !out.in_flight {
            out.canvas = Some(Canvas::new(out.size.0, out.size.1, PixelFormat::Bgra));
            // Nothing is on the new canvas yet.
            out.rasterized = None;
        }
        // The shell may not have replaced the GDI window yet, but it will
        // once another kind was requested.
        if out.requested == Kind::Gdi
            && out.window.is_some_and(|w| w.kind == Kind::Gdi)
            && out.attachment.is_some()
        {
            host.renderer_changed(id, Some(ActiveRenderer::Cpu));
            host.redraw(id);
            return Ok(());
        }
        out.release_window(self.pump.as_ref());
        host.renderer_changed(id, None);
        self.request_window(id, out, Kind::Gdi)
    }

    /// Adds what a frame cost on the CPU, the shell's copy included. With
    /// `auto` a grid that keeps taking too much moves to the GPU, unless
    /// hardware already failed here.
    fn measure(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        cost: Duration,
    ) -> Result<(), &'static str> {
        if out.applied != Some((RendererMode::Auto, false))
            || out.path != Path::Cpu
            || out.no_hardware.is_some()
        {
            return Ok(());
        }
        let Some(share) = out.cost.add(cost, (self.now)()) else {
            return Ok(());
        };
        log::info!(
            "screen {id}: drawing takes {:.1}% of a core; moving to the GPU",
            share * 100.0
        );
        self.start_gpu(id, out, host, None)
    }

    /// Moves a screen that stopped drawing back to the CPU.
    fn release_idle(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
    ) -> Result<(), &'static str> {
        log::info!("screen {id}: idle on the GPU; moving back to the CPU");
        self.use_cpu(id, out, host)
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

    /// Draws the Host's next frame, or with `again` the picture kept from
    /// before the renderer changed.
    fn draw(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        again: bool,
    ) -> Result<(), &'static str> {
        // A shader that failed since the last frame left an error wallpaper,
        // which may belong on another path.
        self.apply_mode(id, out, host)?;
        if !out.ready() {
            return Ok(());
        }
        let before = (self.cpu_time)();
        let result = self.draw_frame(id, out, host, before, again);
        self.drawing += spent(before, (self.cpu_time)());
        if out.software && self.reported.software.is_none() && self.software.name().is_some() {
            self.report_adapters(host);
        }
        result
    }

    /// Only this wallpaper failed. The next frame shows why.
    fn wallpaper_failed(id: ScreenId, host: &mut dyn Host, error: &str) {
        log::error!("screen {id}: {error}");
        host.wallpaper_failed(id, error);
        host.redraw(id);
    }

    fn draw_frame(
        &mut self,
        id: ScreenId,
        out: &mut Output,
        host: &mut dyn Host,
        before: Option<Duration>,
        again: bool,
    ) -> Result<(), &'static str> {
        out.retry_at = None;
        let now = (self.now)();
        let kept = if again { out.kept.take() } else { None };
        let frame = match &kept {
            Some(kept) => Some(kept.frame()),
            None => host.frame(id, now),
        };
        let Some(frame) = frame else {
            return Ok(());
        };
        let started = (self.now)();
        out.last_frame = Some(now);
        if let Path::Gpu(api) = out.path {
            let force = std::mem::take(&mut out.repaint);
            let result = self.graphics.draw(id, &frame, out.size, force);
            match &result {
                Ok(graphics::Shown::Unchanged) => out.kept = None,
                Ok(graphics::Shown::Presented) => {
                    out.kept = None;
                    out.gpu_active = Some(now);
                }
                // An occluded animation isn't idle.
                Ok(graphics::Shown::Later) => {
                    out.kept = kept.or(out.kept.take());
                    out.gpu_active = Some(now);
                }
                Err(_) => out.kept = kept.or(out.kept.take()),
            }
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
                    let drawn = Drawn {
                        presented,
                        cpu: spent(before, (self.cpu_time)()),
                        gpu: self.graphics.gpu_time(id),
                        software: false,
                        video_memory: self.graphics.video_memory(id),
                    };
                    host.shown(id, now, drawn);
                    Ok(())
                }
                Err(Failure::Surface(error)) => self.surface_lost(id, out, host, api, &error),
                Err(Failure::Device(error)) => self.fail_gpu(id, out, host, &error),
                // With `auto` the software adapter can still run it.
                Err(Failure::Compute(error))
                    if matches!(out.applied, Some((RendererMode::Auto, _))) =>
                {
                    self.fail_gpu(id, out, host, &error)
                }
                Err(Failure::Shader(error) | Failure::Compute(error)) => {
                    out.repaint = true;
                    Self::wallpaper_failed(id, host, &error);
                    Ok(())
                }
            };
        }
        let cells;
        let grid = match &frame.picture {
            Picture::Grid(grid) => {
                out.software = false;
                out.runner.reset();
                *grid
            }
            Picture::Shader(shader) => {
                out.software = true;
                match self.software.draw(&mut out.runner, shader) {
                    Ok(finished) => {
                        cells = finished;
                        &cells
                    }
                    Err(error) => {
                        let error = match &out.no_hardware {
                            Some(hardware) => format!("{hardware}; {error}"),
                            None => error,
                        };
                        Self::wallpaper_failed(id, host, &error);
                        return Ok(());
                    }
                }
            }
        };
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
        let rasterizing = (self.now)().saturating_duration_since(started);
        if again {
            // Until the shell has shown it.
            out.kept = kept;
        }
        let submitted = (self.cpu_time)();
        let drawing = spent(before, submitted);
        // The canvas survives a GDI copy. Explorer damage still needs a
        // submission, even when none of the pixels in our canvas changed.
        if !std::mem::take(&mut out.repaint) && matches!(damage, Damage::None) {
            let drawn = Drawn {
                cpu: drawing,
                software: out.software,
                ..Drawn::default()
            };
            host.shown(id, now, drawn);
            return self.measure(id, out, host, rasterizing);
        }
        out.in_flight = true;
        out.flight = Some(Flight {
            drawing,
            rasterizing,
            submitted,
            others: self.drawing + drawing,
        });
        self.pump
            .as_ref()
            .ok_or(WORKER_STOPPED)?
            .send(Some(Submission {
                id,
                generation: self.generation,
                attachment: out.attachment.unwrap(),
                canvas: out.canvas.take().unwrap(),
                copied: Duration::ZERO,
            }))
    }

    /// What a frame cost whose canvas just came back: its own drawing and
    /// the shell's copy, not what other screens drew meanwhile.
    fn landed(&self, out: &mut Output) -> Drawn {
        let cpu = out.flight.take().map_or(Duration::ZERO, |f| {
            let since = spent(f.submitted, (self.cpu_time)());
            f.drawing + since.saturating_sub(self.drawing.saturating_sub(f.others))
        });
        Drawn {
            presented: true,
            cpu,
            software: out.software,
            ..Drawn::default()
        }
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
        out.kept = self.graphics.close(id).or(out.kept.take());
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
        for Lost { id, error, kept } in self.graphics.failures() {
            if let Some(out) = outputs.get_mut(&id)
                && matches!(out.path, Path::Gpu(_))
            {
                // The device already closed this swapchain.
                out.path = Path::Cpu;
                out.kept = kept.or(out.kept.take());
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
        Devices::new(Box::new(graphics::Hardware::new(waker))),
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
    serve_with(
        host,
        events,
        None,
        Devices::new(Box::new(graphics::NoGraphics)),
    );
}

fn serve_with(
    host: &mut dyn Host,
    events: mpsc::Receiver<Event>,
    input: Option<&pointer::Input>,
    devices: Devices,
) {
    let mut delivery = pointer::Delivery::default();
    let mut outputs = BTreeMap::<ScreenId, Output>::new();
    let mut painter = Painter {
        cpu: Renderer::new(Font::bundled()),
        graphics: devices.graphics,
        software: devices.software,
        cpu_time: devices.cpu_time,
        now: devices.now,
        drawing: Duration::ZERO,
        pump: None,
        generation: 0,
        reported: Adapters::default(),
    };
    let mut suspended = false;
    let mut probe_deadline = Some((painter.now)() + Duration::from_secs(3));
    while !host.should_quit() {
        painter.release_software(&outputs, host);
        let now = (painter.now)();
        let frames = outputs
            .iter()
            .filter(|(_, out)| !suspended && out.ready())
            .filter_map(|(&id, out)| match host.next_frame(id, now) {
                Some(time) => Some((out.deadline(time), Due::Frame(id))),
                // A paused Host draws nothing, but the window is new.
                None => (out.kept.as_ref()).map(|_| (out.deadline(now), Due::Kept(id))),
            });
        let idle = outputs
            .iter()
            .filter_map(|(&id, out)| Some((out.idle_at()?, Due::Idle(id))));
        let next = frames
            .chain(idle)
            .min()
            .or(probe_deadline.map(|at| (at, Due::Probe)));
        let event = match next {
            None => events.recv().ok(),
            Some((deadline, due)) => {
                match events.recv_timeout(deadline.saturating_duration_since((painter.now)())) {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Disconnected) => None,
                    Err(RecvTimeoutError::Timeout) => {
                        if (painter.now)() < deadline {
                            continue;
                        }
                        let result = match due {
                            Due::Frame(id) | Due::Kept(id) => {
                                let out = outputs.get_mut(&id).unwrap();
                                painter.draw(id, out, host, due == Due::Kept(id))
                            }
                            Due::Idle(id) => {
                                let out = outputs.get_mut(&id).unwrap();
                                painter.release_idle(id, out, host)
                            }
                            Due::Probe => {
                                host.desktop_error(Some(
                                    "Explorer isn't responding. Restart Windows Explorer to restore wallpapers.",
                                ));
                                probe_deadline = None;
                                continue;
                            }
                        };
                        match result {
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
                if out.applied.is_none() {
                    result = painter.apply_mode(screen.id, out, host);
                }
                result
            }
            Some(Event::Removed(id)) => {
                if let Some(mut out) = outputs.remove(&id) {
                    if out.path != Path::Cpu {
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
                    copied,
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
                let mut result = Ok(());
                if !suspended
                    && submitted == painter.generation
                    && presented
                    && d.attachment == Some(attachment)
                {
                    let cost = d.flight.as_ref().map(|f| f.rasterizing + copied);
                    let drawn = painter.landed(d);
                    d.kept = None;
                    host.shown(id, (painter.now)(), drawn);
                    result = painter.measure(id, d, host, cost.unwrap_or_default());
                } else {
                    d.flight = None;
                    d.repaint = true;
                    host.redraw(id);
                }
                result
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
            painter.software.release_unless(false);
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
