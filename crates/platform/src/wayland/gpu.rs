//! Owns the wgpu device and Wayland swapchains. Presentation attaches and
//! commits the GPU buffer itself; it never goes through wl_shm or readback.

use std::ptr::NonNull;

use std::time::Duration;

use asciimural_render_gpu::{Layer, Renderer, ShaderError, ShaderLayer};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WaylandDisplayHandle,
    WaylandWindowHandle, WindowHandle,
};
use smithay_client_toolkit::shell::{WaylandSurface, wlr_layer::LayerSurface};
use wayland_client::{Connection, Proxy};
use wgpu::{CurrentSurfaceTexture, TextureFormat};

use crate::{Frame, Picture, Waker};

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
            match surface_config(&surface, &adapter)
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
        let config = surface_config(&surface, &self.adapter)?;
        Ok(Surface::new(surface, config))
    }

    pub fn check(&self) -> Result<(), String> {
        self.renderer.check()
    }

    pub fn draw(
        &mut self,
        surface: &mut Surface,
        frame: &Frame<'_>,
        texture: &wgpu::SurfaceTexture,
        size: (u32, u32),
    ) -> Result<(), ShaderError> {
        let format = surface.format();
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        });
        match &frame.picture {
            Picture::Grid(grid) => {
                // A grid follows; a later shader starts afresh.
                surface.shader.reset();
                Ok(self.renderer.draw(
                    &mut surface.layer,
                    grid,
                    &frame.placement,
                    frame.background,
                    &view,
                    format,
                    size,
                )?)
            }
            Picture::Shader(shader) => {
                surface.layer.forget();
                self.renderer.draw_shader(
                    &mut surface.shader,
                    shader,
                    &frame.placement,
                    frame.background,
                    &view,
                    format,
                    size,
                )
            }
        }
    }

    pub fn adapter_name(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
    }

    /// Video memory shared by all surfaces.
    pub fn memory_bytes(&self) -> u64 {
        self.renderer.memory_bytes()
    }

    pub fn present(&self, texture: wgpu::SurfaceTexture) -> Result<(), String> {
        self.renderer.queue().present(texture);
        self.check()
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

fn surface_config(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
) -> Result<wgpu::SurfaceConfiguration, String> {
    let caps = surface.get_capabilities(adapter);
    let unorm = |format| {
        matches!(
            format,
            TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm
        )
    };
    let mut view_formats = vec![];
    let format = if let Some(format) = caps.formats.iter().copied().find(|&f| unorm(f)) {
        format
    } else if adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS)
        && let Some(format) = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb() && unorm(f.remove_srgb_suffix()))
    {
        // Keep byte-space blending even if only an sRGB swapchain exists.
        view_formats.push(format.remove_srgb_suffix());
        format
    } else {
        return Err("the GPU surface has no compatible 8-bit color format".into());
    };
    Ok(wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width: 0,
        height: 0,
        present_mode: wgpu::PresentMode::Fifo,
        // Drawing already waits for the frame callback; a deeper queue only
        // costs a swapchain image per screen (measured: 28 MiB of video
        // memory on three 1080p screens, same frame rate).
        desired_maximum_frame_latency: 1,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats,
    })
}

pub(super) struct Surface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    reconfigure: bool,
    timeouts: u8,
    /// The last presented frame, to skip frames that change nothing and
    /// rebuild only changed cells.
    layer: Layer,
    /// A shader wallpaper's state on this surface.
    shader: ShaderLayer,
}

impl Surface {
    fn new(surface: wgpu::Surface<'static>, config: wgpu::SurfaceConfiguration) -> Self {
        Self {
            surface,
            config,
            reconfigure: true,
            timeouts: 0,
            layer: Layer::new(),
            shader: ShaderLayer::new(),
        }
    }

    /// Whether the screen already shows exactly `frame`. Shader frames
    /// are always new.
    pub fn shows(&self, frame: &Frame<'_>, size: (u32, u32)) -> bool {
        let Picture::Grid(grid) = frame.picture else {
            return false;
        };
        !self.reconfigure
            && self
                .layer
                .shows(grid, &frame.placement, frame.background, size)
    }

    /// GPU time of a shader frame measured since the last call.
    pub fn take_gpu_time(&mut self) -> Option<Duration> {
        self.shader.take_gpu_time()
    }

    /// Video memory held for this surface: its swapchain (an estimate:
    /// up to three images), grid buffers and shader state.
    pub fn memory_bytes(&self) -> u64 {
        let image = u64::from(self.config.width) * u64::from(self.config.height) * 4;
        image * 3 + self.layer.memory_bytes() + self.shader.memory_bytes()
    }

    /// Treats the screen as showing nothing known.
    pub fn forget(&mut self) {
        self.layer.forget();
    }

    pub fn format(&self) -> TextureFormat {
        self.config.format.remove_srgb_suffix()
    }

    pub fn acquire(
        &mut self,
        gpu: &Gpu,
        (w, h): (u32, u32),
    ) -> Result<Option<wgpu::SurfaceTexture>, String> {
        gpu.check()?;
        let limit = gpu.renderer.device().limits().max_texture_dimension_2d;
        if w > limit || h > limit {
            return Err(format!(
                "{w} × {h} exceeds the GPU's {limit}-pixel texture limit"
            ));
        }
        if self.reconfigure || (w, h) != (self.config.width, self.config.height) {
            self.configure(gpu, (w, h))?;
        }
        let mut current = self.surface.get_current_texture();
        if matches!(current, CurrentSurfaceTexture::Outdated) {
            self.configure(gpu, (w, h))?;
            current = self.surface.get_current_texture();
        }
        match current {
            CurrentSurfaceTexture::Success(texture) => {
                self.timeouts = 0;
                Ok(Some(texture))
            }
            CurrentSurfaceTexture::Suboptimal(texture) => {
                self.timeouts = 0;
                self.reconfigure = true;
                Ok(Some(texture))
            }
            CurrentSurfaceTexture::Timeout if self.timeouts < 2 => {
                self.timeouts += 1;
                Ok(None)
            }
            CurrentSurfaceTexture::Timeout => Err("GPU surface repeatedly timed out".into()),
            CurrentSurfaceTexture::Occluded => Ok(None),
            other => {
                gpu.check()?;
                Err(format!("can't acquire GPU surface texture: {other:?}"))
            }
        }
    }

    fn configure(&mut self, gpu: &Gpu, (w, h): (u32, u32)) -> Result<(), String> {
        self.layer.forget();
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(gpu.renderer.device(), &self.config);
        self.reconfigure = false;
        gpu.check()
    }
}
