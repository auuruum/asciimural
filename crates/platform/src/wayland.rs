//! wlr-layer-shell backend: Hyprland, sway, niri, KDE Plasma and COSMIC.
//!
//! - One `background`-layer surface per output, anchored to all edges.
//!   Outputs added or removed while running get a surface or lose it.
//! - Drawing is driven by the [`Host`]: each screen draws when the host says
//!   it is due **and** the compositor has answered the previous frame
//!   callback. A compositor that stops sending callbacks for a hidden
//!   surface therefore stops our drawing there too.
//! - Mouse: pointer events on our surfaces (`desktop`), the cursor position
//!   from Hyprland's IPC (`everywhere`), or an empty input region so clicks
//!   pass through to what is below (`off`).
//! - Fullscreen apps: Hyprland's IPC on Hyprland; elsewhere
//!   `wlr-foreign-toplevel-management` if the compositor offers it.
//! - Keyboard interactivity is opt-in and on demand; the compositor must
//!   focus our surface after a desktop click before keys reach a script.

mod gpu;
mod keyboard;
mod shm;

use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asciimural_render_cpu::{Font, Renderer};
use asciimural_shader::{AdapterChoice, DrawError, GpuRequest, Retry, Runner, SharedDevice};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_dispatch2, delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic, ping::make_ping},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{
            AxisScroll, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, PointerEvent as WlPointerEvent,
            PointerEventKind, PointerHandler,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler},
};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    backend::{ObjectData, ObjectId},
    globals::registry_queue_init,
    protocol::{wl_callback, wl_output, wl_pointer, wl_seat, wl_surface},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1 as handle, zwlr_foreign_toplevel_manager_v1 as manager,
};

use crate::auto::{Cost, GPU_IDLE};
use crate::failure::Failure;
use crate::hyprland::{self, Hyprland};
use crate::{
    ActiveRenderer, Area, Button, Drawn, Error, GpuPreference, Host, MouseMode, NotSupported,
    Picture, PointerEvent, RendererMode, Screen, ScreenGpu, ScreenId, Waker, process, spent,
};

/// The layer-shell namespace, visible in `hyprctl layers`.
const NAMESPACE: &str = "asciimural";
/// Cursor polling in `everywhere` mode: while the cursor moves, and while
/// it rests.
const POLL_MOVING: Duration = Duration::from_millis(16);
const POLL_RESTING: Duration = Duration::from_millis(100);
/// How long after the last movement polling stays fast.
const MOVING_FOR: Duration = Duration::from_secs(1);
/// Back off after an unavailable swapchain image instead of spinning.
const RETRY_AFTER: Duration = Duration::from_millis(50);
/// How long to wait for the compositor to release a shared-memory buffer.
const BUFFER_WAIT: Duration = Duration::from_millis(4);
/// A screen with no frame due for this long gives its shared-memory
/// buffers back (several MiB each); the next frame makes new ones.
const TRIM_AFTER: Duration = Duration::from_secs(1);

mod ownership;

pub(crate) struct Desktop {
    conn: Connection,
    _reservation: std::fs::File,
}

impl Desktop {
    pub(crate) fn reserve() -> Result<Self, Error> {
        let conn = Connection::connect_to_env()
            .map_err(|e| Error::Failed(format!("can't reach the Wayland compositor: {e}")))?;
        let reservation = ownership::reserve(&conn)?;
        Ok(Self {
            conn,
            _reservation: reservation,
        })
    }

    pub(crate) fn run(&self, host: Box<dyn Host>) -> Result<(), Error> {
        run(self.conn.clone(), host)
    }
}

/// Runs the wallpaper until the compositor goes away.
fn run(conn: Connection, host: Box<dyn Host>) -> Result<(), Error> {
    let failed = |what: &str, e: &dyn std::fmt::Display| Error::Failed(format!("{what}: {e}"));
    let (globals, queue) =
        registry_queue_init::<State>(&conn).map_err(|e| failed("Wayland registry", &e))?;
    let qh = queue.handle();

    let layer_shell = LayerShell::bind(&globals, &qh).map_err(|_| {
        Error::NotSupported(NotSupported {
            what: "this Wayland desktop (it has no wlr-layer-shell; GNOME needs the image fallback)",
            when: "GNOME: after the first version",
        })
    })?;
    let compositor =
        CompositorState::bind(&globals, &qh).map_err(|e| failed("wl_compositor", &e))?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| failed("wl_shm", &e))?;

    let hyprland = Hyprland::detect();
    let toplevels = if hyprland.is_none() {
        globals
            .bind::<manager::ZwlrForeignToplevelManagerV1, State, _>(&qh, 1..=3, ToplevelManager)
            .ok()
    } else {
        None
    };
    match (&hyprland, &toplevels) {
        (Some(_), _) => log::info!("fullscreen detection: Hyprland IPC"),
        (None, Some(_)) => log::info!("fullscreen detection: wlr-foreign-toplevel-management"),
        (None, None) => log::info!(
            "fullscreen detection: not available here; covered screens still stop \
             drawing if the compositor stops sending frame callbacks"
        ),
    }

    let mut event_loop: EventLoop<State> =
        EventLoop::try_new().map_err(|e| failed("event loop", &e))?;
    let handle = event_loop.handle();
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|e| failed("event loop", &e.error))?;

    let (ping, ping_source) = make_ping().map_err(|e| failed("event loop", &e))?;
    handle
        .insert_source(ping_source, |_, _, state: &mut State| {
            state.disarm_keyboard();
            state.host.woken();
            state.apply_mouse_mode();
        })
        .map_err(|e| failed("event loop", &e.error))?;
    let ping = Mutex::new(ping);
    let waker = Waker::new(move || {
        if let Ok(p) = ping.lock() {
            p.ping();
        }
    });

    if let Some(h) = &hyprland {
        match h.events() {
            Ok(stream) => {
                let source = Generic::new(stream, Interest::READ, Mode::Level);
                handle
                    .insert_source(source, |_, stream, state: &mut State| {
                        Ok::<_, std::io::Error>(state.hyprland_events(stream.as_ref()))
                    })
                    .map_err(|e| failed("event loop", &e.error))?;
            }
            Err(e) => {
                log::warn!("Hyprland events unavailable ({e}); fullscreen apps won't pause drawing")
            }
        }
    }

    let mut state = State {
        conn,
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        compositor,
        layer_shell,
        shm,
        qh: qh.clone(),
        host,
        waker: waker.clone(),
        views: Vec::new(),
        gpu: None,
        preference: GpuPreference::Auto,
        cpu: None,
        software: SharedDevice::new(AdapterChoice::Software),
        next_id: 1,
        pointer: None,
        keyboard: keyboard::Keyboard::default(),
        mouse: MouseMode::Desktop,
        hyprland,
        polled: None,
        poll_at: Instant::now(),
        last_motion: None,
        toplevels: HashMap::new(),
        warned_everywhere: false,
        reported: crate::Adapters::default(),
    };
    state.host.started(waker)?;
    state.apply_mouse_mode();

    loop {
        state.update_renderer()?;
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        for i in 0..state.views.len() {
            let v = &state.views[i];
            if !v.configured {
                continue;
            }
            if v.frame_pending.is_some() {
                // Hidden screens may never get their frame callback.
                if let Some(at) = state.release_idle_gpu(i, None, now) {
                    next = Some(next.map_or(at, |n| n.min(at)));
                }
                continue;
            }
            let due = state.host.next_frame(v.id, now);
            if let Some(at) = due {
                let at = v.retry_at.map_or(at, |retry| at.max(retry));
                if at <= now {
                    state.draw(i, now)?;
                    if let Some(retry) = state.views[i].retry_at {
                        next = Some(next.map_or(retry, |n| n.min(retry)));
                    }
                    continue;
                }
                next = Some(next.map_or(at, |n| n.min(at)));
            }
            if due.is_none_or(|at| at > now + TRIM_AFTER) {
                state.views[i].trim();
            }
            if let Some(at) = state.release_idle_gpu(i, due, now) {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        if state.gpu.is_some() && !state.views.iter().any(|v| matches!(v.paint, Paint::Gpu(_))) {
            log::info!("no screen draws on the GPU; closing the GPU device");
            state.gpu = None;
        }
        let used = state.views.iter().any(|v| v.software);
        state.software.release_unless(used);
        state.report_adapters();
        if state.polling() {
            if state.poll_at <= now {
                state.poll_cursor(now);
            }
            next = Some(next.map_or(state.poll_at, |n| n.min(state.poll_at)));
        }
        state.apply_keyboard_mode();
        let timeout = next.map(|at| at.saturating_duration_since(Instant::now()));
        event_loop
            .dispatch(timeout, &mut state)
            .map_err(|e| failed("lost the Wayland compositor", &e))?;
        if state.host.should_quit() {
            return Ok(());
        }
    }
}

enum Paint {
    Pending,
    Cpu,
    Gpu(Box<crate::gpu::Surface>),
}

/// One output and its wallpaper surface.
struct View {
    id: ScreenId,
    output: wl_output::WlOutput,
    layer: LayerSurface,
    shm: Option<shm::Buffers>,
    paint: Paint,
    retry_at: Option<Instant>,
    /// Surface size in logical pixels, from the last configure.
    size: (u32, u32),
    scale: i32,
    configured: bool,
    keyboard_on: bool,
    frame_pending: Option<wl_callback::WlCallback>,
    covered: bool,
    name: String,
    /// `auto` renderer: draw on the GPU (when it works).
    want_gpu: bool,
    /// What drawing on the CPU costs, to decide `want_gpu`.
    cost: Cost,
    /// The last frame drawn on the GPU.
    gpu_drawn: Option<Instant>,
    /// This screen's `renderer` setting, as last applied.
    mode: RendererMode,
    /// A shader's state when it runs on the software adapter.
    runner: Runner,
    /// The last frame was a shader run on the software adapter.
    software: bool,
    /// Why the GPU can't be used here: stay on the CPU until a setting
    /// changes.
    no_gpu: Option<String>,
    /// What [`Host::gpu_changed`] was last told.
    reported_gpu: ScreenGpu,
    surface_retry: Retry,
    device_retry: Retry,
}

impl View {
    /// Adds the CPU drawing time since `started` and, once a window is
    /// complete, asks for the GPU if drawing here is expensive.
    fn measure(&mut self, started: Instant, now: Instant) {
        if let Some(share) = self.cost.add(started.elapsed(), now) {
            log::info!(
                "{}: drawing takes {:.1}% of a core; moving to the GPU",
                self.name,
                share * 100.0
            );
            self.want_gpu = true;
            self.paint = Paint::Pending;
        }
    }

    /// Frees the shared-memory buffers once the compositor is done with
    /// them. A static wallpaper then costs no buffer memory at all.
    fn trim(&mut self) {
        if self.shm.as_ref().is_some_and(shm::Buffers::released) {
            self.shm = None;
            log::debug!("{}: idle, freed shared-memory buffers", self.name);
        }
    }

    fn pixels(&self) -> (u32, u32) {
        let s = self.scale.max(1) as u32;
        (self.size.0 * s, self.size.1 * s)
    }
}

/// A window as `wlr-foreign-toplevel-management` describes it.
#[derive(Default)]
struct Toplevel {
    pending: Vec<u32>,
    fullscreen: bool,
    activated: bool,
    outputs: Vec<wl_output::WlOutput>,
}

struct State {
    conn: Connection,
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    qh: QueueHandle<State>,
    host: Box<dyn Host>,
    waker: Waker,
    views: Vec<View>,
    gpu: Option<gpu::Gpu>,
    /// The GPU setting last applied, which chose `gpu`.
    preference: GpuPreference,
    cpu: Option<Renderer>,
    /// The software adapter for shaders drawn on the CPU.
    software: SharedDevice,
    next_id: ScreenId,
    pointer: Option<(wl_seat::WlSeat, wl_pointer::WlPointer)>,
    keyboard: keyboard::Keyboard,
    /// The mouse mode currently applied to the surfaces.
    mouse: MouseMode,
    hyprland: Option<Hyprland>,
    /// Last polled cursor position (`everywhere` mode).
    polled: Option<(f32, f32)>,
    poll_at: Instant,
    last_motion: Option<Instant>,
    toplevels: HashMap<ObjectId, Toplevel>,
    warned_everywhere: bool,
    /// What [`Host::adapters`] was last told.
    reported: crate::Adapters,
}

impl State {
    fn view_of(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.views
            .iter()
            .position(|v| v.layer.wl_surface() == surface)
    }

    /// Applies changed renderer and GPU settings and wallpaper kinds.
    fn update_renderer(&mut self) -> Result<(), Error> {
        let preferred = *self.host.gpu_preference() != self.preference;
        if preferred {
            self.preference = self.host.gpu_preference().clone();
            log::info!("GPU setting is now {}", self.preference);
        }
        for v in &mut self.views {
            let mode = self.host.renderer_mode(v.id);
            // The wallpaper can change without changing the renderer
            // setting. With `gpu`, a screen is only on the CPU to explain a
            // failure: a newly chosen shader tries the GPU again.
            let promote = matches!(v.paint, Paint::Cpu)
                && self.host.shows_shader(v.id)
                && match mode {
                    RendererMode::Auto => v.no_gpu.is_none(),
                    RendererMode::Gpu => true,
                    RendererMode::Cpu => false,
                };
            // Only screens that use a GPU, or want one, care which.
            let reopen = preferred
                && mode != RendererMode::Cpu
                && (!matches!(v.paint, Paint::Cpu) || v.no_gpu.is_some());
            if mode != v.mode || promote || reopen {
                if mode != v.mode || preferred || mode == RendererMode::Gpu {
                    v.no_gpu = None;
                    v.surface_retry.reset();
                    v.device_retry.reset();
                }
                if mode != v.mode {
                    log::info!("{}: renderer setting is now {mode}", v.name);
                }
                v.mode = mode;
                v.paint = Paint::Pending;
                v.retry_at = None;
                v.frame_pending = None;
                v.runner.reset();
                renderer_changed(&mut *self.host, v, None, None);
                self.host.redraw(v.id);
            }
        }
        if preferred {
            // No screen draws on it any more.
            self.gpu = None;
        }
        if let Some(Err(e)) = self.gpu.as_ref().map(gpu::Gpu::check) {
            self.device_lost(&e)?;
        }
        Ok(())
    }

    /// Closes everything that depended on the lost GPU device, then
    /// recovers or moves each screen that used it.
    fn device_lost(&mut self, error: &str) -> Result<(), Error> {
        let mut lost = Vec::new();
        for (i, v) in self.views.iter_mut().enumerate() {
            if matches!(v.paint, Paint::Gpu(_)) {
                v.paint = Paint::Pending;
                lost.push(i);
            }
        }
        self.gpu = None;
        for i in lost {
            self.recover_device(i, error)?;
        }
        Ok(())
    }

    /// Opens a lost GPU again for screen `i`, a bounded number of times.
    /// Other grids in `auto` play on with the CPU at once.
    fn recover_device(&mut self, i: usize, error: &str) -> Result<(), Error> {
        let v = &mut self.views[i];
        if (v.mode != RendererMode::Auto || self.host.shows_shader(v.id))
            && let Some(at) = v.device_retry.failed(Instant::now())
        {
            log::warn!("{}: {error}; opening the GPU again", v.name);
            self.gpu_later(i, at);
            return Ok(());
        }
        self.gpu_failed(i, error)
    }

    /// Screen `i` starts over on the GPU at `at` and shows its last picture
    /// until then.
    fn gpu_later(&mut self, i: usize, at: Instant) {
        let v = &mut self.views[i];
        v.paint = Paint::Pending;
        v.retry_at = Some(at);
        v.frame_pending = None;
        renderer_changed(&mut *self.host, v, None, None);
        self.host.redraw(v.id);
    }

    /// Handles a failed GPU frame on screen `i` (ADR 0031).
    fn frame_failed(&mut self, i: usize, failure: Failure) -> Result<(), Error> {
        match failure {
            Failure::Device(e) => self.device_lost(&e),
            Failure::Surface(e) => {
                let v = &mut self.views[i];
                let Some(at) = v.surface_retry.failed(Instant::now()) else {
                    return self.gpu_failed(i, &e);
                };
                log::warn!("{}: GPU surface failed ({e}); making a new one", v.name);
                self.gpu_later(i, at);
                Ok(())
            }
            Failure::Shader(e) | Failure::Unsupported(e) => self.gpu_failed(i, &e),
        }
    }

    /// Tells the host which devices are open, when that changed.
    fn report_adapters(&mut self) {
        let now = crate::Adapters {
            gpu: self.gpu.as_ref().map(|gpu| gpu.adapter_id().to_string()),
            gpu_memory: self.gpu.as_ref().map_or(0, gpu::Gpu::memory_bytes),
            software: self.software.adapter(),
        };
        if now != self.reported {
            self.reported = now.clone();
            self.host.adapters(now);
        }
    }

    fn gpu_failed(&mut self, i: usize, error: &str) -> Result<(), Error> {
        let v = &mut self.views[i];
        if v.mode == RendererMode::Gpu {
            if self.preference == GpuPreference::Auto {
                return Err(Error::Failed(format!(
                    "{}: GPU renderer required: {error}",
                    v.name
                )));
            }
            // Only the chosen GPU is ruled out, and Settings needs a
            // running daemon to choose another: say so on the screen.
            log::error!("{}: the chosen GPU can't be used: {error}", v.name);
            let message = format!(
                "The GPU renderer can't draw on this display: {error}. \
                 Choose another GPU, or CPU or Auto in the renderer setting."
            );
            self.host.wallpaper_failed(v.id, &message);
        } else {
            log::warn!(
                "{}: GPU renderer failed ({error}); using CPU renderer",
                v.name
            );
        }
        v.no_gpu = Some(error.to_owned());
        v.device_retry.recovered();
        v.paint = Paint::Cpu;
        v.retry_at = None;
        v.frame_pending = None;
        renderer_changed(&mut *self.host, v, Some(ActiveRenderer::Cpu), None);
        self.host.redraw(v.id);
        Ok(())
    }

    /// With `renderer = "auto"`, moves screen `i` back to the CPU when it
    /// has drawn nothing on the GPU for [`GPU_IDLE`] and no frame is due
    /// soon. Returns when to check again.
    fn release_idle_gpu(
        &mut self,
        i: usize,
        due: Option<Instant>,
        now: Instant,
    ) -> Option<Instant> {
        let v = &mut self.views[i];
        if v.mode != RendererMode::Auto
            || !matches!(v.paint, Paint::Gpu(_))
            || self.host.shows_shader(v.id)
        {
            return None;
        }
        let drawn = *v.gpu_drawn.get_or_insert(now);
        if due.is_some_and(|at| at <= now + TRIM_AFTER) {
            return None;
        }
        let at = drawn + GPU_IDLE;
        if at > now {
            return Some(at);
        }
        log::info!("{}: idle on the GPU; moving back to the CPU", v.name);
        v.want_gpu = false;
        v.gpu_drawn = None;
        v.paint = Paint::Pending;
        v.frame_pending = None;
        v.retry_at = None;
        renderer_changed(&mut *self.host, v, None, None);
        self.host.redraw(v.id);
        None
    }

    fn start_gpu(&mut self, i: usize) -> Result<(), String> {
        let v = &mut self.views[i];
        let surface = if let Some(gpu) = &self.gpu {
            gpu.surface(&self.conn, &v.layer)?
        } else {
            let request = GpuRequest {
                preference: self.preference.clone(),
                compute: self.host.shows_shader(v.id),
            };
            let (gpu, surface) = gpu::Gpu::new(&self.conn, &v.layer, &self.waker, &request)?;
            self.gpu = Some(gpu);
            surface
        };
        v.paint = Paint::Gpu(Box::new(surface));
        v.shm = None;
        log::info!("{}: using GPU renderer", v.name);
        renderer_changed(
            &mut *self.host,
            v,
            Some(ActiveRenderer::Gpu),
            self.gpu.as_ref(),
        );
        Ok(())
    }

    fn draw(&mut self, i: usize, now: Instant) -> Result<(), Error> {
        let v = &mut self.views[i];
        v.retry_at = None;
        if matches!(v.paint, Paint::Pending) {
            // Shaders start on the GPU with `auto` (ADR 0024); other kinds
            // move there when drawing them on the CPU gets expensive.
            let gpu = match v.mode {
                RendererMode::Gpu => true,
                RendererMode::Auto => {
                    (v.want_gpu || self.host.shows_shader(v.id)) && v.no_gpu.is_none()
                }
                RendererMode::Cpu => false,
            };
            if !gpu {
                log::info!("{}: using CPU renderer", v.name);
                v.paint = Paint::Cpu;
                v.cost.reset();
                renderer_changed(&mut *self.host, v, Some(ActiveRenderer::Cpu), None);
            } else if let Err(e) = self.start_gpu(i) {
                if let Some(Err(lost)) = self.gpu.as_ref().map(gpu::Gpu::check) {
                    self.device_lost(&lost)?;
                    self.recover_device(i, &lost)?;
                } else if self.views[i].device_retry.recovering() {
                    // A driver that restarts can take a moment to return.
                    self.recover_device(i, &e)?;
                } else {
                    self.gpu_failed(i, &e)?;
                }
            }
        }
        if matches!(self.views[i].paint, Paint::Gpu(_))
            && let Err(e) = self.draw_gpu(i, now)
        {
            self.frame_failed(i, e)?;
        }
        if matches!(self.views[i].paint, Paint::Cpu) {
            self.draw_cpu(i, now)?;
        }
        Ok(())
    }

    fn draw_gpu(&mut self, i: usize, now: Instant) -> Result<(), Failure> {
        let cpu_before = process::cpu_time();
        let v = &mut self.views[i];
        let size = v.pixels();
        let gpu = self.gpu.as_mut().expect("GPU surface has a device");
        let Paint::Gpu(surface) = &mut v.paint else {
            unreachable!()
        };
        v.software = false;
        let id = v.id;
        let Some(frame) = self.host.frame(id, now) else {
            return Ok(());
        };
        if surface.shows(&frame, size) {
            // Same picture as on screen: nothing to send.
            self.host.shown(
                id,
                now,
                Drawn {
                    cpu: spent(cpu_before, process::cpu_time()),
                    video_memory: surface.memory_bytes(),
                    ..Drawn::default()
                },
            );
            return Ok(());
        }
        let Some(texture) = surface.acquire(gpu.renderer(), size)? else {
            v.retry_at = Some(Instant::now() + RETRY_AFTER);
            return Ok(());
        };
        let shader = matches!(frame.picture, Picture::Shader(_));
        let mut failed_shader = None;
        match gpu.draw(surface, &frame, &texture, size) {
            Ok(()) => {}
            Err(Failure::Shader(e)) => failed_shader = Some(e),
            // With `auto` the software adapter can still run it.
            Err(Failure::Unsupported(e)) if shader && v.mode != RendererMode::Auto => {
                failed_shader = Some(e);
            }
            Err(e) => return Err(e),
        }
        if let Some(e) = failed_shader {
            drop(texture);
            log::error!("{}: {e}", v.name);
            self.host.wallpaper_failed(id, &e);
            self.host.redraw(id);
            // No frame callback will arrive for the discarded texture.
            v.retry_at = Some(now);
            return Ok(());
        }
        v.gpu_drawn = Some(now);

        let wl = v.layer.wl_surface();
        v.frame_pending = Some(wl.frame(&self.qh, FrameDone(id)));
        gpu.present(texture)?;
        v.device_retry.recovered();
        let drawn = Drawn {
            presented: true,
            cpu: spent(cpu_before, process::cpu_time()),
            gpu: if shader {
                surface.take_gpu_time()
            } else {
                None
            },
            software: false,
            video_memory: surface.memory_bytes(),
        };
        self.host.shown(id, now, drawn);
        Ok(())
    }

    fn draw_cpu(&mut self, i: usize, now: Instant) -> Result<(), Error> {
        let cpu_before = process::cpu_time();
        let v = &mut self.views[i];
        let size = v.pixels();
        let name = &v.name;
        let error = |e: String| Error::Failed(format!("{name}: shared memory buffer: {e}"));
        if v.shm.as_ref().is_none_or(|b| b.size() != size) {
            v.shm = Some(shm::Buffers::new(&self.shm, size).map_err(error)?);
        }
        let buffers = v.shm.as_mut().expect("just made");
        if !buffers.ready().map_err(error)? {
            // The compositor still holds every buffer; it releases one soon.
            v.retry_at = Some(Instant::now() + BUFFER_WAIT);
            return Ok(());
        }
        let id = v.id;
        let Some(frame) = self.host.frame(id, now) else {
            return Ok(());
        };
        let cpu = self
            .cpu
            .get_or_insert_with(|| Renderer::new(Font::bundled()));
        let surface = v.layer.wl_surface().clone();
        let started = Instant::now();
        let grid;
        let picture = match &frame.picture {
            Picture::Grid(g) => {
                v.runner.reset();
                v.software = false;
                *g
            }
            Picture::Shader(shader) => {
                v.software = true;
                match self.software.draw(&mut v.runner, shader, now) {
                    Ok(g) => {
                        grid = g;
                        &grid
                    }
                    // The screen keeps its picture until the adapter is
                    // back; no runner may keep a buffer of the lost one.
                    Err(DrawError::Lost { retry, .. }) => {
                        v.retry_at = Some(retry);
                        self.host.redraw(id);
                        self.views.iter_mut().for_each(|v| v.runner.reset());
                        return Ok(());
                    }
                    Err(DrawError::Failed(e)) => {
                        let name = v.name.clone();
                        log::error!("{name}: {e}");
                        self.host.wallpaper_failed(id, &e);
                        self.host.redraw(id);
                        v.retry_at = Some(now);
                        if self.software.name().is_none() {
                            self.views.iter_mut().for_each(|v| v.runner.reset());
                        }
                        return Ok(());
                    }
                }
            }
        };
        let shown = buffers
            .show(cpu, picture, &frame.placement, frame.background, &surface)
            .map_err(error)?;
        if v.mode == RendererMode::Auto && v.no_gpu.is_none() && !v.software {
            v.measure(started, now);
        }
        if shown {
            v.frame_pending = Some(surface.frame(&self.qh, FrameDone(id)));
            v.layer.commit();
        }
        let drawn = Drawn {
            presented: shown,
            cpu: spent(cpu_before, process::cpu_time()),
            gpu: None,
            software: v.software,
            video_memory: 0,
        };
        self.host.shown(id, now, drawn);
        Ok(())
    }

    /// Applies the host's mouse mode to every surface.
    fn apply_mouse_mode(&mut self) {
        let mut mode = self.host.mouse_mode();
        if mode == MouseMode::Everywhere && self.hyprland.is_none() {
            if !self.warned_everywhere {
                log::warn!(
                    "mouse mode \"everywhere\" needs Hyprland; reacting over the desktop only"
                );
                self.warned_everywhere = true;
            }
            mode = MouseMode::Desktop;
        }
        if mode == self.mouse {
            return;
        }
        let was = self.mouse;
        self.mouse = mode;
        for v in &self.views {
            set_input_region(&self.compositor, v, mode);
            v.layer.commit();
        }
        if was == MouseMode::Everywhere || mode == MouseMode::Off {
            // Forget where the cursor was; the new mode reports it afresh.
            let now = Instant::now();
            for v in &self.views {
                self.host.pointer(v.id, PointerEvent::Left, now);
            }
            self.polled = None;
        }
    }

    fn polling(&self) -> bool {
        self.mouse == MouseMode::Everywhere && self.hyprland.is_some()
    }

    /// Asks Hyprland where the cursor is and routes it to the screen under
    /// it.
    fn poll_cursor(&mut self, now: Instant) {
        let Some(at) = self.hyprland.as_ref().and_then(Hyprland::cursor) else {
            self.poll_at = now + POLL_RESTING;
            return;
        };
        if self.polled != Some(at) {
            self.polled = Some(at);
            self.last_motion = Some(now);
            for v in &self.views {
                let info = self.outputs.info(&v.output);
                let geometry = info.and_then(|i| Some((i.logical_position?, i.logical_size?)));
                let Some(((lx, ly), (lw, lh))) = geometry else {
                    continue;
                };
                let nx = (at.0 - lx as f32) / lw as f32;
                let ny = (at.1 - ly as f32) / lh as f32;
                let event = if (0.0..1.0).contains(&nx) && (0.0..1.0).contains(&ny) {
                    let (w, h) = v.pixels();
                    PointerEvent::Moved {
                        x: nx * w as f32,
                        y: ny * h as f32,
                    }
                } else {
                    PointerEvent::Left
                };
                self.host.pointer(v.id, event, now);
            }
        }
        let moving = self.last_motion.is_some_and(|t| now - t < MOVING_FOR);
        self.poll_at = now + if moving { POLL_MOVING } else { POLL_RESTING };
    }

    /// Reads Hyprland's event stream; refreshes covered screens when a
    /// relevant event arrives.
    fn hyprland_events(&mut self, mut stream: &UnixStream) -> PostAction {
        let mut buf = [0u8; 4096];
        let mut text = String::new();
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    log::warn!("Hyprland closed its event socket; fullscreen detection stops");
                    return PostAction::Remove;
                }
                Ok(n) => text.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    log::warn!("Hyprland event socket: {e}; fullscreen detection stops");
                    return PostAction::Remove;
                }
            }
        }
        if text.lines().any(hyprland::relevant) {
            self.refresh_hyprland_covered();
        }
        PostAction::Continue
    }

    fn refresh_hyprland_covered(&mut self) {
        let Some(h) = &self.hyprland else { return };
        match h.covered_monitors() {
            Ok(names) => self.set_covered(|v| names.contains(&v.name)),
            Err(e) => log::debug!("Hyprland: can't read monitors and windows: {e}"),
        }
    }

    fn refresh_toplevel_covered(&mut self) {
        let covering: Vec<wl_output::WlOutput> = self
            .toplevels
            .values()
            .filter(|t| t.fullscreen && t.activated)
            .flat_map(|t| t.outputs.iter().cloned())
            .collect();
        self.set_covered(|v| covering.contains(&v.output));
    }

    fn set_covered(&mut self, covered: impl Fn(&View) -> bool) {
        for v in &mut self.views {
            let c = covered(v);
            if c != v.covered {
                v.covered = c;
                let what = if c {
                    "covered by a fullscreen app"
                } else {
                    "visible again"
                };
                log::info!("{}: {what}", v.name);
                self.host.covered(v.id, c);
            }
        }
    }
}

/// Tells the host how screen `v` is presented now: first which GPU does it,
/// or why none can.
fn renderer_changed(
    host: &mut dyn Host,
    v: &mut View,
    renderer: Option<ActiveRenderer>,
    gpu: Option<&gpu::Gpu>,
) {
    let now = match (gpu, &v.no_gpu) {
        (Some(gpu), _) => ScreenGpu::Used(gpu.adapter_id()),
        (None, Some(error)) => ScreenGpu::Unavailable(error.clone()),
        (None, None) => ScreenGpu::Unused,
    };
    if now != v.reported_gpu {
        v.reported_gpu = now.clone();
        host.gpu_changed(v.id, now);
    }
    host.renderer_changed(v.id, renderer);
}

fn set_input_region(compositor: &CompositorState, v: &View, mode: MouseMode) {
    let surface = v.layer.wl_surface();
    if mode == MouseMode::Off {
        // An empty region: every click goes to whatever is below.
        match Region::new(compositor) {
            Ok(region) => surface.set_input_region(Some(region.wl_region())),
            Err(e) => log::warn!("can't make clicks pass through: {e}"),
        }
    } else {
        surface.set_input_region(None);
    }
}

/// Make and model, without the connector name some compositors append.
/// What the host is told about a configured view.
fn screen_of(outputs: &OutputState, v: &View) -> Screen {
    let (width, height) = v.pixels();
    let info = outputs.info(&v.output);
    let area = info.as_ref().and_then(|i| {
        let (x, y) = i.logical_position?;
        let (w, h) = i.logical_size?;
        Some(Area {
            x,
            y,
            width: u32::try_from(w).ok()?,
            height: u32::try_from(h).ok()?,
        })
    });
    let refresh_mhz = info
        .as_ref()
        .and_then(|i| i.modes.iter().find(|m| m.current))
        .and_then(|m| u32::try_from(m.refresh_rate).ok())
        .filter(|&r| r > 0);
    Screen {
        primary: false,
        assignment_warning: None,
        id: v.id,
        name: v.name.clone(),
        description: describe(outputs, &v.output),
        width,
        height,
        area,
        refresh_mhz,
    }
}

fn describe(outputs: &OutputState, output: &wl_output::WlOutput) -> String {
    let Some(i) = outputs.info(output) else {
        return String::new();
    };
    let text = i
        .description
        .clone()
        .unwrap_or_else(|| format!("{} {}", i.make, i.model));
    let suffix = i.name.map(|n| format!(" ({n})")).unwrap_or_default();
    text.strip_suffix(&suffix)
        .unwrap_or(&text)
        .trim()
        .to_string()
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(i) = self.view_of(surface) else {
            return;
        };
        let v = &mut self.views[i];
        if v.scale == factor.max(1) {
            return;
        }
        v.scale = factor.max(1);
        surface.set_buffer_scale(v.scale);
        v.frame_pending = None;
        v.retry_at = None;
        if v.configured {
            let screen = screen_of(&self.outputs, v);
            self.host.screen(&screen);
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let info = self.outputs.info(&output);
        let id = self.next_id;
        self.next_id += 1;
        let name = info
            .as_ref()
            .and_then(|i| i.name.clone())
            .unwrap_or_else(|| format!("screen-{id}"));
        let scale = info.as_ref().map_or(1, |i| i.scale_factor.max(1));

        let surface = self.compositor.create_surface(qh);
        surface.set_buffer_scale(scale);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Background,
            Some(NAMESPACE),
            Some(&output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_size(0, 0);
        let view = View {
            id,
            output,
            layer,
            shm: None,
            paint: Paint::Pending,
            retry_at: None,
            size: (0, 0),
            scale,
            configured: false,
            keyboard_on: false,
            frame_pending: None,
            covered: false,
            name,
            want_gpu: false,
            cost: Cost::default(),
            gpu_drawn: None,
            mode: self.host.renderer_mode(id),
            runner: Runner::new(),
            software: false,
            no_gpu: None,
            reported_gpu: ScreenGpu::Unused,
            surface_retry: Retry::surface(),
            device_retry: Retry::device(),
        };
        set_input_region(&self.compositor, &view, self.mouse);
        view.layer.commit();
        log::info!(
            "{}: found ({})",
            view.name,
            describe(&self.outputs, &view.output)
        );
        self.views.push(view);
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        // A size change arrives as a new layer configure; this reports a
        // moved screen or a new refresh rate.
        if let Some(v) = self
            .views
            .iter()
            .find(|v| v.output == output && v.configured)
        {
            let screen = screen_of(&self.outputs, v);
            self.host.screen(&screen);
        }
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(i) = self.views.iter().position(|v| v.output == output) {
            let v = self.views.remove(i);
            log::info!("{}: removed", v.name);
            if v.configured {
                self.host.screen_removed(v.id);
            }
        }
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(i) = self.views.iter().position(|v| &v.layer == layer) {
            let v = self.views.remove(i);
            log::info!("{}: the compositor closed our surface", v.name);
            if v.configured {
                self.host.screen_removed(v.id);
            }
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(i) = self.views.iter().position(|v| &v.layer == layer) else {
            return;
        };
        let v = &mut self.views[i];
        let (w, h) = configure.new_size;
        if w == 0 || h == 0 {
            return;
        }
        let changed = !v.configured || v.size != (w, h);
        v.size = (w, h);
        v.configured = true;
        // A configure must be answered with a new buffer, even if a frame
        // for the previous configuration is still pending.
        v.frame_pending = None;
        v.retry_at = None;
        if let Some(b) = &mut v.shm {
            b.forget();
        }
        if let Paint::Gpu(s) = &mut v.paint {
            s.forget();
        }
        self.host.redraw(v.id);
        if changed {
            let screen = screen_of(&self.outputs, v);
            log::info!("{}: {} × {}", screen.name, screen.width, screen.height);
            let (id, covered) = (v.id, v.covered);
            self.host.screen(&screen);
            // Covered state may have been found before the host knew this
            // screen; repeat it so a fullscreen app at start-up pauses it.
            if covered {
                self.host.covered(id, true);
            }
            if self.hyprland.is_some() {
                self.refresh_hyprland_covered();
            }
        }
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            match self.seats.get_pointer(qh, &seat) {
                Ok(p) => self.pointer = Some((seat, p)),
                Err(e) => log::warn!("no mouse input: {e}"),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            self.remove_pointer(&seat);
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.remove_pointer(&seat);
    }
}

impl State {
    fn remove_pointer(&mut self, seat: &wl_seat::WlSeat) {
        if self.pointer.as_ref().is_some_and(|(s, _)| s == seat)
            && let Some((_, p)) = self.pointer.take()
        {
            if p.version() >= 3 {
                p.release();
            }
            self.drop_keyboard();
        }
    }
}

fn scroll_lines(axis: AxisScroll) -> f32 {
    if axis.value120 != 0 {
        axis.value120 as f32 / 120.0
    } else if axis.discrete != 0 {
        axis.discrete as f32
    } else {
        axis.absolute as f32 / 15.0
    }
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[WlPointerEvent],
    ) {
        if self.mouse == MouseMode::Off || !self.pointer.as_ref().is_some_and(|(_, p)| p == pointer)
        {
            return;
        }
        let polled = self.polling();
        let now = Instant::now();
        for event in events {
            let Some(i) = self.view_of(&event.surface) else {
                continue;
            };
            let id = self.views[i].id;
            let s = self.views[i].scale.max(1) as f32;
            let (x, y) = (event.position.0 as f32 * s, event.position.1 as f32 * s);
            let e = match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } if !polled => {
                    PointerEvent::Moved { x, y }
                }
                PointerEventKind::Leave { .. } if !polled => PointerEvent::Left,
                PointerEventKind::Press { button, .. }
                | PointerEventKind::Release { button, .. } => {
                    let pressed = matches!(event.kind, PointerEventKind::Press { .. });
                    let button = match button {
                        BTN_LEFT => Button::Left,
                        BTN_RIGHT => Button::Right,
                        BTN_MIDDLE => Button::Middle,
                        _ => continue,
                    };
                    if pressed {
                        self.keyboard_click(i);
                    }
                    PointerEvent::Button {
                        button,
                        pressed,
                        x,
                        y,
                    }
                }
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } => {
                    let (dx, dy) = (scroll_lines(horizontal), scroll_lines(vertical));
                    if dx == 0.0 && dy == 0.0 {
                        continue;
                    }
                    PointerEvent::Scroll { dx, dy }
                }
                _ => continue,
            };
            self.host.pointer(id, e, now);
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

/// User data of the `wlr-foreign-toplevel-management` manager.
struct FrameDone(ScreenId);

impl Dispatch2<wl_callback::WlCallback, State> for FrameDone {
    fn event(
        &self,
        state: &mut State,
        callback: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        // A callback from before a resize or renderer switch must not
        // release the frame currently in flight.
        if matches!(event, wl_callback::Event::Done { .. })
            && let Some(view) = state.views.iter_mut().find(|v| v.id == self.0)
            && view.frame_pending.as_ref() == Some(callback)
        {
            view.frame_pending = None;
        }
    }
}

struct ToplevelManager;

/// User data of one toplevel handle.
struct ToplevelHandle;

impl Dispatch2<manager::ZwlrForeignToplevelManagerV1, State> for ToplevelManager {
    fn event(
        &self,
        state: &mut State,
        _: &manager::ZwlrForeignToplevelManagerV1,
        event: manager::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let manager::Event::Toplevel { toplevel } = event {
            state.toplevels.insert(toplevel.id(), Toplevel::default());
        }
    }

    fn event_created_child(opcode: u16, qh: &QueueHandle<State>) -> Arc<dyn ObjectData> {
        assert_eq!(
            opcode,
            manager::EVT_TOPLEVEL_OPCODE,
            "unexpected child of zwlr_foreign_toplevel_manager_v1"
        );
        qh.make_data::<handle::ZwlrForeignToplevelHandleV1, _>(ToplevelHandle)
    }
}

impl Dispatch2<handle::ZwlrForeignToplevelHandleV1, State> for ToplevelHandle {
    fn event(
        &self,
        state: &mut State,
        proxy: &handle::ZwlrForeignToplevelHandleV1,
        event: handle::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let id = proxy.id();
        match event {
            handle::Event::Closed => {
                state.toplevels.remove(&id);
                proxy.destroy();
                state.refresh_toplevel_covered();
            }
            handle::Event::Done => {
                if let Some(t) = state.toplevels.get_mut(&id) {
                    t.fullscreen = t.pending.contains(&(handle::State::Fullscreen as u32));
                    t.activated = t.pending.contains(&(handle::State::Activated as u32));
                }
                state.refresh_toplevel_covered();
            }
            handle::Event::State { state: bytes } => {
                if let Some(t) = state.toplevels.get_mut(&id) {
                    t.pending = bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| u32::from_ne_bytes(*b))
                        .collect();
                }
            }
            handle::Event::OutputEnter { output } => {
                if let Some(t) = state.toplevels.get_mut(&id) {
                    t.outputs.push(output);
                }
            }
            handle::Event::OutputLeave { output } => {
                if let Some(t) = state.toplevels.get_mut(&id) {
                    t.outputs.retain(|o| o != &output);
                }
            }
            _ => {}
        }
    }
}

delegate_registry!(State);
delegate_dispatch2!(State);
