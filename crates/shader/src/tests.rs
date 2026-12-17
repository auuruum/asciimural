use asciimural_core::asc::ParamValue;
use asciimural_core::{Rgb, Wallpaper};

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use super::*;

fn wallpaper(header: &str, source: &str) -> Wallpaper {
    let text = format!(
        "asciimural 1\nkind = \"shader\"\nname = \"t\"\nabi = 1\n{header}---\n@wgsl\n{source}"
    );
    Wallpaper::parse(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .wallpaper
}

fn compile(header: &str, source: &str) -> Result<Program, CompileError> {
    Program::compile(&wallpaper(header, source))
}

/// Every shader in the docs compiles.
#[test]
fn documented_examples_compile() {
    let mut seen = 0;
    for doc in [
        include_str!("../../../docs/shader-api.md"),
        include_str!("../../../docs/asc-format.md"),
    ] {
        for block in doc.split("```text\n").skip(1) {
            let block = block.split("```").next().unwrap();
            if !block.contains("kind = \"shader\"") {
                continue;
            }
            let w = Wallpaper::parse(block).unwrap().wallpaper;
            Program::compile(&w).unwrap_or_else(|e| panic!("{e}\n{block}"));
            seen += 1;
        }
        // Snippets that are just `fn cell`.
        for block in doc.split("```wgsl\n").skip(1) {
            let block = block.split("```").next().unwrap();
            if !block.starts_with("fn cell(") || !block.contains('{') {
                continue;
            }
            let memory = if block.contains("prev(") {
                "memory = true\ninput = [\"mouse\"]\n"
            } else {
                "input = [\"mouse\"]\n"
            };
            compile(memory, block).unwrap_or_else(|e| panic!("{e}\n{block}"));
            seen += 1;
        }
    }
    assert!(seen >= 3, "documented shaders not found");
}

#[test]
fn rules_are_enforced_with_lines() {
    let ok = "fn cell(c: Cell) -> Out { return draw(32u, vec3f(0.0), vec3f(0.0)); }\n";
    let cases = [
        (
            "var<private> x: f32;\n",
            "line 7: module-scope `var` is not allowed",
        ),
        (
            "@group(0) @binding(9) var<uniform> x: f32;\n",
            "line 7: `@group` is not allowed",
        ),
        (
            "@compute @workgroup_size(1)\nfn main() {}\n",
            "line 7: `@compute` is not allowed",
        ),
        (
            "@ /* space */ compute @ workgroup_size(1) fn extra() {}\n",
            "entry points are not allowed",
        ),
        (
            "override k: f32 = 1.0;\n",
            "line 7: `override` is not allowed",
        ),
        (
            "fn am_x() {}\n",
            "line 7: names starting with `am_` are reserved",
        ),
        ("\nfn f() -> f32 { return nope; }\n", "line 8, column"),
    ];
    for (extra, expected) in cases {
        let e = compile("", &format!("{extra}{ok}"))
            .unwrap_err()
            .to_string();
        assert!(e.contains(expected), "{extra:?}: {e}");
    }
    // `var` inside a function and comments mentioning the rules are fine.
    compile(
        "",
        "// var<private> x: f32; @group(0)\n/* @compute */\nfn cell(c: Cell) -> Out {\n    var x = 1.0;\n    x += c.time;\n    return draw(32u, vec3f(x), vec3f(0.0));\n}\n",
    )
    .unwrap();
    // Unicode names stay one token: `évar` is not `var`, `éam_x` is not `am_x`.
    compile(
        "",
        &format!("const évar: f32 = 1.0;\nconst éam_x: f32 = 2.0;\n{ok}"),
    )
    .unwrap();

    let e = compile("", "fn other() {}\n").unwrap_err();
    assert!(e.message.contains("fn cell(c: Cell) -> Out"), "{e}");
    let e = compile("", "fn cell(c: Cell) -> f32 { return 1.0; }\n").unwrap_err();
    assert!(e.message.contains("must be"), "{e}");
    let e = compile(
        "",
        "fn cell(c: Cell) -> Out { return draw(32u, vec3f(prev(0, 0).x), vec3f(0.0)); }\n",
    )
    .unwrap_err();
    assert!(e.message.contains("memory = true"), "{e}");
    let e = compile(
        "",
        "fn cell(c: Cell) -> Out { return draw(ramp_rain(0.5), vec3f(0.0), vec3f(0.0)); }\n",
    )
    .unwrap_err();
    assert!(e.message.contains("ramps = { rain"), "{e}");
    let e = compile(
        "[params]\nloop = { type = \"toggle\", default = true, label = \"L\" }\n",
        ok,
    )
    .unwrap_err();
    assert!(e.message.contains("WGSL keyword"), "{e}");
}

#[test]
fn install_hints_name_the_package() {
    assert!(adapter::linux_hint("ID=cachyos\nID_LIKE=arch\n").contains("pacman -S vulkan-swrast"));
    assert!(adapter::linux_hint("ID=pop\nID_LIKE=\"ubuntu debian\"\n").contains("apt install"));
    assert!(adapter::linux_hint("ID=fedora\n").contains("dnf install mesa-vulkan-drivers"));
    assert!(adapter::linux_hint("ID=gentoo\n").contains("lavapipe"));
}

fn found(device_type: wgpu::DeviceType, backend: wgpu::Backend) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: format!("{device_type:?}"),
        ..wgpu::AdapterInfo::new(device_type, backend)
    }
}

#[test]
fn each_choice_tries_only_its_own_adapter_class() {
    use wgpu::{Backend, DeviceType};
    let all = [
        (found(DeviceType::Cpu, Backend::Vulkan), true),
        (found(DeviceType::Cpu, Backend::Dx12), true),
        (found(DeviceType::IntegratedGpu, Backend::Gl), true),
        (found(DeviceType::IntegratedGpu, Backend::Dx12), true),
        (found(DeviceType::DiscreteGpu, Backend::Vulkan), true),
    ];
    let order = |choice| adapter::select(&all, choice).unwrap();
    assert_eq!(order(AdapterChoice::Hardware), [4, 3, 2]);
    assert_eq!(order(AdapterChoice::Software), [1, 0], "WARP first");
    assert_eq!(order(AdapterChoice::Any), [4, 3, 2, 1, 0]);

    // A missing class is an error, never the other class.
    assert_eq!(
        adapter::select(&all[..2], AdapterChoice::Hardware),
        Err(OpenError::NoHardware)
    );
    let e = adapter::select(&all[2..], AdapterChoice::Software).unwrap_err();
    assert!(e.to_string().contains("no software GPU adapter"), "{e}");
}

#[test]
fn adapters_without_compute_are_skipped_and_named() {
    use wgpu::{Backend, DeviceType};
    let old = (found(DeviceType::DiscreteGpu, Backend::Gl), false);
    let warp = (found(DeviceType::Cpu, Backend::Dx12), true);
    let all = [old.clone(), warp.clone()];
    assert_eq!(adapter::select(&all, AdapterChoice::Any), Ok(vec![1]));
    let e = adapter::select(&all, AdapterChoice::Hardware).unwrap_err();
    assert_eq!(
        e.to_string(),
        "DiscreteGpu (Gl, DiscreteGpu) can't run compute shaders, which shaders need"
    );
    let soft = [(warp.0, false)];
    let e = adapter::select(&soft, AdapterChoice::Software).unwrap_err();
    assert_eq!(e, OpenError::NoCompute("Cpu (Dx12, software)".into()));
}

#[test]
fn the_windows_hint_names_a_filter_that_hides_warp() {
    use wgpu::Backends;
    for filter in [None, Some(Backends::DX12 | Backends::VULKAN)] {
        assert!(adapter::windows_hint(filter).contains("did not start"));
    }
    assert!(adapter::windows_hint(Some(Backends::VULKAN)).contains("WGPU_BACKEND excludes"));
}

#[test]
fn a_failed_device_reports_why_instead_of_panicking() {
    let Ok(mut gpu) = Gpu::open(AdapterChoice::Software) else {
        return;
    };
    let program = compile(
        "",
        "fn cell(c: Cell) -> Out { return draw(32u, vec3f(0.0), vec3f(0.0)); }\n",
    )
    .unwrap();
    // An invalid buffer outside any error scope: wgpu panics by default.
    let _ = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
        mapped_at_creation: false,
    });
    let e = gpu
        .run(&mut Runner::new(), &program, SIZE, &input(0.0, &[]))
        .unwrap_err();
    assert!(e.starts_with(&gpu.describe()), "{e}");
}

/// The device shared by the tests that run shaders, or `None` to skip them.
///
/// One device for the whole binary, used by one test at a time: opening
/// several devices at once from parallel test threads crashes Mesa's
/// software drivers (lavapipe, llvmpipe) on CI.
/// `ASCIIMURAL_REQUIRE_GPU_TEST` set to `software` or `hardware` requires
/// that class, any other value some adapter.
fn device() -> Option<MutexGuard<'static, Gpu>> {
    static GPU: OnceLock<Option<Mutex<Gpu>>> = OnceLock::new();
    let gpu = GPU.get_or_init(|| {
        let required = std::env::var("ASCIIMURAL_REQUIRE_GPU_TEST").ok();
        let choice = match required.as_deref() {
            Some("software") => AdapterChoice::Software,
            Some("hardware") => AdapterChoice::Hardware,
            _ => AdapterChoice::Any,
        };
        match Gpu::open(choice) {
            Ok(gpu) => {
                eprintln!("shader tests run on {}", gpu.describe());
                Some(Mutex::new(gpu))
            }
            Err(e) if required.is_none() => {
                eprintln!("skipping: {e}");
                None
            }
            Err(e) => panic!("shader tests need an adapter: {e}"),
        }
    });
    // A failed test poisons the lock; the device itself is still fine.
    Some(gpu.as_ref()?.lock().unwrap_or_else(PoisonError::into_inner))
}

const SIZE: GridSize = GridSize {
    cols: 37,
    rows: 11,
    aspect: 0.5,
};

fn input(time: f64, params: &[ParamValue]) -> Input<'_> {
    Input {
        scene: 0,
        time,
        seed: 7,
        mouse: Mouse::default(),
        params,
    }
}

#[test]
fn helpers_match_the_sdk() {
    let Some(mut gpu) = device() else { return };
    use asciimural_sdk::math;
    let program = compile(
        "",
        "fn cell(c: Cell) -> Out {
    let x = i32(c.col) - 5;
    let y = i32(c.row) * 3;
    let h = hash(x, y, c.seed);
    let n = noise(f32(c.col) * 0.37, f32(c.row) * 0.61, c.seed, 4);
    let f = fbm(f32(c.col) * 0.21, f32(c.row) * 0.43, c.seed, 3u);
    return draw(ramp(h), vec3f(h, n, f), rgb(0x2a70d4));
}
",
    )
    .unwrap();
    let grid = gpu
        .run(&mut Runner::new(), &program, SIZE, &input(0.0, &[]))
        .unwrap();
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for row in 0..SIZE.rows as usize {
        for col in 0..SIZE.cols as usize {
            let cell = grid.get(col, row).unwrap();
            let h = math::hash(col as i32 - 5, row as i32 * 3, 7);
            let n = math::noise(col as f32 * 0.37, row as f32 * 0.61, 7, 4);
            let f = math::fbm(col as f32 * 0.21, row as f32 * 0.43, 7, 3);
            assert_eq!(cell.ch, math::ramp(math::RAMP, h), "({col}, {row})");
            assert_eq!(cell.fg.r, byte(h), "hash ({col}, {row})");
            assert!(cell.fg.g.abs_diff(byte(n)) <= 1, "noise ({col}, {row})");
            assert!(cell.fg.b.abs_diff(byte(f)) <= 1, "fbm ({col}, {row})");
            assert_eq!(cell.bg, Rgb::new(0x2a, 0x70, 0xd4));
        }
    }
}

#[test]
fn cells_params_chars_and_mouse() {
    let Some(mut gpu) = device() else { return };
    let program = compile(
        "input = [\"mouse\"]\nramps = { blocks = \" ░█\" }\n\n[params]\ntint = { type = \"color\", default = \"#ff0000\", label = \"Tint\" }\non = { type = \"toggle\", default = false, label = \"On\" }\nmode = { type = \"choice\", default = \"a\", options = [\"a\", \"b\", \"c\"], label = \"Mode\" }\nk = { type = \"number\", default = 0.5, min = 0.0, max = 1.0, label = \"K\" }\n",
        "fn cell(c: Cell) -> Out {
    var ch = 63u;
    if c.col == 0u { ch = ramp_blocks(1.0); }
    if c.col == 1u { ch = 0x263Au; }
    if c.col == 2u { ch = select(48u, 49u, params.on); }
    if c.col == 3u { ch = 48u + params.mode; }
    if c.col == 4u { ch = select(48u, 49u, mouse.presence > 0.5 && mouse.clicks[0].age < 1.0); }
    if c.col == 5u { ch = 48u + u32(c.size.x / 10.0); }
    if c.col == 6u { ch = select(48u, 49u, abs(c.pos.x - 6.5) < 1e-6 && c.aspect == 0.5); }
    return draw(ch, params.tint * params.k, vec3f(2.0, -1.0, 0.5));
}
",
    )
    .unwrap();
    assert_eq!(program.extra_chars, ['█', '░']);
    let params = [
        ParamValue::Color(Rgb::new(0, 0, 255)),
        ParamValue::Toggle(true),
        ParamValue::Choice(2),
        ParamValue::Number(1.0),
    ];
    let mut i = input(1.0, &params);
    i.mouse.presence = 1.0;
    i.mouse.clicks[0].age = 0.2;
    let grid = gpu.run(&mut Runner::new(), &program, SIZE, &i).unwrap();
    let row: String = grid.row(0)[..8].iter().map(|c| c.ch).collect();
    assert_eq!(row, "█?12131?");
    let c = grid.get(0, 0).unwrap();
    assert_eq!(c.fg, Rgb::new(0, 0, 255));
    assert_eq!(c.bg, Rgb::new(255, 0, 128));

    // Without `input = ["mouse"]` the shader sees no mouse.
    let blind = compile(
        "",
        "fn cell(c: Cell) -> Out { return draw(select(48u, 49u, mouse.presence > 0.0), vec3f(1.0), vec3f(0.0)); }\n",
    )
    .unwrap();
    let grid = gpu.run(&mut Runner::new(), &blind, SIZE, &i).unwrap();
    assert_eq!(grid.get(0, 0).unwrap().ch, '0');
}

#[test]
fn memory_carries_over_and_resets() {
    let Some(mut gpu) = device() else { return };
    let program = compile(
        "memory = true\n",
        "fn cell(c: Cell) -> Out {
    let me = prev(i32(c.col), i32(c.row));
    let left = prev(i32(c.col) - 1, i32(c.row));
    let ch = 48u + u32(me.x) + select(0u, 10u, left.y != 0.0 && c.col == 0u);
    return draw_state(ch, vec3f(1.0), vec3f(0.0), vec4f(me.x + 1.0, 0.0, 0.0, 0.0));
}
",
    )
    .unwrap();
    let mut runner = Runner::new();
    for (frame, time) in [0.0, 0.05, 0.5].into_iter().enumerate() {
        let grid = gpu
            .run(&mut runner, &program, SIZE, &input(time, &[]))
            .unwrap();
        let expected = char::from(b'0' + frame as u8);
        assert!(
            grid.cells().iter().all(|c| c.ch == expected),
            "frame {frame}"
        );
    }
    assert_eq!(runner.frame(), 3);
    // Reloading identical WGSL is a new scene: memory starts over, even if
    // the new scene's first frames were never drawn (time is past zero).
    let reloaded = Input {
        scene: 1,
        ..input(0.2, &[])
    };
    let first = gpu.run(&mut runner, &program, SIZE, &reloaded).unwrap();
    assert!(first.cells().iter().all(|c| c.ch == '0'));
    assert_eq!(runner.frame(), 1);
    // Time zero within the same scene doesn't reset it.
    let same = Input {
        scene: 1,
        ..input(0.0, &[])
    };
    let next = gpu.run(&mut runner, &program, SIZE, &same).unwrap();
    assert!(next.cells().iter().all(|c| c.ch == '1'));
    // A new size starts over.
    let other = GridSize { cols: 9, ..SIZE };
    let grid = gpu
        .run(&mut runner, &program, other, &input(1.0, &[]))
        .unwrap();
    assert!(grid.cells().iter().all(|c| c.ch == '0'));
    assert_eq!(runner.frame(), 1);
}

#[test]
fn time_dt_and_frame() {
    let Some(mut gpu) = device() else { return };
    let program = compile(
        "",
        "fn cell(c: Cell) -> Out {
    return draw(48u + c.frame, vec3f(c.dt * 10.0, fract(c.time), 0.0), vec3f(0.0));
}
",
    )
    .unwrap();
    let mut runner = Runner::new();
    let g = gpu
        .run(&mut runner, &program, SIZE, &input(2.25, &[]))
        .unwrap();
    assert_eq!(g.get(0, 0).unwrap().ch, '0');
    assert_eq!(g.get(0, 0).unwrap().fg, Rgb::new(0, 64, 0));
    let g = gpu
        .run(&mut runner, &program, SIZE, &input(2.3, &[]))
        .unwrap();
    assert_eq!(g.get(0, 0).unwrap().ch, '1');
    assert_eq!(g.get(0, 0).unwrap().fg.r, 128);
    // dt is capped.
    let g = gpu
        .run(&mut runner, &program, SIZE, &input(9.0, &[]))
        .unwrap();
    assert_eq!(g.get(0, 0).unwrap().fg.r, 255);
}
