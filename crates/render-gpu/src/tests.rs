use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use asciimural_core::{Cell, Fit, builtin};
use asciimural_render_cpu::{Canvas, PixelFormat};

use super::*;

/// One GPU test at a time: lavapipe on CI crashes when several devices
/// render at once.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static GPU: Mutex<()> = Mutex::new(());
    GPU.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Hardware,
    Software,
}

/// Every Vulkan, Metal or DirectX 12 adapter of `class` that the
/// environment enables (`WGPU_BACKEND`). A software run (lavapipe, WARP)
/// is never evidence for hardware. `ASCIIMURAL_REQUIRE_GPU_TEST` turns a
/// skip into a failure: `hardware` or `software` require that class, any
/// other value requires some adapter.
fn adapters(class: Class) -> Vec<wgpu::Adapter> {
    let native = wgpu::Backends::VULKAN | wgpu::Backends::METAL | wgpu::Backends::DX12;
    let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all()) & native;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let all = pollster::block_on(instance.enumerate_adapters(backends));
    let found: Vec<_> = all
        .iter()
        .filter(|a| {
            (a.get_info().device_type == wgpu::DeviceType::Cpu) == (class == Class::Software)
        })
        .cloned()
        .collect();
    let require = std::env::var("ASCIIMURAL_REQUIRE_GPU_TEST").unwrap_or_default();
    let required = match require.as_str() {
        "" => false,
        "hardware" => class == Class::Hardware,
        "software" => class == Class::Software,
        _ => all.is_empty(),
    };
    if found.is_empty() {
        assert!(!required, "GPU parity ({class:?}) needs an adapter");
        eprintln!("GPU parity ({class:?}): skipped, no adapter");
    }
    for adapter in &found {
        let info = adapter.get_info();
        eprintln!("GPU parity ({class:?}): {} ({:?})", info.name, info.backend);
    }
    found
}

#[test]
fn hardware_matches_cpu_pixels() {
    let _gpu = one_at_a_time();
    for adapter in adapters(Class::Hardware) {
        matches_cpu_pixels(&adapter);
    }
}

#[test]
fn software_matches_cpu_pixels() {
    let _gpu = one_at_a_time();
    for adapter in adapters(Class::Software) {
        matches_cpu_pixels(&adapter);
    }
}

fn matches_cpu_pixels(adapter: &wgpu::Adapter) {
    let mut gpu = Renderer::new(adapter, || {}).unwrap();
    let mut cpu = asciimural_render_cpu::Renderer::new(Font::bundled());
    let (w, h) = (577, 321);

    let bg = Rgb::new(13, 35, 75);
    let mut grid = Grid::new(4, 2, Cell::blank(Rgb::WHITE, bg));
    grid.put_str(0, 0, "jÁ#", Rgb::new(225, 7, 147), bg);
    grid.put_str(0, 1, " W╬_", Rgb::new(65, 241, 97), Rgb::new(79, 45, 37));
    for (name, grid, bg, fit, format) in [
        ("colored fit", &grid, bg, Fit::Fit, PixelFormat::Rgba),
        ("cropped fill", &grid, bg, Fit::Fill, PixelFormat::Bgra),
    ] {
        let p = Placement::for_art(grid.cols(), grid.rows(), w, h, cpu.cell_metrics(), fit);
        compare(
            name,
            &mut gpu,
            &mut cpu,
            grid,
            &p,
            bg,
            Canvas::new(w, h, format),
        );
    }

    let fire = builtin::get("fire").unwrap();
    let grid = fire.frame_at(0.65).unwrap();
    let p = Placement::for_art(
        grid.cols(),
        grid.rows(),
        w,
        h,
        cpu.cell_metrics(),
        Fit::Fill,
    );
    compare(
        "fire",
        &mut gpu,
        &mut cpu,
        grid,
        &p,
        fire.meta.bg(),
        Canvas::new(w, h, PixelFormat::Bgra),
    );

    let large = Grid::new(
        1,
        1,
        Cell {
            ch: '#',
            fg: Rgb::WHITE,
            bg,
        },
    );
    let (lw, lh) = (1001, 1201);
    let p = Placement::for_art(1, 1, lw, lh, cpu.cell_metrics(), Fit::Fit);
    compare(
        "large glyph",
        &mut gpu,
        &mut cpu,
        &large,
        &p,
        bg,
        Canvas::new(lw, lh, PixelFormat::Rgba),
    );
    assert!(
        gpu.atlas.side > 512,
        "the large glyph should grow the atlas"
    );

    let blank = Grid::new(1, 1, Cell::blank(Rgb::WHITE, bg));
    let p = Placement::for_art(1, 1, w, h, cpu.cell_metrics(), Fit::Fit);
    compare(
        "clear only",
        &mut gpu,
        &mut cpu,
        &blank,
        &p,
        bg,
        Canvas::new(w, h, PixelFormat::Rgba),
    );

    // Consecutive frames through one layer rebuild only changed cells; each
    // must be exactly what a fresh build draws, across a new atlas and size.
    let mut layer = Layer::new();
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let chars = ['#', '@', '.', ' ', 'j', 'W', 'Á', '╬', '█', '│', '_'];
    let fire_bg = fire.meta.bg();
    let colors = [
        fire_bg,
        Rgb::WHITE,
        Rgb::new(225, 7, 147),
        Rgb::new(9, 9, 9),
    ];
    let mut grid = grid.clone();
    for frame in 0..10 {
        if frame == 4 {
            // Another screen filled the atlas and it started over.
            gpu.atlas = Atlas::new(&gpu.device, &gpu.bindings, &gpu.extent, gpu.atlas.side);
            gpu.ascii = [None; 128];
            gpu.epoch += 1;
        }
        let n = grid.cells().len();
        for _ in 0..n / 15 {
            let r = next() as usize;
            grid.cells_mut()[r % n] = Cell {
                ch: chars[(r >> 20) % chars.len()],
                fg: colors[(r >> 28) % colors.len()],
                bg: colors[(r >> 36) % colors.len()],
            };
        }
        let fit = if frame < 7 { Fit::Fill } else { Fit::Fit };
        let p = Placement::for_art(grid.cols(), grid.rows(), w, h, cpu.cell_metrics(), fit);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let kept = read(&mut gpu, &mut layer, &grid, &p, fire_bg, (w, h), format);
        let fresh = read(
            &mut gpu,
            &mut Layer::new(),
            &grid,
            &p,
            fire_bg,
            (w, h),
            format,
        );
        assert!(
            kept == fresh,
            "consecutive frame {frame} differs from a fresh draw"
        );
        assert!(layer.shows(&grid, &p, fire_bg, (w, h)));
        // What the layer hands back is the same picture, cropped or whole.
        let (picture, at, bg) = layer.picture().unwrap();
        assert!(layer.shows(&picture, &at, bg, (w, h)));
        assert!(fit == Fit::Fill || picture == grid);
    }
    layer.forget();
    assert!(layer.picture().is_none());
}

#[test]
fn hardware_shader_frames_match_the_cpu_path() {
    let _gpu = one_at_a_time();
    for adapter in adapters(Class::Hardware) {
        shader_frames_match_the_cpu_path(&adapter, asciimural_shader::AdapterChoice::Any);
    }
}

/// Both devices are software: this passes or fails without any hardware.
#[test]
fn software_shader_frames_match_the_cpu_path() {
    let _gpu = one_at_a_time();
    for adapter in adapters(Class::Software) {
        shader_frames_match_the_cpu_path(&adapter, asciimural_shader::AdapterChoice::Software);
    }
}

#[test]
fn a_gpu_without_compute_refuses_shaders_but_still_draws_grids() {
    let _gpu = one_at_a_time();
    use asciimural_core::Wallpaper;
    use asciimural_shader::{Finish, GridSize, Input, Mouse, Program, ShaderFrame};

    let Some(adapter) = adapters(Class::Software)
        .into_iter()
        .chain(adapters(Class::Hardware))
        .next()
    else {
        return;
    };
    let mut gpu = Renderer::new(&adapter, || {}).unwrap();
    gpu.compute = false;
    let wallpaper = Wallpaper::parse(
        "asciimural 1\nkind = \"shader\"\nname = \"t\"\nabi = 1\n---\n@wgsl\nfn cell(c: Cell) -> Out { return draw(35u, vec3f(1.0), vec3f(0.0)); }\n",
    )
    .unwrap()
    .wallpaper;
    let program = Program::compile(&wallpaper).unwrap();
    let metrics = asciimural_render_cpu::Renderer::new(Font::bundled()).cell_metrics();
    let (w, h) = (64, 48);
    let p = Placement::covering(12.0, w, h, metrics);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let frame = ShaderFrame {
        program: &program,
        size: GridSize {
            cols: p.cols as u32,
            rows: p.rows as u32,
            aspect: p.cell_aspect(),
        },
        input: Input {
            scene: 0,
            time: 0.0,
            seed: 0,
            mouse: Mouse::default(),
            params: &[],
        },
        finish: &Finish::none(),
    };
    let grid = Grid::new(1, 1, Cell::blank(Rgb::WHITE, Rgb::BLACK));
    let pixels = read_with(&mut gpu, (w, h), format, |gpu, view| {
        let refused = gpu.draw_shader(
            &mut ShaderLayer::new(),
            &frame,
            &p,
            Rgb::BLACK,
            view,
            format,
            (w, h),
        );
        assert!(matches!(refused, Err(ShaderError::Compute(_))));
        gpu.check()?;
        let bg = Rgb::new(9, 8, 7);
        gpu.draw(&mut Layer::new(), &grid, &p, bg, view, format, (w, h))
    });
    assert_eq!(pixels[pixels.len() - 4..], [9, 8, 7, 255]);
}

fn shader_frames_match_the_cpu_path(
    adapter: &wgpu::Adapter,
    reference: asciimural_shader::AdapterChoice,
) {
    use asciimural_core::effects::{InputState, Pointer, Ripple};
    use asciimural_core::{Effects, Wallpaper};
    use asciimural_shader::{Finish, GridSize, Input, Mouse, Program, Runner};

    let mut gpu = Renderer::new(adapter, || {}).unwrap();
    let cpu = asciimural_render_cpu::Renderer::new(Font::bundled());
    // The reference runs on a device of its own.
    let mut shaders = asciimural_shader::Gpu::open(reference).unwrap();
    eprintln!("shader parity reference: {}", shaders.describe());
    let wallpaper = Wallpaper::parse(
        "asciimural 1\nkind = \"shader\"\nname = \"t\"\nabi = 1\nramps = { b = \" ░▒▓█\" }\n---\n@wgsl\nfn cell(c: Cell) -> Out {\n    // Sixteenths are exact on every adapter, so both devices pack the\n    // same cells even if one fuses multiply-adds.\n    let v = f32((c.col * 7u + c.row * 3u) % 16u) / 16.0;\n    var ch = ramp(v);\n    if c.row % 5u == 0u { ch = ramp_b(v); }\n    if c.col % 7u == 0u { ch = 32u; }\n    let bg = select(rgb(0x05060a), rgb(0x203040), c.col % 11u == 0u);\n    return draw(ch, vec3f(v, 0.6, 1.0 - v), bg);\n}\n",
    )
    .unwrap()
    .wallpaper;
    let program = Program::compile(&wallpaper).unwrap();
    let (w, h) = (643, 359);
    let background = Rgb::new(5, 6, 10);
    let p = Placement::covering(9.0, w, h, cpu.cell_metrics());
    let size = GridSize {
        cols: p.cols as u32,
        rows: p.rows as u32,
        aspect: p.cell_aspect(),
    };
    let effects = [
        Effects::NONE,
        Effects {
            glow: true,
            ripple: true,
            lens: true,
        },
    ];
    let mut layer = ShaderLayer::new();
    for (i, fx) in effects.into_iter().enumerate() {
        let finish = Finish {
            fg: (i == 1).then_some(Rgb::new(200, 220, 255)),
            bg: (i == 1).then_some((Rgb::new(0x20, 0x30, 0x40), Rgb::new(90, 10, 10))),
            effects: fx,
            input: InputState {
                pointer: Some(Pointer {
                    col: 30.2,
                    row: 11.7,
                    presence: 0.8,
                }),
                ripples: vec![Ripple {
                    col: 60.0,
                    row: 20.0,
                    age: 0.25,
                }],
            },
            time: 1.75,
            dust: Rgb::new(120, 140, 160),
        };
        let frame = asciimural_shader::ShaderFrame {
            program: &program,
            size,
            input: Input {
                scene: 0,
                time: 1.75,
                seed: 3,
                mouse: Mouse::default(),
                params: &[],
            },
            finish: &finish,
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let actual = read_with(&mut gpu, (w, h), format, |gpu, view| {
            gpu.draw_shader(&mut layer, &frame, &p, background, view, format, (w, h))
                .map_err(|e| e.to_string())
        });
        let cells = shaders
            .run(&mut Runner::new(), &program, size, &frame.input)
            .unwrap();
        let mut finished = cells.clone();
        frame.finish_on_cpu(&cells, &mut finished);
        // The grid renderer is checked against the CPU renderer above;
        // here the GPU's finishing pass must match the CPU's finishing.
        let expected = read(
            &mut gpu,
            &mut Layer::new(),
            &finished,
            &p,
            background,
            (w, h),
            format,
        );
        let off = actual
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        if i == 0 {
            assert_eq!(off, 0, "without effects the paths must agree exactly");
        }
        // Effects use sqrt and exp; a GPU may round a cell's sample
        // position or character differently right at a boundary.
        assert!(
            off * 1000 <= actual.len() / 4,
            "effects {fx}: {off} of {} pixels differ",
            actual.len() / 4
        );
        assert!(
            finished != cells || i == 0,
            "the effects should change something"
        );
    }
}

fn compare(
    name: &str,
    gpu: &mut Renderer,
    cpu: &mut asciimural_render_cpu::Renderer,
    grid: &Grid,
    p: &Placement,
    bg: Rgb,
    mut expected: Canvas,
) {
    cpu.draw(grid, p, bg, &mut expected);
    let (w, h) = (expected.width(), expected.height());
    let format = match expected.format() {
        PixelFormat::Rgba => wgpu::TextureFormat::Rgba8Unorm,
        PixelFormat::Bgra => wgpu::TextureFormat::Bgra8Unorm,
    };
    let read = read(gpu, &mut Layer::new(), grid, p, bg, (w, h), format);
    let stride = w as usize * 4;
    for (y, (actual, cpu)) in read
        .chunks_exact(stride)
        .zip(expected.pixels().chunks_exact(stride))
        .enumerate()
    {
        for (x, (actual, cpu)) in actual[..stride]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(cpu.as_chunks::<4>().0)
            .enumerate()
        {
            // Fixed-function UNORM blending can round a channel one byte
            // differently from the CPU's integer blend. Alpha stays opaque.
            assert!(
                actual[..3]
                    .iter()
                    .zip(cpu)
                    .all(|(&a, &b)| a.abs_diff(b) <= 1)
                    && actual[3] == 255,
                "{name} at ({x}, {y}): GPU {actual:?}, CPU {cpu:?}"
            );
        }
    }
}

/// Draws through `layer` and reads the picture back, rows packed tight.
fn read(
    gpu: &mut Renderer,
    layer: &mut Layer,
    grid: &Grid,
    p: &Placement,
    bg: Rgb,
    (w, h): (u32, u32),
    format: wgpu::TextureFormat,
) -> Vec<u8> {
    read_with(gpu, (w, h), format, |gpu, view| {
        gpu.draw(layer, grid, p, bg, view, format, (w, h))
    })
}

/// Lets `draw` draw into a new texture and reads it back.
fn read_with(
    gpu: &mut Renderer,
    (w, h): (u32, u32),
    format: wgpu::TextureFormat,
    draw: impl FnOnce(&mut Renderer, &wgpu::TextureView) -> Result<(), String>,
) -> Vec<u8> {
    let size = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("parity image"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    draw(gpu, &texture.create_view(&Default::default())).unwrap();

    let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let copy = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("parity readback"),
        size: u64::from(row) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &copy,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        size,
    );
    let submission = gpu.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    copy.slice(..)
        .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(10)),
        })
        .unwrap();
    gpu.check().unwrap();
    rx.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
    let read = copy.slice(..).get_mapped_range().unwrap();
    read.chunks_exact(row as usize)
        .flat_map(|r| &r[..w as usize * 4])
        .copied()
        .collect()
}
