//! Owns the wgpu device and Wayland swapchains. Presentation attaches and
//! commits the GPU buffer itself; it never goes through wl_shm or readback.

use std::ptr::NonNull;

use asciimural_render_gpu::Renderer;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WaylandDisplayHandle,
    WaylandWindowHandle, WindowHandle,
};
use smithay_client_toolkit::shell::{WaylandSurface, wlr_layer::LayerSurface};
use wayland_client::{Connection, Proxy};
use wgpu::PresentMode;

use crate::failure::Failure;
use crate::gpu::{Surface, adapter_name, surface_config};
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
    pub fn new(
        conn: &Connection,
        layer: &LayerSurface,
        wake: &Waker,
    ) -> Result<(Self, Surface), String> {
        let enabled = wgpu::Backends::from_env().unwrap_or_default();
        let mut errors = Vec::new();
        // Try Vulkan first; no need to initialize EGL when Vulkan works.
        for backend in [wgpu::Backends::VULKAN, wgpu::Backends::GL] {
            if enabled.contains(backend) {
                match Self::open(conn, layer, wake, backend) {
                    Ok(gpu) => return Ok(gpu),
                    Err(e) => errors.push(format!("{backend:?}: {e}")),
                }
            }
        }
        if errors.is_empty() {
            Err("no Wayland GPU backend enabled (Vulkan or GL)".into())
        } else {
            Err(errors.join("; "))
        }
    }

    fn open(
        conn: &Connection,
        layer: &LayerSurface,
        wake: &Waker,
        backends: wgpu::Backends,
    ) -> Result<(Self, Surface), String> {
        let desc = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(Display(
            conn.clone(),
        )));
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends, ..desc });
        let surface = create_surface(&instance, conn, layer)?;
        let mut adapters = pollster::block_on(instance.enumerate_adapters(backends));
        adapters.sort_by_key(|a| a.get_info().device_type != wgpu::DeviceType::IntegratedGpu);
        let mut error = "no hardware GPU adapter supports Wayland presentation".to_owned();
        for adapter in adapters {
            let info = adapter.get_info();
            if info.device_type == wgpu::DeviceType::Cpu || !adapter.is_surface_supported(&surface)
            {
                continue;
            }
            let wake = wake.clone();
            match surface_config(&surface, &adapter, PRESENT)
                .and_then(|config| Ok((config, Renderer::new(&adapter, move || wake.wake())?)))
            {
                Ok((config, renderer)) => {
                    log::info!("GPU device: {} ({:?})", info.name, info.backend);
                    return Ok((
                        Self {
                            renderer,
                            adapter,
                            instance,
                        },
                        Surface::new(surface, config),
                    ));
                }
                Err(e) => error = format!("{} ({:?}): {e}", info.name, info.backend),
            }
        }
        Err(error)
    }

    pub fn surface(&self, conn: &Connection, layer: &LayerSurface) -> Result<Surface, String> {
        let surface = create_surface(&self.instance, conn, layer)?;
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

    pub fn adapter_name(&self) -> String {
        adapter_name(&self.adapter)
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
