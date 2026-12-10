//! Benchmarks every hot path: `.asc` parsing, config, effects, the CPU and
//! GPU renderers, the script host, and whole frames (script + effects +
//! render) as the daemon draws them.
//!
//! ```sh
//! cargo run --release -p asciimural-bench            # everything
//! cargo run --release -p asciimural-bench -- gpu     # cases containing "gpu"
//! ```
//!
//! Each case runs until it has at least 0.4 s or 2000 samples, after a
//! warm-up, and prints median, p95, min and the share of a 60 fps frame.

use std::hint::black_box;
use std::time::{Duration, Instant};

use asciimural_core::effects::{self, Pointer, Ripple};
use asciimural_core::{
    Cell, Config, Content, Effects, Fit, Grid, InputState, Placement, Rgb, Wallpaper,
};
use asciimural_render_cpu::{
    Canvas, Font, PixelFormat, Renderer, Shown, Still, Target, render_still,
};
use asciimural_script::{Engine, Event, Instance, Limits, Program};

const RESOLUTIONS: [(&str, u32, u32); 3] = [
    ("1080p", 1920, 1080),
    ("1440p", 2560, 1440),
    ("4K", 3840, 2160),
];
const FRAME_60: f64 = 1000.0 / 60.0;

struct Bench {
    filter: Vec<String>,
}

impl Bench {
    fn wants(&self, name: &str) -> bool {
        self.filter.is_empty() || self.filter.iter().any(|f| name.contains(f.as_str()))
    }

    fn section(&self, title: &str) {
        println!("\n## {title}\n");
        println!(
            "{:<58} {:>10} {:>10} {:>10} {:>7} {:>6}",
            "case", "median", "p95", "min", "%60fps", "n"
        );
    }

    /// Times `f` once per sample.
    fn run(&self, name: &str, mut f: impl FnMut()) {
        self.run_with(name, 3, || {
            let t = Instant::now();
            f();
            t.elapsed()
        });
    }

    /// `f` returns its own duration, so it can exclude setup.
    fn run_with(&self, name: &str, warmup: usize, mut f: impl FnMut() -> Duration) {
        if !self.wants(name) {
            return;
        }
        for _ in 0..warmup {
            f();
        }
        let mut samples = Vec::new();
        let start = Instant::now();
        while (start.elapsed() < Duration::from_millis(400) || samples.len() < 10)
            && samples.len() < 2000
        {
            samples.push(f());
        }
        report(name, &mut samples);
    }

    /// One-shot timings (cold paths): `runs` fresh runs of `f`.
    fn cold(&self, name: &str, runs: usize, mut f: impl FnMut() -> Duration) {
        if !self.wants(name) {
            return;
        }
        let mut samples: Vec<Duration> = (0..runs).map(|_| f()).collect();
        report(name, &mut samples);
    }
}

fn report(name: &str, samples: &mut [Duration]) {
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let median = ms(samples[samples.len() / 2]);
    let p95 = ms(samples[(samples.len() * 95 / 100).min(samples.len() - 1)]);
    println!(
        "{name:<58} {:>10} {:>10} {:>10} {:>6.1}% {:>6}",
        fmt_ms(median),
        fmt_ms(p95),
        fmt_ms(ms(samples[0])),
        median / FRAME_60 * 100.0,
        samples.len()
    );
}

fn fmt_ms(ms: f64) -> String {
    if ms < 0.01 {
        format!("{:.0} ns", ms * 1e6)
    } else if ms < 1.0 {
        format!("{:.1} µs", ms * 1e3)
    } else {
        format!("{ms:.2} ms")
    }
}

fn read(rel: &str) -> String {
    let path = format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn wallpaper(rel: &str) -> Wallpaper {
    Wallpaper::parse(&read(rel)).unwrap().wallpaper
}

fn wasm(w: &Wallpaper) -> &[u8] {
    match &w.content {
        Content::Script(s) => &s.wasm,
        _ => panic!("not a script"),
    }
}

/// Cursor in the middle, fully present, and three live ripples.
fn busy_input(p: &Placement, w: u32, h: u32) -> InputState {
    let (col, row) = p.cell_at(w as f32 / 2.0, h as f32 / 2.0);
    InputState {
        pointer: Some(Pointer {
            col,
            row,
            presence: 1.0,
        }),
        ripples: [0.2, 0.5, 0.8]
            .iter()
            .map(|&age| Ripple { col, row, age })
            .collect(),
    }
}

fn main() {
    let b = Bench {
        filter: std::env::args().skip(1).collect(),
    };
    println!(
        "asciimural benchmarks ({} build), {} threads available",
        if cfg!(debug_assertions) {
            "DEBUG: numbers are meaningless"
        } else {
            "release"
        },
        std::thread::available_parallelism().map_or(0, |n| n.get())
    );

    let font = Font::bundled();
    let metrics = font.cell_metrics();
    let fire = wallpaper("examples/fire.asc");
    let donut = wallpaper("examples/donut.asc");
    let moon = wallpaper("examples/moon.asc");
    let script_fire = wallpaper("examples/scripts/fire.asc");
    let planet = wallpaper("examples/scripts/planet.asc");

    // ---------------------------------------------------------------- core
    b.section("core: files and config");
    for rel in [
        "examples/moon.asc",
        "examples/donut.asc",
        "examples/fire.asc",
        "examples/scripts/fire.asc",
        "examples/scripts/planet.asc",
    ] {
        let text = read(rel);
        b.run(&format!("parse {rel} ({} KiB)", text.len() / 1024), || {
            black_box(Wallpaper::parse(black_box(&text)).unwrap());
        });
    }
    b.run("write examples/fire.asc (to_asc)", || {
        black_box(fire.to_asc().unwrap());
    });
    let starter = include_str!("../../core/src/config-starter.toml");
    b.run("parse starter config.toml", || {
        black_box(Config::parse(black_box(starter)).ok());
    });

    // ------------------------------------------------------------- effects
    b.section("core: effects::apply (cursor centered + 3 ripples)");
    let mut effect_grids: Vec<(String, Grid, Placement, u32, u32)> = Vec::new();
    let fire0 = fire.frames()[0].clone();
    let p = Placement::for_art(fire0.cols(), fire0.rows(), 1920, 1080, metrics, Fit::Fill);
    effect_grids.push((
        format!("fire.asc {}×{}", fire0.cols(), fire0.rows()),
        fire0,
        p,
        1920,
        1080,
    ));
    for (res, w, h) in [RESOLUTIONS[0], RESOLUTIONS[2]] {
        for px in [12.0, 6.0] {
            let p = Placement::covering(px, w, h, metrics);
            let mut g = Grid::new(p.cols, p.rows, Cell::blank(Rgb::WHITE, Rgb::BLACK));
            for (i, c) in g.cells_mut().iter_mut().enumerate() {
                c.ch = if i % 3 == 0 { ' ' } else { '#' };
            }
            effect_grids.push((
                format!("script grid {res} @{px}px {}×{}", p.cols, p.rows),
                g,
                p,
                w,
                h,
            ));
        }
    }
    for (label, grid, p, w, h) in &effect_grids {
        let input = busy_input(p, *w, *h);
        let mut dst = Grid::new(0, 0, Cell::blank(Rgb::BLACK, Rgb::BLACK));
        for (fx_name, fx) in [
            ("glow", "glow"),
            ("ripple", "ripple"),
            ("lens", "lens"),
            ("all", "glow,ripple,lens"),
        ] {
            let fx: Effects = fx.parse().unwrap();
            b.run(&format!("{fx_name:<6} {label}"), || {
                effects::apply(fx, grid, &mut dst, &input, p.cell_aspect(), 1.0, Rgb::WHITE);
                black_box(&dst);
            });
        }
    }

    // ---------------------------------------------------------- script host
    b.section("script host (wasmtime)");
    b.cold("Engine::new", 5, || {
        let t = Instant::now();
        black_box(Engine::new().unwrap());
        t.elapsed()
    });
    let engine = Engine::new().unwrap();
    let mut programs: Vec<(&str, Program)> = Vec::new();
    for (name, w) in [("fire", &script_fire), ("planet", &planet)] {
        let bytes = wasm(w);
        b.cold(
            &format!("compile {name} ({} KiB wasm)", bytes.len() / 1024),
            5,
            || {
                let t = Instant::now();
                black_box(engine.compile(bytes).unwrap());
                t.elapsed()
            },
        );
        programs.push((name, engine.compile(bytes).unwrap()));
    }
    for (name, program) in &programs {
        b.cold(&format!("Instance::start {name}"), 20, || {
            let t = Instant::now();
            black_box(Instance::start(program, 1, Limits::default()).unwrap());
            t.elapsed()
        });
        for (res, w, h) in RESOLUTIONS {
            for px in [12.0, 6.0] {
                let p = Placement::covering(px, w, h, metrics);
                let mut inst = Instance::start(program, 1, Limits::default()).unwrap();
                let mut flip = false;
                b.run(
                    &format!("resize {name} {res} @{px}px {}×{}", p.cols, p.rows),
                    || {
                        // Alternate sizes so every call really resizes.
                        flip = !flip;
                        let cols = p.cols - usize::from(flip);
                        inst.resize(cols, p.rows, p.cell_aspect()).unwrap();
                    },
                );
                inst.resize(p.cols, p.rows, p.cell_aspect()).unwrap();
                let mut t = 0.0;
                b.run(
                    &format!("frame  {name} {res} @{px}px {}×{}", p.cols, p.rows),
                    || {
                        t += 1.0 / 30.0;
                        black_box(inst.frame(t).unwrap());
                    },
                );
            }
        }
        let p = Placement::covering(12.0, 1920, 1080, metrics);
        let mut inst = Instance::start(program, 1, Limits::default()).unwrap();
        inst.resize(p.cols, p.rows, p.cell_aspect()).unwrap();
        let mut x = 0.0;
        b.run(&format!("event  {name} MouseMove"), || {
            x = (x + 1.0) % p.cols as f32;
            inst.event(Event::MouseMove { col: x, row: 10.0 }).unwrap();
        });
    }

    // Realistic script output, for the renderers.
    let script_grid = |program: &Program, p: &Placement| {
        let mut inst = Instance::start(program, 7, Limits::default()).unwrap();
        inst.resize(p.cols, p.rows, p.cell_aspect()).unwrap();
        inst.frame(2.0).unwrap().clone()
    };

    // --------------------------------------------------------- CPU renderer
    b.section("CPU renderer (fontdue, single thread), warm glyph cache");
    let mut cpu = Renderer::new(font.clone());
    for (res, w, h) in RESOLUTIONS {
        let mut canvas = Canvas::new(w, h, PixelFormat::Bgra);
        let cases = render_cases(&fire, &donut, &moon, &programs, w, h, metrics, &script_grid);
        for (label, grid, p, bg) in &cases {
            let mut i = 0;
            b.run(&format!("cpu {res} {label}"), || {
                i += 1;
                let g = match label.as_str() {
                    l if l.starts_with("fire.asc") => &fire.frames()[i % fire.frames().len()],
                    l if l.starts_with("donut.asc") => &donut.frames()[i % donut.frames().len()],
                    _ => grid,
                };
                cpu.draw(g, p, *bg, &mut canvas);
                black_box(&canvas);
            });
        }
    }
    b.section("CPU renderer: incremental update (2 buffers, consecutive frames)");
    for (res, w, h) in RESOLUTIONS {
        let seqs = sequences(&fire, &donut, &programs, w, h, metrics);
        for (label, frames, p, bg) in &seqs {
            let mut bufs = [
                vec![0u8; (w * h * 4) as usize],
                vec![0u8; (w * h * 4) as usize],
            ];
            let mut shown: [Option<Shown>; 2] = [None, None];
            let mut i = 0usize;
            let mut r = Renderer::new(font.clone());
            b.run(&format!("cpu update {res} {label}"), || {
                i += 1;
                let k = i % 2;
                let mut t = Target::new(&mut bufs[k], w, h, PixelFormat::Bgra).unwrap();
                black_box(r.draw_update(&frames[i % frames.len()], p, *bg, &mut t, &mut shown[k]));
            });
        }
    }
    b.section("CPU renderer: cold glyph cache (first frame after start/resize)");
    for (res, w, h) in [RESOLUTIONS[0], RESOLUTIONS[2]] {
        let mut canvas = Canvas::new(w, h, PixelFormat::Bgra);
        let cases = render_cases(&fire, &donut, &moon, &programs, w, h, metrics, &script_grid);
        for (label, grid, p, bg) in &cases {
            b.cold(&format!("cpu cold {res} {label}"), 5, || {
                let mut r = Renderer::new(font.clone());
                let t = Instant::now();
                r.draw(grid, p, *bg, &mut canvas);
                t.elapsed()
            });
        }
    }
    b.section("`asciimural render` building blocks");
    for (res, w, h) in [RESOLUTIONS[0], RESOLUTIONS[2]] {
        let still = Still {
            effects: Effects::default(),
            cursor: Some((w as f32 / 2.0, h as f32 / 2.0)),
            ripple_age: Some(0.3),
            ..Still::new(w, h)
        };
        let mut r = Renderer::new(font.clone());
        b.run(&format!("render_still fire.asc {res} glow+ripple"), || {
            black_box(render_still(&mut r, &fire, &still).unwrap());
        });
        let canvas = render_still(&mut r, &fire, &still).unwrap();
        b.run(&format!("write_png {res}"), || {
            let mut out = Vec::with_capacity(1 << 20);
            canvas.write_png(&mut out).unwrap();
            black_box(out);
        });
    }

    // --------------------------------------------------------- GPU renderer
    gpu_benches(&b, &fire, &donut, &moon, &programs, metrics, &script_grid);

    // ----------------------------------------------------- whole frames
    b.section("whole frame as the daemon draws it (script + effects + CPU draw)");
    for (name, program) in &programs {
        for (res, w, h) in [RESOLUTIONS[0], RESOLUTIONS[2]] {
            let p = Placement::covering(12.0, w, h, metrics);
            let mut inst = Instance::start(program, 1, Limits::default()).unwrap();
            inst.resize(p.cols, p.rows, p.cell_aspect()).unwrap();
            let mut canvas = Canvas::new(w, h, PixelFormat::Bgra);
            let mut scratch = Grid::new(0, 0, Cell::blank(Rgb::BLACK, Rgb::BLACK));
            let input = busy_input(&p, w, h);
            let fx = Effects::default();
            let mut t = 0.0;
            b.run(&format!("{name} {res} @12px, glow+ripple, cpu"), || {
                t += 1.0 / 30.0;
                let g = inst.frame(t).unwrap();
                effects::apply(fx, g, &mut scratch, &input, p.cell_aspect(), t, Rgb::WHITE);
                cpu.draw(&scratch, &p, Rgb::BLACK, &mut canvas);
                black_box(&canvas);
            });
        }
    }
}

type Case = (String, Grid, Placement, Rgb);

/// Real frame sequences: .asc frames in order, scripts at their fps.
fn sequences(
    fire: &Wallpaper,
    donut: &Wallpaper,
    programs: &[(&str, Program)],
    w: u32,
    h: u32,
    metrics: asciimural_core::CellMetrics,
) -> Vec<(String, Vec<Grid>, Placement, Rgb)> {
    let mut seqs: Vec<(String, Vec<Grid>, Placement, Rgb)> = Vec::new();
    for (name, wp) in [("fire.asc", fire), ("donut.asc", donut)] {
        let g = &wp.frames()[0];
        let p = Placement::for_art(g.cols(), g.rows(), w, h, metrics, Fit::Fill);
        seqs.push((
            format!("{name} fill"),
            wp.frames().to_vec(),
            p,
            wp.meta.bg(),
        ));
    }
    for (name, program) in programs {
        for (px, fps) in [(12.0, 30.0), (6.0, 60.0)] {
            let p = Placement::covering(px, w, h, metrics);
            let mut inst = Instance::start(program, 7, Limits::default()).unwrap();
            inst.resize(p.cols, p.rows, p.cell_aspect()).unwrap();
            let frames = (0..90)
                .map(|k| inst.frame(2.0 + f64::from(k) / fps).unwrap().clone())
                .collect();
            seqs.push((
                format!("script {name} @{px}px {fps}fps"),
                frames,
                p,
                Rgb::new(0x0b, 0x08, 0x09),
            ));
        }
    }
    seqs
}

#[allow(clippy::too_many_arguments)]
fn render_cases(
    fire: &Wallpaper,
    donut: &Wallpaper,
    moon: &Wallpaper,
    programs: &[(&str, Program)],
    w: u32,
    h: u32,
    metrics: asciimural_core::CellMetrics,
    script_grid: &dyn Fn(&Program, &Placement) -> Grid,
) -> Vec<Case> {
    let mut cases = Vec::new();
    for (name, wp) in [("moon.asc", moon), ("donut.asc", donut), ("fire.asc", fire)] {
        for fit in [Fit::Fill, Fit::Fit] {
            let g = wp.frames()[0].clone();
            let p = Placement::for_art(g.cols(), g.rows(), w, h, metrics, fit);
            cases.push((format!("{name} {fit}"), g, p, wp.meta.bg()));
        }
    }
    for (name, program) in programs {
        for px in [12.0, 6.0] {
            let p = Placement::covering(px, w, h, metrics);
            let g = script_grid(program, &p);
            cases.push((
                format!("script {name} @{px}px {}×{}", p.cols, p.rows),
                g,
                p,
                Rgb::new(0x0b, 0x08, 0x09),
            ));
        }
    }
    // Worst case: every cell inked with a different color and a non-default bg.
    let p = Placement::covering(6.0, w, h, metrics);
    let ramp: Vec<char> = " .:-=+*#%@".chars().collect();
    let mut g = Grid::new(p.cols, p.rows, Cell::blank(Rgb::WHITE, Rgb::BLACK));
    for (i, c) in g.cells_mut().iter_mut().enumerate() {
        c.ch = ramp[1 + i * 7 % 9];
        c.fg = Rgb::new((i * 13) as u8, 160, 200);
        c.bg = Rgb::new(0, (i % 5) as u8 * 10, 20);
    }
    cases.push((
        format!("worst: full ink+bg @6px {}×{}", p.cols, p.rows),
        g,
        p,
        Rgb::BLACK,
    ));
    cases
}

fn gpu_benches(
    b: &Bench,
    fire: &Wallpaper,
    donut: &Wallpaper,
    moon: &Wallpaper,
    programs: &[(&str, Program)],
    metrics: asciimural_core::CellMetrics,
    script_grid: &dyn Fn(&Program, &Placement) -> Grid,
) {
    use asciimural_render_gpu::{Layer, Renderer as Gpu};

    b.section("GPU renderer (wgpu, offscreen Bgra8Unorm)");
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    })) {
        Ok(a) => a,
        Err(e) => {
            println!("skipped: no GPU adapter ({e})");
            return;
        }
    };
    let info = adapter.get_info();
    println!(
        "adapter: {} ({:?}, {:?})\n",
        info.name, info.backend, info.device_type
    );
    b.cold("gpu Renderer::new (device + pipeline setup)", 3, || {
        let t = Instant::now();
        black_box(Gpu::new(&adapter, || {}).unwrap());
        t.elapsed()
    });
    let mut gpu = Gpu::new(&adapter, || {}).unwrap();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let wait = |gpu: &Gpu| {
        gpu.device()
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(5)),
            })
            .unwrap();
    };

    for (res, w, h) in RESOLUTIONS {
        let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("bench target"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let cases = render_cases(fire, donut, moon, programs, w, h, metrics, script_grid);
        for (label, grid, p, bg) in &cases {
            let mut i = 0;
            let pick = |i: usize| -> &Grid {
                match label.as_str() {
                    l if l.starts_with("fire.asc") => &fire.frames()[i % fire.frames().len()],
                    l if l.starts_with("donut.asc") => &donut.frames()[i % donut.frames().len()],
                    _ => grid,
                }
            };
            let mut layer = Layer::new();
            // CPU cost on the daemon thread: building every instance + submit.
            b.run_with(&format!("gpu {res} {label} [cpu submit]"), 3, || {
                i += 1;
                layer.forget();
                let t = Instant::now();
                gpu.draw(&mut layer, pick(i), p, *bg, &view, format, (w, h))
                    .unwrap();
                let d = t.elapsed();
                wait(&gpu);
                d
            });
            // Submit until the GPU has finished the frame.
            b.run(&format!("gpu {res} {label} [to GPU done]"), || {
                i += 1;
                layer.forget();
                gpu.draw(&mut layer, pick(i), p, *bg, &view, format, (w, h))
                    .unwrap();
                wait(&gpu);
            });
        }
        // Consecutive frames through one layer: only changed cells.
        for (label, frames, p, bg) in &sequences(fire, donut, programs, w, h, metrics) {
            let mut layer = Layer::new();
            let mut i = 0;
            b.run_with(&format!("gpu update {res} {label} [cpu submit]"), 3, || {
                i += 1;
                let t = Instant::now();
                gpu.draw(
                    &mut layer,
                    &frames[i % frames.len()],
                    p,
                    *bg,
                    &view,
                    format,
                    (w, h),
                )
                .unwrap();
                let d = t.elapsed();
                wait(&gpu);
                d
            });
        }
    }

    b.section("GPU renderer: cold atlas (first frame after start)");
    for (res, w, h) in [RESOLUTIONS[0], RESOLUTIONS[2]] {
        let cases = render_cases(fire, donut, moon, programs, w, h, metrics, script_grid);
        for (label, grid, p, bg) in cases.iter().filter(|c| !c.0.contains("fit")) {
            b.cold(&format!("gpu cold {res} {label}"), 3, || {
                let mut g = Gpu::new(&adapter, || {}).unwrap();
                let texture = g.device().create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                let view = texture.create_view(&Default::default());
                wait(&g);
                let t = Instant::now();
                g.draw(&mut Layer::new(), grid, p, *bg, &view, format, (w, h))
                    .unwrap();
                wait(&g);
                t.elapsed()
            });
        }
    }
}
