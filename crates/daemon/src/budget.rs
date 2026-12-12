//! The cost check of `asciimural check`, `set` and `import`
//! (ADR 0024, ADR 0025): one frame of a wallpaper at 1920 × 1080 and 12 px,
//! at its own frame rate, against the budget.

use std::time::{Duration, Instant};

use asciimural_core::asc::Content;
use asciimural_core::{Placement, Wallpaper};
use asciimural_platform::process;
use asciimural_render_cpu::Font;
use asciimural_shader as shader;

use crate::cost::{GPU_BUDGET, SOFTWARE_BUDGET};

/// The screen the budget is defined for.
pub const SCREEN: (u32, u32) = (1920, 1080);
pub const CHARACTER_SIZE: f32 = 12.0;
/// CPU share a script may use: the same line as a heavy screen.
pub const SCRIPT_BUDGET: f64 = crate::cost::HEAVY_SHARE;

/// One measured cost.
#[derive(Clone, Debug, PartialEq)]
pub struct Measure {
    /// What ran it: the GPU's or adapter's name, or "wasm".
    pub on: String,
    /// GPU time per frame (hardware GPU) or CPU share of one core.
    pub value: f64,
    pub budget: f64,
}

impl Measure {
    pub fn ok(&self) -> bool {
        self.value <= self.budget
    }
}

/// The cost of one wallpaper.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cost {
    pub fps: f32,
    /// Columns and rows of the measured grid.
    pub grid: (usize, usize),
    /// Milliseconds of GPU time per frame on the hardware GPU.
    pub gpu_ms: Option<Measure>,
    /// Percent of one core on the software adapter.
    pub software_percent: Option<Measure>,
    /// Percent of one core for a script.
    pub script_percent: Option<Measure>,
    /// Why something could not be measured, for people.
    pub notes: Vec<String>,
}

impl Cost {
    /// Whether every measured number is within budget.
    pub fn ok(&self) -> bool {
        [&self.gpu_ms, &self.software_percent, &self.script_percent]
            .into_iter()
            .flatten()
            .all(Measure::ok)
    }

    /// What is over budget, for messages.
    pub fn over(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(m) = self.gpu_ms.as_ref().filter(|m| !m.ok()) {
            out.push(format!(
                "{:.2} ms of GPU time per frame on {} (budget {:.1} ms)",
                m.value, m.on, m.budget
            ));
        }
        for m in [&self.software_percent, &self.script_percent]
            .into_iter()
            .flatten()
            .filter(|m| !m.ok())
        {
            out.push(format!(
                "{:.1}% of a core on {} (budget {:.0}%)",
                m.value, m.on, m.budget
            ));
        }
        out
    }
}

/// Preflight for CLI selection and imports from the CLI or the app.
pub fn validate(wallpaper: &Wallpaper) -> Result<(), String> {
    if matches!(wallpaper.content, Content::Static(_) | Content::Frames(_)) {
        return Ok(());
    }
    let cost = measure(wallpaper, 60)?;
    if !cost.ok() {
        return Err(format!("over budget: {}", cost.over().join("; ")));
    }
    Ok(())
}

/// Measures `wallpaper` over `frames` frames. Static and frames
/// wallpapers cost nothing worth measuring.
pub fn measure(wallpaper: &Wallpaper, frames: u32) -> Result<Cost, String> {
    let metrics = Font::bundled().cell_metrics();
    let p = Placement::covering(CHARACTER_SIZE, SCREEN.0, SCREEN.1, metrics);
    let fps = wallpaper.fps().unwrap_or(0.0);
    let mut cost = Cost {
        fps,
        grid: (p.cols, p.rows),
        ..Cost::default()
    };
    let frames = frames.max(2);
    match &wallpaper.content {
        Content::Shader(_) => {
            let program = shader::Program::compile(wallpaper).map_err(|e| e.to_string())?;
            let size = shader::GridSize {
                cols: p.cols as u32,
                rows: p.rows as u32,
                aspect: p.cell_aspect(),
            };
            let params: Vec<_> = program
                .params
                .iter()
                .map(asciimural_core::asc::Param::default_value)
                .collect();
            match shader::Gpu::open(shader::AdapterChoice::Hardware) {
                Ok(mut gpu) => {
                    let (per_frame, _) = run(&mut gpu, &program, size, &params, frames, fps)?;
                    cost.gpu_ms = Some(Measure {
                        on: gpu.info().name.clone(),
                        value: per_frame.as_secs_f64() * 1000.0,
                        budget: GPU_BUDGET.as_secs_f64() * 1000.0,
                    });
                }
                Err(e) => cost.notes.push(format!("not measured on a GPU: {e}")),
            }
            match shader::Gpu::open(shader::AdapterChoice::Software) {
                Ok(mut gpu) => {
                    let (_, share) = run(&mut gpu, &program, size, &params, frames, fps)?;
                    cost.software_percent = Some(Measure {
                        on: gpu.info().name.clone(),
                        value: share * 100.0,
                        budget: SOFTWARE_BUDGET * 100.0,
                    });
                }
                Err(e) => cost.notes.push(format!("not measured on the CPU: {e}")),
            }
            if cost.gpu_ms.is_none() && cost.software_percent.is_none() {
                return Err(cost.notes.join("; "));
            }
        }
        Content::Script(s) => {
            let engine = asciimural_script::Engine::new().map_err(|e| e.to_string())?;
            let program = engine.compile(&s.wasm).map_err(|e| e.to_string())?;
            let mut instance = asciimural_script::Instance::start(
                &program,
                1,
                asciimural_script::Limits::default(),
            )
            .map_err(|e| e.to_string())?;
            instance
                .resize(p.cols, p.rows, p.cell_aspect())
                .map_err(|e| e.to_string())?;
            instance.frame(0.0).map_err(|e| e.to_string())?;
            let started = process::cpu_time();
            let wall = Instant::now();
            for i in 0..frames {
                instance
                    .frame(f64::from(i + 1) / step_rate(fps))
                    .map_err(|e| e.to_string())?;
            }
            let spent = spent(started).unwrap_or_else(|| wall.elapsed());
            cost.script_percent = Some(Measure {
                on: "WebAssembly".into(),
                value: spent.as_secs_f64() / f64::from(frames) * f64::from(fps) * 100.0,
                budget: SCRIPT_BUDGET * 100.0,
            });
        }
        Content::Static(_) | Content::Frames(_) => {}
    }
    Ok(cost)
}

/// Runs `frames` frames; returns GPU time per frame (timestamps, else the
/// wall time of a frame) and the share of one core at `fps`.
fn run(
    gpu: &mut shader::Gpu,
    program: &shader::Program,
    size: shader::GridSize,
    params: &[asciimural_core::asc::ParamValue],
    frames: u32,
    fps: f32,
) -> Result<(Duration, f64), String> {
    let mut runner = shader::Runner::new();
    let input = |i: u32| shader::Input {
        scene: 0,
        time: f64::from(i) / step_rate(fps),
        seed: 1,
        mouse: shader::Mouse::default(),
        params,
    };
    // Warm up: pipeline creation and first allocations.
    for i in 0..3 {
        gpu.run(&mut runner, program, size, &input(i))?;
    }
    let started = process::cpu_time();
    let wall = Instant::now();
    let mut gpu_time = Duration::ZERO;
    for i in 0..frames {
        let (_, t) = gpu.run_timed(&mut runner, program, size, &input(i + 3))?;
        gpu_time += t.gpu.unwrap_or(t.wall);
    }
    let cpu = spent(started).unwrap_or_else(|| wall.elapsed());
    Ok((
        gpu_time / frames,
        cpu.as_secs_f64() / f64::from(frames) * f64::from(fps),
    ))
}

/// Frames per second the measured frames are spaced at: the wallpaper's
/// own rate (the parser only accepts positive ones), so a slow wallpaper's
/// later frames are sampled too.
fn step_rate(fps: f32) -> f64 {
    if fps > 0.0 && fps.is_finite() {
        f64::from(fps)
    } else {
        1.0
    }
}

fn spent(before: Option<Duration>) -> Option<Duration> {
    Some(process::cpu_time()?.saturating_sub(before?))
}
