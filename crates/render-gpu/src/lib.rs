//! Draws a grid to a wgpu texture with a shared glyph atlas and instanced
//! quads. Coverage comes from the same font rasterizer as the CPU renderer.

mod atlas;
mod cells;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use asciimural_core::{Cell, Grid, Placement, Rgb, changed_cells};
use asciimural_render_cpu::Font;
use bytemuck::{Pod, Zeroable, cast_slice};

use atlas::{Atlas, Glyph};
pub use cells::{ShaderError, ShaderLayer};

/// Where one cell slot is on the target. Changes only with the layout, so
/// it is uploaded only when the whole layer is rebuilt.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Slot {
    /// Left, top, right, bottom.
    rect: [i16; 4],
    /// The baseline, then padding.
    baseline: [i16; 2],
}

/// What one cell slot shows; the per-frame upload.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct CellQuad {
    glyph: Glyph,
    fg: [u8; 4],
    /// Alpha 0: the cell keeps the frame background.
    bg: [u8; 4],
}

// Buffer copies work in 4-byte units.
const _: () = assert!(std::mem::size_of::<CellQuad>().is_multiple_of(4));

/// Pixel coordinates are 16-bit on the GPU.
const MAX_COORD: u32 = i16::MAX as u32;

/// What one target shows, kept between frames so a frame rebuilds and
/// uploads only the cells that changed. Use one per surface.
#[derive(Default)]
pub struct Layer {
    /// One quad per visible cell, row by row (blank cells get an empty
    /// quad), so drawing order and overhang blending match a full build.
    quads: Vec<CellQuad>,
    instances: Option<wgpu::Buffer>,
    /// Where each quad goes, in the same order.
    slots: Vec<Slot>,
    slot_buffer: Option<wgpu::Buffer>,
    /// `slots` changed since they were uploaded.
    slots_dirty: bool,
    /// The visible cells `quads` were built from.
    cells: Vec<Cell>,
    key: Option<Key>,
    /// The atlas the quads' texels point into.
    epoch: u64,
    /// Quads changed by the last update, sorted, to upload.
    dirty: Vec<Range<usize>>,
}

/// Changed quads closer than this many slots are uploaded together: a few
/// unchanged quads are cheaper to resend than a separate copy.
const MERGE_GAP: usize = 64;

/// Staging memory for small uploads, reused across frames. Larger uploads
/// (full rebuilds) get a one-off staging buffer instead, so a rare big
/// upload doesn't pin its memory forever.
const BELT_CHUNK: u64 = 128 << 10;

#[derive(Clone, PartialEq)]
struct Key {
    placement: Placement,
    background: Rgb,
    size: (u32, u32),
    cols: Range<usize>,
    rows: Range<usize>,
}

impl Layer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the last frame drawn with this layer was exactly this one.
    pub fn shows(
        &self,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        size: (u32, u32),
    ) -> bool {
        let Some(key) = &self.key else {
            return false;
        };
        let (cols, rows) = placement.visible_cells(grid, size.0, size.1);
        *key == Key {
            placement: *placement,
            background,
            size,
            cols: cols.clone(),
            rows: rows.clone(),
        } && rows
            .zip(self.cells.chunks_exact(cols.len().max(1)))
            .all(|(r, old)| {
                let at = r * grid.cols();
                grid.cells()[at + cols.start..at + cols.end] == *old
            })
    }

    /// The last frame drawn with this layer: its cells, their placement and
    /// the background. Cells outside the target are blank.
    pub fn picture(&self) -> Option<(Grid, Placement, Rgb)> {
        let Key {
            placement,
            background,
            cols,
            rows,
            ..
        } = self.key.as_ref()?;
        let mut grid = Grid::new(
            placement.cols.max(cols.end),
            placement.rows.max(rows.end),
            Cell::blank(*background, *background),
        );
        let width = grid.cols();
        for (r, cells) in rows.clone().zip(self.cells.chunks_exact(cols.len().max(1))) {
            grid.cells_mut()[r * width + cols.start..r * width + cols.end].copy_from_slice(cells);
        }
        Some((grid, *placement, *background))
    }

    /// Bytes of video memory this layer holds.
    pub fn memory_bytes(&self) -> u64 {
        self.instances.as_ref().map_or(0, |b| b.size())
            + self.slot_buffer.as_ref().map_or(0, |b| b.size())
    }

    /// Forgets the last frame, so the next one is built in full.
    pub fn forget(&mut self) {
        self.key = None;
    }
}

impl Slot {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Sint16x4, 1 => Sint16x2];
}

impl CellQuad {
    const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![2 => Sint16x2, 3 => Uint16x2, 4 => Uint16x2, 5 => Unorm8x4, 6 => Unorm8x4];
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
    /// Shader wallpapers' pipelines, made on first use.
    shaders: Option<cells::Shaders>,
    /// The device runs compute shaders, which shader wallpapers need.
    compute: bool,
    /// The device measures GPU time.
    timestamps: bool,
    /// A hardware device without timestamps: shader frames are timed by
    /// waiting for one now and then (see `cells.rs`).
    wall_timing: bool,
    belt: wgpu::util::StagingBelt,
    /// Counts atlas rebuilds; layers built on an older atlas start over.
    epoch: u64,
    /// The target size `extent` holds.
    extent_size: (u32, u32),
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
        let compute = adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
        // Shader wallpapers report their GPU time to the budget guard.
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        // The guard measures the software adapter by CPU time instead.
        let wall_timing = !timestamps && adapter.get_info().device_type != wgpu::DeviceType::Cpu;
        let (device, queue) = pollster::block_on(
            adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("asciimural"),
                required_features: if timestamps {
                    wgpu::Features::TIMESTAMP_QUERY
                } else {
                    wgpu::Features::empty()
                },
                // The default (`Performance`) reserves 128 MiB blocks of video
                // memory up front; a wallpaper needs a few MiB of buffers.
                // Measured on three 1080p screens: 255 → 75 MiB, same fps
                // and CPU (docs/performance.md).
                memory_hints: wgpu::MemoryHints::MemoryUsage,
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
        let belt = wgpu::util::StagingBelt::new(device.clone(), BELT_CHUNK);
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
            shaders: None,
            compute,
            timestamps,
            wall_timing,
            belt,
            epoch: 0,
            extent_size: (0, 0),
            ascii: [None; 128],
            ascii_px: 0,
        };
        renderer.check()?;
        Ok(renderer)
    }

    /// Bytes of video memory shared by every target: the glyph atlas.
    pub fn memory_bytes(&self) -> u64 {
        u64::from(self.atlas.side) * u64::from(self.atlas.side) + 16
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
    /// like the CPU renderer, not in linear light. `layer` remembers the
    /// target's previous frame; only changed cells are rebuilt and uploaded.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        layer: &mut Layer,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        (w, h): (u32, u32),
    ) -> Result<(), String> {
        self.check()?;
        if w > MAX_COORD || h > MAX_COORD {
            return Err(format!("{w} × {h} exceeds the GPU renderer's size limit"));
        }
        let limit = self.device.limits().max_texture_dimension_2d.min(1 << 15);
        if !placement.font_px.is_finite() || placement.font_px > limit as f32 {
            return Err(format!(
                "font size {} exceeds GPU limits",
                placement.font_px
            ));
        }
        let mut side = self.atlas.side;
        let mut reset = false;
        loop {
            if self
                .update(layer, grid, placement, background, w, h)
                .is_some()
            {
                break;
            }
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
            self.epoch += 1;
            reset = true;
        }

        let size = std::mem::size_of_val(layer.quads.as_slice()) as u64;
        let slot_size = std::mem::size_of_val(layer.slots.as_slice()) as u64;
        let max = self.device.limits().max_buffer_size;
        if size > max || slot_size > max {
            layer.forget();
            return Err("grid exceeds the GPU's instance buffer limit".into());
        }
        // Exact sizes: buffers change only with the layout. Keep one that
        // is at most twice too big, so toggling layouts doesn't reallocate.
        let grow = |buffer: &mut Option<wgpu::Buffer>, size: u64, label| {
            let fits = |b: &wgpu::Buffer| b.size() >= size && b.size() / 2 <= size;
            if size == 0 || buffer.as_ref().is_some_and(fits) {
                return false;
            }
            *buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            true
        };
        if grow(&mut layer.instances, size, "cell instances") {
            layer.dirty.clear();
            layer.dirty.push(0..layer.quads.len());
        }
        if grow(&mut layer.slot_buffer, slot_size, "cell slots") {
            layer.slots_dirty = true;
        }
        let buffers = layer
            .instances
            .as_ref()
            .zip(layer.slot_buffer.as_ref())
            .filter(|_| size != 0);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        if let Some((instances, slots)) = buffers {
            if std::mem::take(&mut layer.slots_dirty) {
                self.queue.write_buffer(slots, 0, cast_slice(&layer.slots));
            }
            // Sizes are multiples of 4 bytes, as copies require.
            for dirty in layer.dirty.drain(..) {
                let offset = (dirty.start * std::mem::size_of::<CellQuad>()) as u64;
                let bytes: &[u8] = cast_slice(&layer.quads[dirty]);
                match wgpu::BufferSize::new(bytes.len() as u64) {
                    Some(n) if n.get() <= BELT_CHUNK / 2 => self
                        .belt
                        .write_buffer(&mut encoder, instances, offset, n)
                        .copy_from_slice(bytes),
                    _ => self.queue.write_buffer(instances, offset, bytes),
                }
            }
        }
        self.belt.finish_and_recall_on_submit(&encoder);
        self.encode_grid(
            &mut encoder,
            view,
            format,
            (w, h),
            background,
            buffers.map(|(instances, slots)| {
                (
                    slots.slice(..slot_size),
                    instances.slice(..size),
                    layer.quads.len() as u32,
                )
            }),
        );
        self.check()?;
        self.queue.submit([encoder.finish()]);
        self.check()
    }

    /// Records the render pass that clears to `background` and draws
    /// `count` glyph quads from the slot and instance buffers.
    fn encode_grid(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        (w, h): (u32, u32),
        background: Rgb,
        buffers: Option<(wgpu::BufferSlice<'_>, wgpu::BufferSlice<'_>, u32)>,
    ) {
        if buffers.is_some() && self.extent_size != (w, h) {
            self.extent_size = (w, h);
            self.queue
                .write_buffer(&self.extent, 0, cast_slice(&[w as f32, h as f32, 0.0, 0.0]));
        }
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
        if let Some((slots, instances, count)) = buffers {
            let pipeline = self
                .pipelines
                .entry(format)
                .or_insert_with(|| pipeline(&self.device, &self.layout, &self.shader, format));
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.atlas.group, &[]);
            pass.set_vertex_buffer(0, slots);
            pass.set_vertex_buffer(1, instances);
            pass.draw(0..4, 0..count);
        }
    }

    /// A new, larger atlas, for glyphs that no longer fit.
    /// Brings `layer` up to date with the grid and records the quads that
    /// changed in `layer.dirty`. `None` if the atlas is full: start over
    /// with a new one.
    fn update(
        &mut self,
        layer: &mut Layer,
        grid: &Grid,
        p: &Placement,
        bg: Rgb,
        w: u32,
        h: u32,
    ) -> Option<()> {
        if self.ascii_px != p.font_px.to_bits() {
            self.ascii_px = p.font_px.to_bits();
            self.ascii = [None; 128];
        }
        let (cols, rows) = p.visible_cells(grid, w, h);
        let key = Key {
            placement: *p,
            background: bg,
            size: (w, h),
            cols: cols.clone(),
            rows: rows.clone(),
        };
        let full = layer.key.take().is_none_or(|k| k != key) || layer.epoch != self.epoch;
        let width = cols.len();
        if full {
            let n = width * rows.len();
            layer.quads.clear();
            layer.quads.resize(n, CellQuad::zeroed());
            layer.cells.clear();
            layer.cells.resize(n, Cell::blank(bg, bg));
            // Visible cells overlap the target, so their edges are within
            // a cell of it; 16 bits are plenty.
            let short = |v: f32| v.round() as i16;
            let edge_x = |c: usize| short(p.off_x + c as f32 * p.cell_w);
            let edge_y = |r: usize| short(p.off_y + r as f32 * p.cell_h);
            let ascent = self.font.ascent(p.font_px);
            layer.slots.clear();
            for r in rows.clone() {
                let (top, bottom) = (edge_y(r), edge_y(r + 1));
                let baseline = short(p.off_y + r as f32 * p.cell_h + ascent);
                layer.slots.extend(cols.clone().map(|c| Slot {
                    rect: [edge_x(c), top, edge_x(c + 1), bottom],
                    baseline: [baseline, 0],
                }));
            }
            layer.slots_dirty = true;
        }
        layer.dirty.clear();
        if full && !layer.quads.is_empty() {
            layer.dirty.push(0..layer.quads.len());
        }
        for (i, r) in rows.enumerate() {
            let at = r * grid.cols();
            let new = &grid.cells()[at + cols.start..at + cols.end];
            let slots = i * width..(i + 1) * width;
            if full {
                for (quad, cell) in layer.quads[slots.clone()].iter_mut().zip(new) {
                    *quad = self.quad(cell, bg, p.font_px)?;
                }
            } else {
                let mut any = false;
                for j in changed_cells(new, &layer.cells[slots.clone()]) {
                    any = true;
                    let slot = slots.start + j;
                    layer.quads[slot] = self.quad(&new[j], bg, p.font_px)?;
                    match layer.dirty.last_mut() {
                        Some(last) if slot - last.end < MERGE_GAP => last.end = slot + 1,
                        _ => layer.dirty.push(slot..slot + 1),
                    }
                }
                if !any {
                    continue;
                }
            }
            layer.cells[slots].copy_from_slice(new);
        }
        layer.key = Some(key);
        layer.epoch = self.epoch;
        Some(())
    }

    /// What `cell` draws. `None` if the atlas is full.
    fn quad(&mut self, cell: &Cell, bg: Rgb, px: f32) -> Option<CellQuad> {
        let fill = cell.bg != bg;
        if !fill && cell.is_blank() {
            return Some(CellQuad::zeroed());
        }
        let glyph = if cell.is_blank() {
            Glyph::default()
        } else if let Some(g) = self.ascii.get(cell.ch as usize).copied().flatten() {
            g
        } else {
            let g = self.atlas.glyph(&self.queue, &self.font, cell.ch, px)?;
            if let Some(slot) = self.ascii.get_mut(cell.ch as usize) {
                *slot = Some(g);
            }
            g
        };
        Some(CellQuad {
            glyph,
            fg: [cell.fg.r, cell.fg.g, cell.fg.b, 255],
            bg: [cell.bg.r, cell.bg.g, cell.bg.b, if fill { 255 } else { 0 }],
        })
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
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Slot>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &Slot::ATTRIBUTES,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<CellQuad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &CellQuad::ATTRIBUTES,
                }),
            ],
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
