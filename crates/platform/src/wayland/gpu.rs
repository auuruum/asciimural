//! Owns the wgpu device and Wayland swapchains. Presentation attaches and
//! commits the GPU buffer itself; it never goes through wl_shm or readback.

use std::ptr::NonNull;

use asciimural_render_gpu::Renderer;
use asciimural_shader::{AdapterId, GpuRequest, Kinds, Offer, OpenError, explain, has_compute};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WaylandDisplayHandle,
    WaylandWindowHandle, WindowHandle,
};
use smithay_client_toolkit::shell::{WaylandSurface, wlr_layer::LayerSurface};
use wayland_client::{Connection, Proxy};
use wgpu::PresentMode;

use crate::failure::Failure;
use crate::gpu::{Surface, surface_config};
use crate::{Frame, Waker};

#[derive(Debug, Clone)]
struct Display(Connection);

impl HasDisplayHandle for Display {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let ptr =
            NonNull::new(self.0.backend().display_ptr().cast()).ok_or(HandleError::Unavailable)?;
        // SAFETY: this Connection keeps the libwayland display alive.
        Ok(unsafe { DisplayHandle::borrow_raw(WaylandDisplayHandle::new(ptr).into()) })
    }
}

struct Handles {
    layer: LayerSurface,
    display: Display,
}

impl HasWindowHandle for Handles {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let ptr = NonNull::new(self.layer.wl_surface().id().as_ptr().cast())
            .ok_or(HandleError::Unavailable)?;
        // SAFETY: the LayerSurface owns the wl_surface and destroys it only
        // when its last clone (including the one held by wgpu) is dropped.
        Ok(unsafe { WindowHandle::borrow_raw(WaylandWindowHandle::new(ptr).into()) })
    }
}

impl HasDisplayHandle for Handles {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.display.display_handle()
    }
}

/// Drawing already waits for the frame callback.
const PRESENT: &[PresentMode] = &[PresentMode::Fifo];

pub(super) struct Gpu {
    renderer: Renderer,
    adapter: wgpu::Adapter,
    instance: wgpu::Instance,
}

impl Gpu {
    /// Opens the best GPU for `request` that can present on `layer`.
    pub fn new(
        conn: &Connection,
        layer: &LayerSurface,
        wake: &Waker,
        request: &GpuRequest,
    ) -> Result<(Self, Surface), String> {
        let enabled = wgpu::Backends::from_env().unwrap_or_default();
        let mut kinds = Kinds::default();
        let mut errors = Vec::new();
        // Try Vulkan first; no need to initialize EGL when Vulkan works.
        for (name, backend) in [
            ("Vulkan", wgpu::Backends::VULKAN),
            ("OpenGL", wgpu::Backends::GL),
        ] {
            if enabled.contains(backend) {
                match Self::open(conn, layer, wake, backend, request, &mut kinds) {
                    Ok(gpu) => return Ok(gpu),
                    Err(e) => errors.push((name, e)),
                }
            }
        }
        if errors.is_empty() {
            Err("no Wayland GPU backend enabled (Vulkan or GL)".into())
        } else {
            Err(explain(&errors))
        }
    }

    fn open(
        conn: &Connection,
        layer: &LayerSurface,
        wake: &Waker,
        backends: wgpu::Backends,
        request: &GpuRequest,
        kinds: &mut Kinds,
    ) -> Result<(Self, Surface), OpenError> {
        let desc = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(Display(
            conn.clone(),
        )));
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends, ..desc });
        let surface = create_surface(&instance, conn, layer).map_err(OpenError::Device)?;
        let adapters = pollster::block_on(instance.enumerate_adapters(backends));
        let offers: Vec<_> = adapters
            .iter()
            .map(|a| Offer {
                info: a.get_info(),
                compute: has_compute(a),
                presents: a.is_surface_supported(&surface),
            })
            .collect();
        let order = match kinds.choose(&offers, request) {
            // Present anyway: the shader then fails alone, with a reason,
            // and other wallpapers work.
            Err(OpenError::NoCompute(_)) => kinds.choose(
                &offers,
                &GpuRequest {
                    compute: false,
                    ..request.clone()
                },
            ),
            order => order,
        }?;
        let mut error = OpenError::NoHardware;
        for adapter in order.into_iter().map(|i| &adapters[i]) {
            let name = AdapterId::from(&adapter.get_info());
            let wake = wake.clone();
            match surface_config(&surface, adapter, PRESENT)
                .and_then(|config| Ok((config, Renderer::new(adapter, move || wake.wake())?)))
            {
                Ok((config, renderer)) => {
                    log::info!("GPU device: {name}");
                    return Ok((
                        Self {
                            renderer,
                            adapter: adapter.clone(),
                            instance,
                        },
                        Surface::new(surface, config),
                    ));
                }
                Err(e) => error = OpenError::Device(format!("{name}: {e}")),
            }
        }
        Err(error)
    }

    /// A surface for another screen on this device, if it can present
    /// there. A Wayland GPU presents to the compositor, not to a monitor,
    /// so one device serves every screen it doesn't explicitly refuse.
    pub fn surface(&self, conn: &Connection, layer: &LayerSurface) -> Result<Surface, String> {
        let surface = create_surface(&self.instance, conn, layer)?;
        if !self.adapter.is_surface_supported(&surface) {
            return Err(OpenError::NoPresent(self.adapter_id().to_string()).to_string());
        }
        let config = surface_config(&surface, &self.adapter, PRESENT)?;
        Ok(Surface::new(surface, config))
    }

    /// Why the device is lost, if it is.
    pub fn check(&self) -> Result<(), String> {
        self.renderer.check()
    }

    pub fn draw(
        &mut self,
        surface: &mut Surface,
        frame: &Frame<'_>,
        texture: &wgpu::SurfaceTexture,
        size: (u32, u32),
    ) -> Result<(), Failure> {
        surface.draw(&mut self.renderer, frame, texture, size)
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    pub fn adapter_id(&self) -> AdapterId {
        AdapterId::from(&self.adapter.get_info())
    }

    /// Video memory shared by all surfaces.
    pub fn memory_bytes(&self) -> u64 {
        self.renderer.memory_bytes()
    }

    pub fn present(&self, texture: wgpu::SurfaceTexture) -> Result<(), Failure> {
        self.renderer.queue().present(texture);
        self.check().map_err(Failure::Device)
    }
}

fn create_surface(
    instance: &wgpu::Instance,
    conn: &Connection,
    layer: &LayerSurface,
) -> Result<wgpu::Surface<'static>, String> {
    instance
        .create_surface(Handles {
            layer: layer.clone(),
            display: Display(conn.clone()),
        })
        .map_err(|e| format!("can't create GPU surface: {e}"))
}
