//! Shader wallpapers on the GPU: the shader's compute pass writes cells,
//! a finishing pass turns them into the grid renderer's instances (color
//! settings, mouse effects, glyphs), and the usual render pass draws them.
//! Nothing goes back to the CPU.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use asciimural_core::effects::RIPPLE_LIFETIME;
use asciimural_core::{Placement, Rgb};
use asciimural_shader::{Kernels, Runner, ShaderFrame};
use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};

use super::{Atlas, CellQuad, Glyph, MAX_COORD, Renderer, Slot};

/// How often a device without timestamps waits for a shader frame to time
/// it: as often as the budget guard checks.
const WALL_TIMING_EVERY: Duration = Duration::from_secs(1);
/// Longest wait for a timed frame; a slower one goes unmeasured.
const WALL_TIMING_WAIT: Duration = Duration::from_secs(2);

/// Most ripples the GPU effects draw at once: as many as the tracker keeps.
const MAX_RINGS: usize = asciimural_core::input::MAX_RIPPLES;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Fx {
    cols: u32,
    rows: u32,
    flags: u32,
    seed: u32,
    aspect: f32,
    radius: f32,
    lens_radius: f32,
    band: f32,
    pointer: [f32; 4],
    dust: u32,
    fixed_fg: u32,
    bg_from: u32,
    bg_to: u32,
    background: u32,
    rings: u32,
    extra: u32,
    _pad: u32,
    ring: [[f32; 4]; MAX_RINGS],
}

fn pack(c: Rgb) -> u32 {
    u32::from(c.r) | u32::from(c.g) << 8 | u32::from(c.b) << 16
}

/// The finishing pass's WGSL with the density table of the CPU effects.
fn finish_wgsl() -> String {
    let (table, last) = asciimural_core::effects::density_table();
    let list: Vec<String> = table.iter().map(|v| format!("{v}u")).collect();
    format!(
        "const DENSITY_INDEX = array<u32, 128>({});\nconst DENSITY_LAST: f32 = {last:.1};\n{}",
        list.join(", "),
        include_str!("cells.wgsl")
    )
}

/// The device-wide parts: the finishing pipeline and compiled shaders.
pub(super) struct Shaders {
    pipeline: wgpu::ComputePipeline,
    kernels: Kernels,
}

impl Shaders {
    pub fn new(device: &wgpu::Device) -> Shaders {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("finish shader cells"),
            source: wgpu::ShaderSource::Wgsl(finish_wgsl().into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("finish shader cells"),
            layout: None,
            module: &module,
            entry_point: Some("finish"),
            compilation_options: Default::default(),
            cache: None,
        });
        Shaders {
            pipeline,
            kernels: Kernels::default(),
        }
    }
}

/// Why a shader frame wasn't drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderError {
    /// This GPU can't run this shader; other wallpapers still can.
    Shader(String),
    /// This GPU has no compute shaders, so it can't run any shader
    /// wallpaper; it still draws the others.
    Compute(String),
    /// The device or surface failed.
    Gpu(String),
}

impl std::fmt::Display for ShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShaderError::Shader(e) | ShaderError::Compute(e) | ShaderError::Gpu(e) => {
                f.write_str(e)
            }
        }
    }
}

impl From<String> for ShaderError {
    fn from(e: String) -> Self {
        ShaderError::Gpu(e)
    }
}

/// One surface's shader state, kept between frames.
#[derive(Default)]
pub struct ShaderLayer {
    runner: Runner,
    buffers: Option<Buffers>,
    timer: Option<Timer>,
    gpu_time: Option<Duration>,
    /// When a frame was last timed by waiting for it (no timestamps).
    wall_timed: Option<Instant>,
}

impl ShaderLayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Memory and frame count start over; timing from the old scene is
    /// dropped.
    pub fn reset(&mut self) {
        self.runner.reset();
        self.buffers = None;
        self.forget_timing();
    }

    /// GPU time (cell and finishing passes) of a frame whose timestamps
    /// came back since the last call, when the device has timestamps. Each
    /// sample is returned once.
    pub fn take_gpu_time(&mut self) -> Option<Duration> {
        self.gpu_time.take()
    }

    /// Drops samples and readbacks in flight, so a new scene's first
    /// sample is its own. Dropping the timer aborts its pending map.
    fn forget_timing(&mut self) {
        self.timer = None;
        self.gpu_time = None;
        self.wall_timed = None;
    }

    /// Bytes of video memory this layer holds.
    pub fn memory_bytes(&self) -> u64 {
        self.runner.memory_bytes()
            + self.buffers.as_ref().map_or(0, |b| {
                b.slots.size() + b.quads.size() + b.glyphs.size() + b.fx.size()
            })
    }
}

#[derive(Clone, PartialEq)]
struct Key {
    placement: Placement,
    epoch: u64,
    cells: u64,
    extra: Vec<char>,
}

struct Buffers {
    key: Key,
    slots: wgpu::Buffer,
    quads: wgpu::Buffer,
    glyphs: wgpu::Buffer,
    fx: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// The cell buffer `group` reads.
    source: wgpu::Buffer,
    extra: u32,
}

/// Timestamps around the two compute passes, read back without waiting.
struct Timer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    download: wgpu::Buffer,
    /// A readback is in flight; its result arrives here.
    pending: Option<mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

impl Renderer {
    /// Draws a shader wallpaper's frame: runs `cell` for every cell, the
    /// finishing pass, then the glyph quads. The grid covers the target
    /// (`Placement::covering`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_shader(
        &mut self,
        layer: &mut ShaderLayer,
        frame: &ShaderFrame<'_>,
        p: &Placement,
        background: Rgb,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        (w, h): (u32, u32),
    ) -> Result<(), ShaderError> {
        self.check()?;
        if !self.compute {
            return Err(ShaderError::Compute(
                "this GPU can't run compute shaders, which shader wallpapers need".into(),
            ));
        }
        if w > MAX_COORD || h > MAX_COORD {
            return Err(ShaderError::Gpu(format!(
                "{w} × {h} exceeds the GPU renderer's size limit"
            )));
        }
        let size = frame.size;
        if (size.cols as usize, size.rows as usize) != (p.cols, p.rows) {
            return Err(ShaderError::Gpu(
                "the shader grid doesn't match its placement".into(),
            ));
        }
        if self.shaders.is_none() {
            self.shaders = Some(Shaders::new(&self.device));
        }
        let kernel = self
            .shaders
            .as_mut()
            .expect("just made")
            .kernels
            .get(&self.device, frame.program)
            .map_err(ShaderError::Shader)?;
        // The finishing quads are the largest buffer; a grid too big for
        // them is this wallpaper's problem, not the device's.
        let quad_bytes = size.cells() * std::mem::size_of::<CellQuad>() as u64;
        if quad_bytes > self.device.limits().max_storage_buffer_binding_size {
            return Err(ShaderError::Shader(format!(
                "a {} × {} grid is larger than this GPU's storage buffer limit",
                size.cols, size.rows
            )));
        }
        if !layer.runner.continues(&kernel, size, &frame.input) {
            layer.forget_timing();
        }
        self.read_timer(layer);

        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.make_timer(layer);
        let writes = layer
            .timer
            .as_ref()
            .filter(|t| t.pending.is_none())
            .map(|t| wgpu::ComputePassTimestampWrites {
                query_set: &t.set,
                beginning_of_pass_write_index: Some(0),
                end_of_pass_write_index: None,
            });
        let cells = layer
            .runner
            .encode(
                &self.device,
                &self.queue,
                &kernel,
                &mut encoder,
                size,
                &frame.input,
                wgpu::BufferUsages::empty(),
                writes,
            )
            .map_err(ShaderError::Shader)?
            .clone();

        let key = Key {
            placement: *p,
            epoch: self.epoch,
            cells: size.cells(),
            extra: frame.program.extra_chars.clone(),
        };
        let stale = layer
            .buffers
            .as_ref()
            .is_none_or(|b| b.key != key || b.source != cells);
        if stale {
            layer.buffers = Some(
                self.shader_buffers(key, &cells)
                    .map_err(ShaderError::Shader)?,
            );
        }
        let buffers = layer.buffers.as_ref().expect("just made");
        self.queue.write_buffer(
            &buffers.fx,
            0,
            bytes_of(&fx(frame, background, buffers.extra)),
        );
        {
            let mut pass =
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("finish shader cells"),
                    timestamp_writes: layer.timer.as_ref().filter(|t| t.pending.is_none()).map(
                        |t| wgpu::ComputePassTimestampWrites {
                            query_set: &t.set,
                            beginning_of_pass_write_index: None,
                            end_of_pass_write_index: Some(1),
                        },
                    ),
                });
            let shaders = self.shaders.as_ref().expect("made above");
            pass.set_pipeline(&shaders.pipeline);
            pass.set_bind_group(0, &buffers.group, &[]);
            pass.dispatch_workgroups(size.cols.div_ceil(8), size.rows.div_ceil(8), 1);
        }
        let quads = size.cells();
        self.encode_grid(
            &mut encoder,
            view,
            format,
            (w, h),
            background,
            Some((
                buffers.slots.slice(..),
                buffers.quads.slice(..),
                quads as u32,
            )),
        );
        let timing = layer.timer.as_ref().filter(|t| t.pending.is_none());
        if let Some(t) = timing {
            encoder.resolve_query_set(&t.set, 0..2, &t.resolve, 0);
            encoder.copy_buffer_to_buffer(&t.resolve, 0, &t.download, 0, Some(16));
        }
        self.check()?;
        let commands = encoder.finish();
        // Without timestamps, the guard still needs a GPU time: about once
        // a second, finish earlier frames, then time this one from submit
        // to done. It includes the glyph pass, so it errs on the slow side.
        let wall = self.wall_timing
            && layer
                .wall_timed
                .is_none_or(|at| at.elapsed() >= WALL_TIMING_EVERY);
        let wait = |index| wgpu::PollType::Wait {
            submission_index: index,
            timeout: Some(WALL_TIMING_WAIT),
        };
        let drained = wall && self.device.poll(wait(None)).is_ok();
        let started = Instant::now();
        let index = self.queue.submit([commands]);
        if wall {
            if drained && self.device.poll(wait(Some(index))).is_ok() {
                layer.gpu_time = Some(started.elapsed());
            }
            layer.wall_timed = Some(Instant::now());
        }
        if let Some(t) = layer.timer.as_mut().filter(|t| t.pending.is_none()) {
            let (send, receive) = mpsc::channel();
            t.download.map_async(wgpu::MapMode::Read, .., move |r| {
                let _ = send.send(r);
            });
            t.pending = Some(receive);
        }
        Ok(self.check()?)
    }

    /// Makes the layer's timer on first use, when the device has
    /// timestamps.
    fn make_timer(&self, layer: &mut ShaderLayer) {
        if self.timestamps && layer.timer.is_none() {
            let buffer = |usage| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shader frame timing"),
                    size: 16,
                    usage,
                    mapped_at_creation: false,
                })
            };
            layer.timer = Some(Timer {
                set: self.device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("shader frame timing"),
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                }),
                resolve: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
                download: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
                pending: None,
            });
        }
    }

    /// Picks up a finished timestamp readback, without waiting.
    fn read_timer(&self, layer: &mut ShaderLayer) {
        let Some(t) = layer.timer.as_mut() else {
            return;
        };
        let Some(receive) = &t.pending else {
            return;
        };
        let _ = self.device.poll(wgpu::PollType::Poll);
        match receive.try_recv() {
            Ok(Ok(())) => {
                if let Ok(view) = t.download.get_mapped_range(..) {
                    let ticks: &[u64] = cast_slice(&view);
                    let ns = f64::from(self.queue.get_timestamp_period())
                        * ticks[1].saturating_sub(ticks[0]) as f64;
                    layer.gpu_time = Some(Duration::from_nanos(ns as u64));
                }
                t.download.unmap();
                t.pending = None;
            }
            Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => t.pending = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    /// The shader's glyph table, or `None` if the atlas filled up.
    fn glyph_table(&mut self, p: &Placement, extra: &[char]) -> Option<Vec<[u32; 4]>> {
        let mut glyph = |ch: char| {
            let g = self.atlas.glyph(&self.queue, &self.font, ch, p.font_px)?;
            let g = bytemuck::cast::<Glyph, [u32; 3]>(g);
            Some([ch as u32, g[0], g[1], g[2]])
        };
        let mut table: Vec<[u32; 4]> = vec![[0; 4]; 128];
        for ch in '!'..='~' {
            table[ch as usize] = glyph(ch)?;
        }
        for &ch in extra {
            table.push(glyph(ch)?);
        }
        Some(table)
    }

    fn shader_buffers(&mut self, key: Key, cells: &wgpu::Buffer) -> Result<Buffers, String> {
        let p = key.placement;
        let n = key.cells as usize;
        let size = n as u64 * std::mem::size_of::<CellQuad>() as u64;
        // Glyphs: printable ASCII by code, then the extra characters. A full
        // atlas first starts over at the same size (old glyphs may be for
        // another font size or wallpaper), then grows; the whole table is
        // looked up again each time.
        let limit = self.device.limits().max_texture_dimension_2d.min(1 << 15);
        let mut repacked = false;
        let table = loop {
            if let Some(table) = self.glyph_table(&p, &key.extra) {
                break table;
            }
            let side = if repacked {
                if self.atlas.side >= limit {
                    return Err(format!("glyphs cannot fit a {limit} × {limit} GPU atlas"));
                }
                (self.atlas.side * 2).min(limit)
            } else {
                self.atlas.side
            };
            repacked = true;
            self.atlas = Atlas::new(&self.device, &self.bindings, &self.extent, side);
            self.ascii = [None; 128];
            self.epoch += 1;
        };
        let key = Key {
            epoch: self.epoch,
            ..key
        };
        let init = |label, usage, contents: &[u8]| {
            wgpu::util::DeviceExt::create_buffer_init(
                &self.device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                },
            )
        };
        let glyphs = init(
            "shader glyphs",
            wgpu::BufferUsages::STORAGE,
            cast_slice(&table),
        );
        let edge_x = |c: usize| (p.off_x + c as f32 * p.cell_w).round() as i16;
        let edge_y = |r: usize| (p.off_y + r as f32 * p.cell_h).round() as i16;
        let ascent = self.font.ascent(p.font_px);
        let mut slots = Vec::with_capacity(n);
        for r in 0..p.rows {
            let baseline = (p.off_y + r as f32 * p.cell_h + ascent).round() as i16;
            slots.extend((0..p.cols).map(|c| Slot {
                rect: [edge_x(c), edge_y(r), edge_x(c + 1), edge_y(r + 1)],
                baseline: [baseline, 0],
            }));
        }
        let slots = init(
            "shader slots",
            wgpu::BufferUsages::VERTEX,
            cast_slice(&slots),
        );
        let quads = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shader quads"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let fx = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shader effects"),
            size: std::mem::size_of::<Fx>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipeline = &self.shaders.as_ref().expect("made by draw_shader").pipeline;
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("finish shader cells"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: fx.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cells.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: glyphs.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: quads.as_entire_binding(),
                },
            ],
        });
        Ok(Buffers {
            extra: key.extra.len() as u32,
            key,
            slots,
            quads,
            glyphs,
            fx,
            group,
            source: cells.clone(),
        })
    }
}

/// The finishing pass's uniforms for this frame, computed like
/// `asciimural_core::effects::apply` does once per frame.
fn fx(frame: &ShaderFrame<'_>, background: Rgb, extra: u32) -> Fx {
    let f = frame.finish;
    let size = frame.size;
    let h = size.rows as f32;
    let radius = h * 0.14;
    let speed = h * 0.55;
    let visible = f.effects.visible(&f.input);
    let mut flags = 0;
    if visible {
        flags |= u32::from(f.effects.glow) | u32::from(f.effects.ripple) << 1;
        flags |= u32::from(f.effects.lens) << 2;
    }
    if f.fg.is_some() {
        flags |= 8;
    }
    if f.bg.is_some() {
        flags |= 16;
    }
    let mut ring = [[0.0; 4]; MAX_RINGS];
    let mut rings = 0;
    let alive: Vec<_> = f
        .input
        .ripples
        .iter()
        .filter(|r| r.age < RIPPLE_LIFETIME)
        .collect();
    // The tracker keeps at most `MAX_RINGS`; should more arrive, the
    // newest (last) ones are drawn.
    for r in &alive[alive.len().saturating_sub(MAX_RINGS)..] {
        ring[rings] = [
            r.col,
            r.row,
            r.age.max(0.0) * speed,
            1.0 - r.age / RIPPLE_LIFETIME,
        ];
        rings += 1;
    }
    let pointer = f
        .input
        .pointer
        .filter(|p| p.presence > 0.0)
        .map_or([0.0; 4], |p| [p.col, p.row, p.presence, 0.0]);
    let (bg_from, bg_to) = f.bg.unwrap_or((Rgb::BLACK, Rgb::BLACK));
    Fx {
        cols: size.cols,
        rows: size.rows,
        flags,
        seed: (f.time * 12.0).max(0.0) as u32,
        aspect: size.aspect,
        radius,
        lens_radius: radius * 1.4,
        band: (h * 0.05).max(0.5),
        pointer,
        dust: pack(f.dust),
        fixed_fg: pack(f.fg.unwrap_or(Rgb::BLACK)),
        bg_from: pack(bg_from),
        bg_to: pack(bg_to),
        background: pack(background),
        rings: rings as u32,
        extra,
        _pad: 0,
        ring,
    }
}
