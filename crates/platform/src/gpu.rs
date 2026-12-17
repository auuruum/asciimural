//! wgpu presentation shared by the native desktop backends: swapchain
//! formats, acquisition and the drawing state of one surface. Backends own
//! their windows, devices and frame pacing.

use std::time::Duration;

#[cfg(windows)]
use asciimural_core::{Grid, Placement, Rgb};
use asciimural_render_gpu::{Layer, Renderer, ShaderError, ShaderLayer};
use wgpu::{CurrentSurfaceTexture, PresentMode, TextureFormat};

use crate::failure::Failure;
use crate::{Frame, Picture};

/// "Name (Backend, DeviceType)", for logs and resource reports.
pub(crate) fn adapter_name(adapter: &wgpu::Adapter) -> String {
    let info = adapter.get_info();
    format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
}

/// A byte-space (UNORM) configuration for `surface` on `adapter`, using
/// the first of `present` the surface supports, else FIFO.
pub(crate) fn surface_config(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
    present: &[PresentMode],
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
    let present_mode = present
        .iter()
        .copied()
        .find(|mode| caps.present_modes.contains(mode))
        .unwrap_or(PresentMode::Fifo);
    Ok(wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width: 0,
        height: 0,
        present_mode,
        // Backends pace frames themselves; a deeper queue only costs a
        // swapchain image per screen (measured: 28 MiB of video memory on
        // three 1080p screens, same frame rate).
        desired_maximum_frame_latency: 1,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats,
    })
}

/// One output's swapchain and what it last showed.
pub(crate) struct Surface {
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
    pub fn new(surface: wgpu::Surface<'static>, config: wgpu::SurfaceConfiguration) -> Self {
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

    /// The grid this surface last showed, if any.
    #[cfg(windows)]
    pub fn picture(&self) -> Option<(Grid, Placement, Rgb)> {
        self.layer.picture()
    }

    /// Treats the screen as showing nothing known.
    pub fn forget(&mut self) {
        self.layer.forget();
    }

    pub fn format(&self) -> TextureFormat {
        self.config.format.remove_srgb_suffix()
    }

    /// The next swapchain image at `(w, h)`, or `None` to try again later
    /// (the surface timed out, is occluded or has no pixels). After an
    /// error, drop this surface.
    pub fn acquire(
        &mut self,
        renderer: &Renderer,
        (w, h): (u32, u32),
    ) -> Result<Option<wgpu::SurfaceTexture>, Failure> {
        renderer.check().map_err(Failure::Device)?;
        if w == 0 || h == 0 {
            return Ok(None);
        }
        let limit = renderer.device().limits().max_texture_dimension_2d;
        if w > limit || h > limit {
            return Err(Failure::Unsupported(format!(
                "{w} × {h} exceeds the GPU's {limit}-pixel texture limit"
            )));
        }
        if self.reconfigure || (w, h) != (self.config.width, self.config.height) {
            self.configure(renderer, (w, h))?;
        }
        let mut current = self.surface.get_current_texture();
        if matches!(current, CurrentSurfaceTexture::Outdated) {
            self.configure(renderer, (w, h))?;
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
            CurrentSurfaceTexture::Timeout => {
                Err(Failure::Surface("GPU surface repeatedly timed out".into()))
            }
            CurrentSurfaceTexture::Occluded => Ok(None),
            other => {
                renderer.check().map_err(Failure::Device)?;
                Err(Failure::Surface(format!(
                    "can't acquire GPU surface texture: {other:?}"
                )))
            }
        }
    }

    fn configure(&mut self, renderer: &Renderer, (w, h): (u32, u32)) -> Result<(), Failure> {
        self.layer.forget();
        self.config.width = w;
        self.config.height = h;
        let device = renderer.device();
        // wgpu reports a window that is gone as an error of the device.
        // Catch it, or it would count against every other screen there.
        let scopes = [
            wgpu::ErrorFilter::Validation,
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Internal,
        ]
        .map(|filter| device.push_error_scope(filter));
        self.surface.configure(device, &self.config);
        let mut error = None;
        for scope in scopes.into_iter().rev() {
            error = pollster::block_on(scope.pop()).or(error);
        }
        renderer.check().map_err(Failure::Device)?;
        if let Some(error) = error {
            self.reconfigure = true;
            return Err(Failure::Surface(format!(
                "can't configure the GPU surface: {error}"
            )));
        }
        self.reconfigure = false;
        Ok(())
    }

    /// Draws `frame` into `texture`, acquired from this surface.
    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        frame: &Frame<'_>,
        texture: &wgpu::SurfaceTexture,
        size: (u32, u32),
    ) -> Result<(), Failure> {
        let result = self.draw_picture(renderer, frame, texture, size);
        result.map_err(|error| match (renderer.check(), error) {
            // Whatever the frame reported, the cause is the device.
            (Err(lost), _) => Failure::Device(lost),
            (Ok(()), ShaderError::Shader(e)) => Failure::Shader(e),
            (Ok(()), ShaderError::Compute(e) | ShaderError::Gpu(e)) => Failure::Unsupported(e),
        })
    }

    fn draw_picture(
        &mut self,
        renderer: &mut Renderer,
        frame: &Frame<'_>,
        texture: &wgpu::SurfaceTexture,
        size: (u32, u32),
    ) -> Result<(), ShaderError> {
        let format = self.format();
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        });
        match &frame.picture {
            Picture::Grid(grid) => {
                // A grid follows; a later shader starts afresh.
                self.shader.reset();
                Ok(renderer.draw(
                    &mut self.layer,
                    grid,
                    &frame.placement,
                    frame.background,
                    &view,
                    format,
                    size,
                )?)
            }
            Picture::Shader(shader) => {
                self.layer.forget();
                renderer.draw_shader(
                    &mut self.shader,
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
}
