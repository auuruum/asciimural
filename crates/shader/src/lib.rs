//! Shader wallpapers (`docs/shader-api.md`, ADR 0024): compiles the
//! author's `fn cell(c: Cell) -> Out` into a WGSL compute kernel and runs
//! it for every cell of a grid, on any wgpu device: a hardware GPU, or the
//! software adapter (lavapipe, WARP) that stands in for the CPU.
//!
//! - [`Program`]: a validated shader, ready for any device.
//! - [`Kernel`]: a program's pipeline on one device.
//! - [`Runner`]: one target's state (grid size, memory, frame count). It
//!   encodes the compute pass; the cells stay in a GPU buffer.
//! - [`Gpu`]: a device of its own that runs a program and reads the cells
//!   back into a [`Grid`], for the CPU renderer, `asciimural render`,
//!   previews and tests.
//! - [`SharedDevice`]: a [`Gpu`] opened on first use and reopened, a bounded
//!   number of times, after the driver lost it.

mod adapter;
mod compile;
mod gpus;
mod recover;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use asciimural_core::asc::{Param, ParamValue};
use asciimural_core::config::GpuPreference;
use asciimural_core::{Cell, Effects, Grid, InputState, Rgb, Wallpaper, effects};
use bytemuck::{Pod, Zeroable};

pub use adapter::{AdapterChoice, AdapterId, OpenError, has_compute, install_hint};
pub use compile::CompileError;
pub use gpus::{GpuRequest, Kinds, Offer, explain, find_gpu, gpu_names};
/// The graphics API and class in [`AdapterId`], for crates without wgpu.
pub use wgpu::{Backend as GpuBackend, DeviceType as GpuClass};

pub use recover::{Compute, DrawError, Opened, Retry, SharedDevice};

/// Seconds `dt` is capped to, so a paused screen doesn't jump.
pub const MAX_DT: f32 = 0.1;
/// An unused click: so old it shows nothing.
pub const NO_CLICK_AGE: f32 = 1e9;
/// Bytes per cell in the output buffer: code point, packed fg, packed bg.
pub const CELL_BYTES: u64 = 12;

/// A compiled shader wallpaper. Cheap to clone; device independent.
#[derive(Clone, Debug)]
pub struct Program {
    id: u64,
    wgsl: Arc<str>,
    name: String,
    /// The shader keeps four numbers per cell between frames.
    pub memory: bool,
    /// The header asks for the mouse.
    pub mouse: bool,
    pub params: Vec<Param>,
    /// Characters it can draw besides printable ASCII, sorted.
    pub extra_chars: Vec<char>,
}

impl Program {
    /// Generates and validates the shader of a `kind = "shader"` wallpaper.
    pub fn compile(wallpaper: &Wallpaper) -> Result<Program, CompileError> {
        let Some(shader) = wallpaper.shader() else {
            return Err(CompileError {
                line: None,
                column: None,
                message: "not a shader wallpaper".into(),
            });
        };
        let module = compile::generate(wallpaper, shader)?;
        compile::validate(&module, shader)?;
        let mut h = DefaultHasher::new();
        module.wgsl.hash(&mut h);
        Ok(Program {
            id: h.finish(),
            wgsl: module.wgsl.into(),
            name: wallpaper.meta.name.clone(),
            memory: shader.memory,
            mouse: wallpaper
                .meta
                .input
                .contains(&asciimural_core::asc::Input::Mouse),
            params: shader.params.clone(),
            extra_chars: shader.extra_chars(),
        })
    }

    /// Identifies the generated module: equal ids, equal kernels.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The whole generated WGSL module, for debugging.
    pub fn wgsl(&self) -> &str {
        &self.wgsl
    }
}

/// A click, in fractional cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Click {
    pub col: f32,
    pub row: f32,
    /// Seconds since the press; [`NO_CLICK_AGE`] for an unused slot.
    pub age: f32,
    /// 0 left, 1 right, 2 middle.
    pub button: u32,
}

impl Default for Click {
    fn default() -> Self {
        Click {
            col: 0.0,
            row: 0.0,
            age: NO_CLICK_AGE,
            button: 0,
        }
    }
}

/// The mouse as the shader sees it, in fractional cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    pub col: f32,
    pub row: f32,
    /// 0..1, fading like the built-in effects' pointer.
    pub presence: f32,
    /// Newest first.
    pub clicks: [Click; 4],
}

impl Default for Mouse {
    fn default() -> Self {
        Mouse {
            col: -1e4,
            row: -1e4,
            presence: 0.0,
            clicks: [Click::default(); 4],
        }
    }
}

/// Everything one frame depends on besides the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Input<'a> {
    /// Identifies one run of the wallpaper on one screen. A different value
    /// starts memory and the frame count over, even if earlier frames of
    /// the new run were never drawn.
    pub scene: u64,
    /// Seconds since the wallpaper started on this screen.
    pub time: f64,
    pub seed: u32,
    pub mouse: Mouse,
    /// One value per param, in header order.
    pub params: &'a [ParamValue],
}

/// The size of the grid the shader covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSize {
    pub cols: u32,
    pub rows: u32,
    /// Cell width / cell height.
    pub aspect: f32,
}

impl GridSize {
    pub fn cells(&self) -> u64 {
        u64::from(self.cols) * u64::from(self.rows)
    }
}

/// What happens to the cells after `cell`, the same steps the daemon takes
/// for every other kind: the screen's color settings, then the mouse
/// effects.
#[derive(Clone, Debug, PartialEq)]
pub struct Finish {
    /// `color = "#..."`: every character in this color.
    pub fg: Option<Rgb>,
    /// `background = "#..."`: cells with the first background get the second.
    pub bg: Option<(Rgb, Rgb)>,
    pub effects: Effects,
    pub input: InputState,
    /// Seconds, for the dust pattern.
    pub time: f64,
    /// Color of the dust the glow draws in empty cells.
    pub dust: Rgb,
}

impl Finish {
    /// Nothing to do: no color settings, no effects.
    pub fn none() -> Finish {
        Finish {
            fg: None,
            bg: None,
            effects: Effects::NONE,
            input: InputState::default(),
            time: 0.0,
            dust: Rgb::WHITE,
        }
    }
}

/// Everything needed to draw one shader frame on a screen.
#[derive(Clone, Debug)]
pub struct ShaderFrame<'a> {
    pub program: &'a Program,
    pub size: GridSize,
    pub input: Input<'a>,
    pub finish: &'a Finish,
}

impl ShaderFrame<'_> {
    /// Applies [`Finish`] to the cells `cell` produced, on the CPU.
    pub fn finish_on_cpu(&self, grid: &Grid, out: &mut Grid) {
        let f = self.finish;
        out.resize(grid.cols(), grid.rows(), Cell::blank(f.dust, Rgb::BLACK));
        out.cells_mut().copy_from_slice(grid.cells());
        if f.fg.is_some() || f.bg.is_some() {
            for cell in out.cells_mut() {
                if let Some(fg) = f.fg {
                    cell.fg = fg;
                }
                if let Some((from, to)) = f.bg
                    && cell.bg == from
                {
                    cell.bg = to;
                }
            }
        }
        if f.effects.visible(&f.input) {
            let src = out.clone();
            effects::apply(
                f.effects,
                &src,
                out,
                &f.input,
                self.size.aspect,
                f.time,
                f.dust,
            );
        }
    }
}

/// A program's compute pipeline on one device.
pub struct Kernel {
    /// The [`Kernels`] it was built for, which stands for its device: wgpu
    /// compares devices by an id that two instances can both have.
    device: u64,
    program: u64,
    memory: bool,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl Kernel {
    /// Builds the pipeline. Errors are caught here, so a bad shader never
    /// becomes an uncaptured device error.
    fn new(device: &wgpu::Device, owner: u64, program: &Program) -> Result<Kernel, String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&program.name),
            source: wgpu::ShaderSource::Wgsl(program.wgsl.as_ref().into()),
        });
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let mut entries = vec![
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(compile::UNIFORM_BYTES as u64),
                },
                count: None,
            },
            storage(1, false),
        ];
        if program.memory {
            entries.push(storage(2, true));
            entries.push(storage(3, false));
        }
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shader wallpaper"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shader wallpaper"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(&program.name),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("am_main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(format!("the GPU rejected the shader: {e}"));
        }
        Ok(Kernel {
            device: owner,
            program: program.id,
            memory: program.memory,
            pipeline,
            layout,
        })
    }

    pub fn program(&self) -> u64 {
        self.program
    }
}

/// One device's kernels by program, most recently used first. Wallpapers
/// come and go; a few stay compiled.
pub struct Kernels {
    /// Unique in this process.
    device: u64,
    recent: Vec<Arc<Kernel>>,
}

impl Default for Kernels {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Kernels {
            device: NEXT.fetch_add(1, Ordering::Relaxed),
            recent: Vec::new(),
        }
    }
}

impl Kernels {
    const KEEP: usize = 8;

    pub fn get(&mut self, device: &wgpu::Device, program: &Program) -> Result<Arc<Kernel>, String> {
        if let Some(i) = self.recent.iter().position(|k| k.program == program.id) {
            let k = self.recent.remove(i);
            self.recent.insert(0, k.clone());
            return Ok(k);
        }
        let k = Arc::new(Kernel::new(device, self.device, program)?);
        self.recent.insert(0, k.clone());
        self.recent.truncate(Self::KEEP);
        Ok(k)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    size: [u32; 2],
    aspect: f32,
    time: f32,
    dt: f32,
    frame: u32,
    seed: u32,
    presence: f32,
    mouse: [f32; 4],
    clicks: [[f32; 4]; 4],
    params: [[f32; 4]; asciimural_core::asc::MAX_PARAMS],
}

const _: () = assert!(std::mem::size_of::<Uniforms>() == compile::UNIFORM_BYTES);

fn pack_params(values: &[ParamValue]) -> [[f32; 4]; asciimural_core::asc::MAX_PARAMS] {
    let mut out = [[0.0; 4]; asciimural_core::asc::MAX_PARAMS];
    for (slot, v) in out.iter_mut().zip(values) {
        *slot = match v {
            ParamValue::Number(n) => [*n, 0.0, 0.0, 0.0],
            ParamValue::Color(c) => [
                f32::from(c.r) / 255.0,
                f32::from(c.g) / 255.0,
                f32::from(c.b) / 255.0,
                0.0,
            ],
            ParamValue::Toggle(b) => [f32::from(u8::from(*b)), 0.0, 0.0, 0.0],
            ParamValue::Choice(i) => [*i as f32, 0.0, 0.0, 0.0],
        };
    }
    out
}

struct State {
    /// Buffers work only on the device that made them.
    device: u64,
    program: u64,
    size: GridSize,
    uniforms: wgpu::Buffer,
    cells: wgpu::Buffer,
    /// Bind groups for even and odd frames (memory ping-pong).
    groups: Vec<wgpu::BindGroup>,
    memory: Vec<wgpu::Buffer>,
}

/// One target's shader state: buffers for its grid, memory, the frame
/// counter and the time of the previous frame.
#[derive(Default)]
pub struct Runner {
    state: Option<State>,
    frame: u32,
    last_time: Option<f64>,
    scene: Option<u64>,
    /// The frame count a run starts at.
    first_frame: u32,
}

impl Runner {
    pub fn new() -> Runner {
        Runner::default()
    }

    /// A runner whose runs start at frame `frame` rather than 0: a still
    /// of a shader without memory at a later time, as playback reaches it.
    pub fn starting_at(frame: u32) -> Runner {
        Runner {
            frame,
            first_frame: frame,
            ..Runner::default()
        }
    }

    /// Starts over: memory cleared, frame 0 (or the starting frame).
    pub fn reset(&mut self) {
        self.state = None;
        self.frame = self.first_frame;
        self.last_time = None;
        self.scene = None;
    }

    /// Whether the next [`Runner::encode`] of `kernel` continues the
    /// current run rather than starting over.
    pub fn continues(&self, kernel: &Kernel, size: GridSize, input: &Input<'_>) -> bool {
        self.scene == Some(input.scene)
            && self.state.as_ref().is_some_and(|s| {
                s.program == kernel.program && s.size == size && s.device == kernel.device
            })
    }

    /// Frames run since the last reset.
    pub fn frame(&self) -> u32 {
        self.frame
    }

    /// The buffer the last [`Runner::encode`] wrote: [`CELL_BYTES`] per
    /// cell, row by row.
    pub fn cells(&self) -> Option<&wgpu::Buffer> {
        self.state.as_ref().map(|s| &s.cells)
    }

    /// Bytes this runner holds on the device.
    pub fn memory_bytes(&self) -> u64 {
        self.state.as_ref().map_or(0, |s| {
            s.uniforms.size() + s.cells.size() + s.memory.iter().map(|b| b.size()).sum::<u64>()
        })
    }

    /// Records one frame's compute pass. `extra_usage` is added to the
    /// cell buffer's usage (for example `COPY_SRC` to read it back).
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kernel: &Kernel,
        encoder: &mut wgpu::CommandEncoder,
        size: GridSize,
        input: &Input<'_>,
        extra_usage: wgpu::BufferUsages,
        timestamps: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) -> Result<&wgpu::Buffer, String> {
        if size.cols == 0 || size.rows == 0 {
            return Err("the grid is empty".into());
        }
        let bytes = size.cells() * CELL_BYTES;
        let limit = device.limits().max_storage_buffer_binding_size;
        let memory_bytes = size.cells() * 16;
        if bytes > limit || (kernel.memory && memory_bytes > limit) {
            return Err(format!(
                "a {} × {} grid is larger than this GPU's storage buffer limit",
                size.cols, size.rows
            ));
        }
        // A new scene starts over even if a save generated the same kernel
        // (e.g. only the parameter defaults changed).
        let fits = self.continues(kernel, size, input)
            && self
                .state
                .as_ref()
                .is_some_and(|s| s.cells.usage().contains(extra_usage));
        if !fits {
            self.reset();
            self.state = Some(State::new(device, kernel, size, extra_usage));
            self.scene = Some(input.scene);
        }
        let state = self.state.as_ref().expect("just made");
        let dt = self.last_time.map_or(0.0, |last| {
            ((input.time - last).max(0.0) as f32).min(MAX_DT)
        });
        self.last_time = Some(input.time);
        let m = &input.mouse;
        let mut clicks = [[0.0; 4]; 4];
        for (slot, c) in clicks.iter_mut().zip(&m.clicks) {
            *slot = [c.col, c.row, c.age, c.button as f32];
        }
        let uniforms = Uniforms {
            size: [size.cols, size.rows],
            aspect: size.aspect,
            time: input.time as f32,
            dt,
            frame: self.frame,
            seed: input.seed,
            presence: m.presence,
            mouse: [m.col, m.row, 0.0, 0.0],
            clicks,
            params: pack_params(input.params),
        };
        queue.write_buffer(&state.uniforms, 0, bytemuck::bytes_of(&uniforms));
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("shader wallpaper"),
                timestamp_writes: timestamps,
            });
            pass.set_pipeline(&kernel.pipeline);
            let group = &state.groups[(self.frame % state.groups.len() as u32) as usize];
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(size.cols.div_ceil(8), size.rows.div_ceil(8), 1);
        }
        self.frame = self.frame.wrapping_add(1);
        Ok(&state.cells)
    }
}

impl State {
    fn new(
        device: &wgpu::Device,
        kernel: &Kernel,
        size: GridSize,
        extra_usage: wgpu::BufferUsages,
    ) -> State {
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shader uniforms"),
            size: compile::UNIFORM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cells = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shader cells"),
            size: size.cells() * CELL_BYTES,
            usage: wgpu::BufferUsages::STORAGE | extra_usage,
            mapped_at_creation: false,
        });
        let memory: Vec<wgpu::Buffer> = if kernel.memory {
            (0..2)
                .map(|_| {
                    // New buffers are zeroed: the first frame reads 0.
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("shader memory"),
                        size: size.cells() * 16,
                        usage: wgpu::BufferUsages::STORAGE,
                        mapped_at_creation: false,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let group = |prev: Option<&wgpu::Buffer>, next: Option<&wgpu::Buffer>| {
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cells.as_entire_binding(),
                },
            ];
            if let (Some(p), Some(n)) = (prev, next) {
                entries.push(wgpu::BindGroupEntry {
                    binding: 2,
                    resource: p.as_entire_binding(),
                });
                entries.push(wgpu::BindGroupEntry {
                    binding: 3,
                    resource: n.as_entire_binding(),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shader wallpaper"),
                layout: &kernel.layout,
                entries: &entries,
            })
        };
        let groups = if kernel.memory {
            // Even frames read buffer 0 and write 1; odd frames the reverse.
            vec![
                group(Some(&memory[0]), Some(&memory[1])),
                group(Some(&memory[1]), Some(&memory[0])),
            ]
        } else {
            vec![group(None, None)]
        };
        State {
            device: kernel.device,
            program: kernel.program,
            size,
            uniforms,
            cells,
            groups,
            memory,
        }
    }
}

/// Decodes the output buffer's bytes into cells.
pub fn decode_cells(bytes: &[u8], size: GridSize) -> Grid {
    let black = Cell::blank(Rgb::BLACK, Rgb::BLACK);
    let mut grid = Grid::new(size.cols as usize, size.rows as usize, black);
    let words: &[u32] = bytemuck::cast_slice(bytes);
    for (cell, w) in grid.cells_mut().iter_mut().zip(words.as_chunks::<3>().0) {
        let unpack = |v: u32| Rgb::new(v as u8, (v >> 8) as u8, (v >> 16) as u8);
        *cell = Cell {
            ch: char::from_u32(w[0]).unwrap_or('?'),
            fg: unpack(w[1]),
            bg: unpack(w[2]),
        };
    }
    grid
}

/// A wgpu device of our own that runs shaders and reads the cells back.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    kernels: Kernels,
    timestamps: bool,
    readback: Option<wgpu::Buffer>,
    /// The first device error no scope caught. The device is done for then.
    failure: Arc<Mutex<Option<String>>>,
}

/// The GPU time of one frame, when the device can measure it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// Wall time from submit until the cells were read back.
    pub wall: Duration,
    /// Time the GPU spent in the compute pass, if it has timestamps.
    pub gpu: Option<Duration>,
}

impl Gpu {
    /// Opens a device on the adapter `choice` asks for, on any GPU.
    pub fn open(choice: AdapterChoice) -> Result<Gpu, OpenError> {
        Self::open_preferred(choice, &GpuPreference::Auto)
    }

    /// Opens a device on the adapter `choice` asks for. If that is hardware,
    /// `gpu` says which; no other GPU replaces it.
    pub fn open_preferred(choice: AdapterChoice, gpu: &GpuPreference) -> Result<Gpu, OpenError> {
        let open = |choice| Self::open_preferred(choice, gpu);
        if choice == AdapterChoice::Any {
            // Merely enumerating a GPU doesn't mean it can open a device.
            return open(AdapterChoice::Hardware).or_else(|hardware| {
                open(AdapterChoice::Software).map_err(|software| match hardware {
                    OpenError::NoHardware => software,
                    _ => OpenError::Device(format!("{hardware}; fallback failed: {software}")),
                })
            });
        }
        let mut errors = Vec::new();
        for adapter in adapter::candidates(choice, gpu)? {
            match Self::on(&adapter) {
                Ok(gpu) => return Ok(gpu),
                Err(e) => errors.push(e),
            }
        }
        Err(OpenError::Device(errors.join("; ")))
    }

    fn on(adapter: &wgpu::Adapter) -> Result<Gpu, String> {
        let info = adapter.get_info();
        // The software adapter is measured by CPU time instead.
        let timestamps = info.device_type != wgpu::DeviceType::Cpu
            && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("asciimural shaders"),
            required_features: if timestamps {
                wgpu::Features::TIMESTAMP_QUERY
            } else {
                wgpu::Features::empty()
            },
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(limits),
            ..Default::default()
        }))
        .map_err(|e| format!("{}: {e}", adapter::describe(&info)))?;
        // wgpu panics on errors nobody handles; a wallpaper must not end
        // the daemon.
        let failure = Arc::new(Mutex::new(None));
        let fail = {
            let failure = Arc::clone(&failure);
            Arc::new(move |error: String| {
                failure
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert(error);
            })
        };
        let report = fail.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| report(e.to_string())));
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                fail(format!("device lost: {message}"));
            }
        });
        Ok(Gpu {
            device,
            queue,
            info,
            kernels: Kernels::default(),
            timestamps,
            readback: None,
            failure,
        })
    }

    /// Why the device is unusable from now on, if it is: the driver lost it
    /// or reported an error that no frame caused.
    pub fn check(&self) -> Result<(), String> {
        let failure = self.failure.lock().unwrap_or_else(PoisonError::into_inner);
        match &*failure {
            Some(error) => Err(format!("{} failed: {error}", self.describe())),
            None => Ok(()),
        }
    }

    /// The adapter that runs the shaders: "Name (Backend, class)".
    pub fn describe(&self) -> String {
        adapter::describe(&self.info)
    }

    pub fn info(&self) -> &wgpu::AdapterInfo {
        &self.info
    }

    /// Whether this is a software adapter (the CPU).
    pub fn is_software(&self) -> bool {
        self.info.device_type == wgpu::DeviceType::Cpu
    }

    /// Runs one frame and reads the grid back.
    pub fn run(
        &mut self,
        runner: &mut Runner,
        program: &Program,
        size: GridSize,
        input: &Input<'_>,
    ) -> Result<Grid, String> {
        self.run_timed(runner, program, size, input)
            .map(|(grid, _)| grid)
    }

    /// Runs one frame and finishes it ([`ShaderFrame::finish_on_cpu`]):
    /// the grid the CPU renderer draws.
    pub fn draw(&mut self, runner: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
        let cells = self.run(runner, frame.program, frame.size, &frame.input)?;
        let mut out = Grid::new(0, 0, Cell::blank(Rgb::BLACK, Rgb::BLACK));
        frame.finish_on_cpu(&cells, &mut out);
        Ok(out)
    }

    /// Like [`Gpu::run`], and says how long it took.
    pub fn run_timed(
        &mut self,
        runner: &mut Runner,
        program: &Program,
        size: GridSize,
        input: &Input<'_>,
    ) -> Result<(Grid, Timing), String> {
        self.check()?;
        let result = self.submit(runner, program, size, input);
        // A failed device explains any error that followed from it.
        self.check()?;
        result
    }

    fn submit(
        &mut self,
        runner: &mut Runner,
        program: &Program,
        size: GridSize,
        input: &Input<'_>,
    ) -> Result<(Grid, Timing), String> {
        let kernel = self.kernels.get(&self.device, program)?;
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let queries = self.timestamps.then(|| {
            let set = self.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("shader timing"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            });
            let buffer = |usage| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shader timing"),
                    size: 16,
                    usage,
                    mapped_at_creation: false,
                })
            };
            (
                set,
                buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
                buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            )
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let writes = queries
            .as_ref()
            .map(|(set, ..)| wgpu::ComputePassTimestampWrites {
                query_set: set,
                beginning_of_pass_write_index: Some(0),
                end_of_pass_write_index: Some(1),
            });
        let cells = runner.encode(
            &self.device,
            &self.queue,
            &kernel,
            &mut encoder,
            size,
            input,
            wgpu::BufferUsages::COPY_SRC,
            writes,
        )?;
        let bytes = cells.size();
        if self.readback.as_ref().is_none_or(|b| b.size() != bytes) {
            self.readback = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shader readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let readback = self.readback.as_ref().expect("just made");
        encoder.copy_buffer_to_buffer(cells, 0, readback, 0, Some(bytes));
        if let Some((set, resolve, download)) = &queries {
            encoder.resolve_query_set(set, 0..2, resolve, 0);
            encoder.copy_buffer_to_buffer(resolve, 0, download, 0, Some(16));
        }
        let started = std::time::Instant::now();
        self.queue.submit([encoder.finish()]);
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(e.to_string());
        }
        let bytes = self.map(readback)?;
        let wall = started.elapsed();
        let grid = decode_cells(&bytes, size);
        let gpu = match &queries {
            Some((_, _, download)) => {
                let t = self.map(download)?;
                let ticks: &[u64] = bytemuck::cast_slice(&t);
                let ns = f64::from(self.queue.get_timestamp_period());
                let d = ticks[1].saturating_sub(ticks[0]) as f64 * ns;
                Some(Duration::from_nanos(d as u64))
            }
            None => None,
        };
        Ok((grid, Timing { wall, gpu }))
    }

    /// Maps `buffer`, copies its bytes out and unmaps it. The buffer is
    /// unmapped on every exit where its mapping is pending or active, so a
    /// timeout doesn't leave it unusable for the next run.
    fn map(&self, buffer: &wgpu::Buffer) -> Result<Vec<u8>, String> {
        let (send, receive) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = send.send(r);
        });
        let waited = self
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(10)),
            })
            .map_err(|e| format!("the shader took too long: {e}"))
            .and_then(|_| {
                receive
                    .recv_timeout(Duration::from_secs(1))
                    .map_err(|e| format!("the shader took too long: {e}"))
            });
        let mapped = match waited {
            // Still pending: unmapping aborts the request.
            Err(e) => {
                buffer.unmap();
                return Err(e);
            }
            // The map failed and left the buffer idle; there is nothing to
            // unmap.
            Ok(Err(e)) => return Err(e.to_string()),
            Ok(Ok(())) => buffer
                .get_mapped_range(..)
                .map(|range| range.to_vec())
                .map_err(|e| e.to_string()),
        };
        buffer.unmap();
        mapped
    }
}

#[cfg(test)]
mod tests;
