//! Draws a grid to a wgpu texture with a shared glyph atlas and instanced
//! quads. Coverage comes from the same font rasterizer as the CPU renderer.

mod atlas;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use asciimural_core::{Grid, Placement, Rgb};
use asciimural_render_cpu::Font;
use bytemuck::{Pod, Zeroable, cast_slice};

use atlas::{Atlas, Glyph};

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct CellQuad {
    rect: [i32; 4],
    glyph: [i32; 4],
    texel: [u32; 2],
    fg: [u8; 4],
    bg: [u8; 4],
}

impl CellQuad {
    const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![0 => Sint32x4, 1 => Sint32x4, 2 => Uint32x2, 3 => Unorm8x4, 4 => Unorm8x4];
}

/// Device and cached drawing resources, reusable across outputs and frames.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    failure: Arc<Mutex<Option<String>>>,
    font: Font,
    extent: wgpu::Buffer,
    bindings: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    atlas: Atlas,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    cells: Vec<CellQuad>,
    instances: Option<wgpu::Buffer>,
    /// ASCII glyphs at `ascii_px`, looked up without hashing.
    ascii: [Option<Glyph>; 128],
    ascii_px: u32,
}

impl Renderer {
    pub fn new(
        adapter: &wgpu::Adapter,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(
            adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("asciimural"),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_alignment(limits.clone())
                    .using_resolution(limits),
                ..Default::default()
            }),
        )
        .map_err(|e| format!("can't open GPU device: {e}"))?;
        let failure = Arc::new(Mutex::new(None));
        let fail = {
            let failure = Arc::clone(&failure);
            Arc::new(move |error: String| {
                let mut first = failure.lock().unwrap();
                if first.is_none() {
                    *first = Some(error);
                    drop(first);
                    wake();
                }
            })
        };
        let report = fail.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| report(e.to_string())));
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                fail(format!("GPU device lost: {message}"));
            }
        });

        let extent = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("target extent"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grid bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("grid layout"),
            bind_group_layouts: &[Some(&bindings)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("grid.wgsl"));
        let atlas = Atlas::new(&device, &bindings, &extent, 512);
        let renderer = Self {
            device,
            queue,
            failure,
            extent,
            bindings,
            layout,
            shader,
            atlas,
            font: Font::bundled(),
            pipelines: HashMap::new(),
            cells: Vec::new(),
            instances: None,
            ascii: [None; 128],
            ascii_px: 0,
        };
        renderer.check()?;
        Ok(renderer)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The first device error is retained so it can be handled on the drawing thread.
    pub fn check(&self) -> Result<(), String> {
        match &*self.failure.lock().unwrap() {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    /// Draws an opaque frame into a non-sRGB RGBA or BGRA attachment. The
    /// size and format must match the view. Colors are blended in byte space
    /// like the CPU renderer, not in linear light.
    pub fn draw(
        &mut self,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        (w, h): (u32, u32),
    ) -> Result<(), String> {
        self.check()?;
        let limit = self.device.limits().max_texture_dimension_2d;
        if !placement.font_px.is_finite() || placement.font_px > limit as f32 {
            return Err(format!(
                "font size {} exceeds GPU limits",
                placement.font_px
            ));
        }
        let mut side = self.atlas.side;
        let mut reset = false;
        while !self.build_cells(grid, placement, background, w, h) {
            if reset {
                if side == limit {
                    return Err(format!("glyphs cannot fit a {side} × {side} GPU atlas"));
                }
                side = (side * 2).min(limit);
            }
            // Old glyphs may be for a previous font size or another screen.
            // Repack this frame before increasing the texture size.
            self.atlas = Atlas::new(&self.device, &self.bindings, &self.extent, side);
            self.ascii = [None; 128];
            reset = true;
        }

        let bytes = cast_slice(&self.cells);
        let size = bytes.len() as u64;
        if size > self.device.limits().max_buffer_size {
            return Err("grid exceeds the GPU's instance buffer limit".into());
        }
        if size != 0 && self.instances.as_ref().is_none_or(|b| b.size() < size) {
            self.instances = Some(
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cell instances"),
                    size: size
                        .next_power_of_two()
                        .min(self.device.limits().max_buffer_size),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
            );
        }
        let instances = self.instances.as_ref().filter(|_| size != 0);
        if let Some(instances) = instances {
            self.queue.write_buffer(instances, 0, bytes);
            self.queue
                .write_buffer(&self.extent, 0, cast_slice(&[w as f32, h as f32, 0.0, 0.0]));
        }

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ASCII grid"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(background.r) / 255.0,
                            g: f64::from(background.g) / 255.0,
                            b: f64::from(background.b) / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let Some(instances) = instances {
                let pipeline = self
                    .pipelines
                    .entry(format)
                    .or_insert_with(|| pipeline(&self.device, &self.layout, &self.shader, format));
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.atlas.group, &[]);
                pass.set_vertex_buffer(0, instances.slice(..size));
                pass.draw(0..4, 0..self.cells.len() as u32);
            }
        }
        self.check()?;
        self.queue.submit([encoder.finish()]);
        self.check()
    }

    fn build_cells(&mut self, grid: &Grid, p: &Placement, bg: Rgb, w: u32, h: u32) -> bool {
        self.cells.clear();
        if self.ascii_px != p.font_px.to_bits() {
            self.ascii_px = p.font_px.to_bits();
            self.ascii = [None; 128];
        }
        let (cols, rows) = p.visible_cells(grid, w, h);
        let edge_x = |c: usize| (p.off_x + c as f32 * p.cell_w).round() as i32;
        let edge_y = |r: usize| (p.off_y + r as f32 * p.cell_h).round() as i32;
        let ascent = self.font.ascent(p.font_px);
        for r in rows {
            let (top, bottom) = (edge_y(r), edge_y(r + 1));
            let baseline = (p.off_y + r as f32 * p.cell_h + ascent).round() as i32;
            for c in cols.clone() {
                let cell = grid.cells()[r * grid.cols() + c];
                let fill = cell.bg != bg;
                if !fill && cell.is_blank() {
                    continue;
                }
                let (left, right) = (edge_x(c), edge_x(c + 1));
                let (glyph, origin) = if cell.is_blank() {
                    (Glyph::default(), [left, top])
                } else {
                    let fast = self.ascii.get(cell.ch as usize).copied().flatten();
                    let Some(g) = fast.or_else(|| {
                        let g = self
                            .atlas
                            .glyph(&self.queue, &self.font, cell.ch, p.font_px)?;
                        if let Some(slot) = self.ascii.get_mut(cell.ch as usize) {
                            *slot = Some(g);
                        }
                        Some(g)
                    }) else {
                        return false;
                    };
                    (g, [left + g.offset[0], baseline + g.offset[1]])
                };
                self.cells.push(CellQuad {
                    rect: [left, top, right, bottom],
                    glyph: [
                        origin[0],
                        origin[1],
                        origin[0] + glyph.size[0],
                        origin[1] + glyph.size[1],
                    ],
                    texel: glyph.texel,
                    fg: [cell.fg.r, cell.fg.g, cell.fg.b, 255],
                    bg: [cell.bg.r, cell.bg.g, cell.bg.b, if fill { 255 } else { 0 }],
                });
            }
        }
        true
    }
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("instanced glyph quads"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<CellQuad>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &CellQuad::ATTRIBUTES,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests;
