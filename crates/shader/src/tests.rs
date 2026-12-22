use asciimural_core::asc::ParamValue;
use asciimural_core::config::GpuPreference;
use asciimural_core::{Rgb, Wallpaper};

use std::cell::{Cell as Shared, RefCell};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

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
    let select = |found: &[_], choice| adapter::select(found, choice, &GpuPreference::Auto);
    let order = |choice| select(&all, choice).unwrap();
    assert_eq!(order(AdapterChoice::Hardware), [3, 2, 4], "low power first");
    assert_eq!(order(AdapterChoice::Software), [1, 0], "WARP first");
    assert_eq!(order(AdapterChoice::Any), [3, 2, 4, 1, 0]);

    // A missing class is an error, never the other class.
    assert_eq!(
        select(&all[..2], AdapterChoice::Hardware),
        Err(OpenError::NoHardware)
    );
    let e = select(&all[2..], AdapterChoice::Software).unwrap_err();
    assert!(e.to_string().contains("no software GPU adapter"), "{e}");
}

#[test]
fn adapters_without_compute_are_skipped_and_named() {
    use wgpu::{Backend, DeviceType};
    let old = (found(DeviceType::DiscreteGpu, Backend::Gl), false);
    let warp = (found(DeviceType::Cpu, Backend::Dx12), true);
    let all = [old.clone(), warp.clone()];
    let select = |found: &[_], choice| adapter::select(found, choice, &GpuPreference::Auto);
    assert_eq!(select(&all, AdapterChoice::Any), Ok(vec![1]));
    let e = select(&all, AdapterChoice::Hardware).unwrap_err();
    assert_eq!(
        e.to_string(),
        "DiscreteGpu (Gl, DiscreteGpu) can't run compute shaders, which shaders need"
    );
    let soft = [(warp.0, false)];
    let e = select(&soft, AdapterChoice::Software).unwrap_err();
    assert_eq!(e, OpenError::NoCompute("Cpu (Dx12, software)".into()));
}

/// A hardware adapter for the preference tests.
fn offer(name: &str, device_type: wgpu::DeviceType, backend: wgpu::Backend) -> Offer {
    Offer {
        info: wgpu::AdapterInfo {
            name: name.into(),
            ..found(device_type, backend)
        },
        compute: true,
        presents: true,
    }
}

const PREFERENCES: [GpuPreference; 3] = [
    GpuPreference::Auto,
    GpuPreference::PowerSaving,
    GpuPreference::HighPerformance,
];

fn choose(offers: &[Offer], preference: &GpuPreference) -> Result<Vec<usize>, String> {
    let request = GpuRequest {
        preference: preference.clone(),
        compute: true,
    };
    let chosen = Kinds::default().choose(offers, &request);
    chosen.map_err(|e| e.to_string())
}

fn name(name: &str) -> GpuPreference {
    GpuPreference::Named(name.into())
}

/// Hybrid computers as each OS lists them.
#[test]
fn a_hybrid_computer_uses_the_gpu_the_preference_asks_for() {
    use wgpu::{Backend, DeviceType::*};
    for backend in [Backend::Dx12, Backend::Vulkan, Backend::Metal] {
        let gpus = [
            offer("GeForce", DiscreteGpu, backend),
            offer("Iris", IntegratedGpu, backend),
            offer("llvmpipe", Cpu, backend),
        ];
        let [auto, saving, fast] = PREFERENCES.map(|p| choose(&gpus, &p).unwrap());
        assert_eq!(auto, [1, 0], "any GPU, low power first");
        assert_eq!(saving, [1], "never wakes the discrete GPU");
        assert_eq!(fast, [0], "never silently the slow one");
        assert_eq!(choose(&gpus, &name("geforce")), Ok(vec![0]));
        assert_eq!(choose(&gpus, &name("Iris")), Ok(vec![1]));
        // A software adapter isn't a GPU to choose.
        let e = choose(&gpus, &name("llvmpipe")).unwrap_err();
        assert!(
            e.contains("\"llvmpipe\" was not found (found: GeForce, Iris)"),
            "{e}"
        );
    }
}

#[test]
fn the_only_gpu_serves_every_power_preference() {
    use wgpu::{Backend, DeviceType::*};
    for kind in [IntegratedGpu, DiscreteGpu, VirtualGpu, Other] {
        let only = [offer("Only", kind, Backend::Vulkan)];
        for preference in PREFERENCES {
            assert_eq!(choose(&only, &preference), Ok(vec![0]), "{kind:?}");
        }
    }
    // None at all: only software, or nothing.
    for none in [&[offer("WARP", Cpu, Backend::Dx12)][..], &[]] {
        for preference in PREFERENCES {
            let e = choose(none, &preference).unwrap_err();
            assert_eq!(e, "no hardware GPU found");
        }
        let e = choose(none, &name("Radeon")).unwrap_err();
        assert!(e.contains("\"Radeon\" was not found, nor any other"), "{e}");
    }
}

#[test]
fn a_preference_holds_across_graphics_apis() {
    use wgpu::{Backend, DeviceType::*};
    let dx12 = [
        offer("Iris", IntegratedGpu, Backend::Dx12),
        offer("GeForce", DiscreteGpu, Backend::Dx12),
    ];
    // This Vulkan driver only knows one of them.
    for (preference, only) in [
        (GpuPreference::HighPerformance, &dx12[0]),
        (GpuPreference::PowerSaving, &dx12[1]),
    ] {
        let request = GpuRequest {
            preference,
            compute: false,
        };
        let mut vulkan = only.clone();
        vulkan.info.backend = Backend::Vulkan;
        let vulkan = [vulkan];
        let mut kinds = Kinds::default();
        kinds.choose(&dx12, &request).unwrap();
        let e = kinds.choose(&vulkan, &request).unwrap_err();
        assert!(matches!(e, OpenError::NotFound { .. }), "{e}");
        // It is fine where it is the only GPU.
        assert_eq!(Kinds::default().choose(&vulkan, &request), Ok(vec![0]));
    }
}

#[test]
fn incompatible_gpus_are_skipped_or_explained_per_screen() {
    use wgpu::{Backend, DeviceType::*};
    let gpus = |iris: (bool, bool), geforce: (bool, bool)| {
        let with = |name, kind, (presents, compute)| Offer {
            presents,
            compute,
            ..offer(name, kind, Backend::Vulkan)
        };
        [
            with("Iris", IntegratedGpu, iris),
            with("GeForce", DiscreteGpu, geforce),
        ]
    };
    let (good, blind, old) = ((true, true), (false, true), (true, false));
    // Automatic moves on to a GPU that works here.
    for broken in [blind, old] {
        assert_eq!(
            choose(&gpus(broken, good), &GpuPreference::Auto),
            Ok(vec![1])
        );
    }
    // An explicit choice explains itself instead.
    for preference in [GpuPreference::PowerSaving, name("Iris")] {
        let e = choose(&gpus(blind, good), &preference).unwrap_err();
        assert_eq!(
            e,
            "Iris (Vulkan, IntegratedGpu) can't present on this screen"
        );
        let e = choose(&gpus(old, good), &preference).unwrap_err();
        assert!(
            e.contains("Iris (Vulkan, IntegratedGpu) can't run compute"),
            "{e}"
        );
    }
    let e = choose(&gpus(blind, blind), &GpuPreference::Auto).unwrap_err();
    assert!(e.contains("Iris") && e.contains("GeForce"), "{e}");
    // Only shaders need compute.
    let plain = GpuRequest {
        preference: name("Iris"),
        compute: false,
    };
    assert_eq!(
        Kinds::default().choose(&gpus(old, good), &plain),
        Ok(vec![0])
    );
}

#[test]
fn a_gpu_is_recognized_by_the_names_drivers_give_it() {
    use wgpu::{Backend, DeviceType::*};
    let gpus = [
        offer(
            "AMD Radeon RX 6600 (RADV NAVI23)",
            DiscreteGpu,
            Backend::Vulkan,
        ),
        offer(
            "AMD Radeon RX 6600 XT (RADV NAVI23)",
            DiscreteGpu,
            Backend::Vulkan,
        ),
        offer(
            "AMD Radeon Graphics (RADV RENOIR)",
            IntegratedGpu,
            Backend::Vulkan,
        ),
        offer("NVIDIA GeForce RTX 4060/PCIe/SSE2", Other, Backend::Gl),
        offer(
            "Mesa Intel(R) UHD Graphics 770 (ADL-S GT1)",
            IntegratedGpu,
            Backend::Gl,
        ),
    ];
    for (asked, index) in [
        ("AMD Radeon RX 6600 (RADV NAVI23)", 0),
        ("amd radeon rx 6600", 0),
        ("AMD Radeon RX 6600 XT", 1),
        ("NVIDIA GeForce RTX 4060", 3),
        ("Intel(R) UHD Graphics 770", 4),
    ] {
        assert_eq!(choose(&gpus, &name(asked)), Ok(vec![index]), "{asked}");
    }
    // Another chip behind the same marketing name isn't the one asked for.
    for other in [
        "AMD Radeon Graphics (RADV RAPHAEL)",
        "AMD Radeon",
        "RTX 4060",
    ] {
        assert!(choose(&gpus, &name(other)).is_err(), "{other}");
    }
}

#[test]
fn failures_of_several_apis_are_explained_once() {
    let missing = |found: &[&str]| OpenError::NotFound {
        wanted: name("Radeon"),
        found: found.iter().map(|&f| f.into()).collect(),
    };
    let none = OpenError::NoHardware;
    let blind = OpenError::NoPresent("Radeon".into());
    let one = |errors: &[(&str, OpenError)]| explain(errors);
    assert_eq!(
        one(&[("A", missing(&["Iris"])), ("B", missing(&["Iris/GL"]))]),
        "the GPU \"Radeon\" was not found (found: Iris)"
    );
    assert_eq!(
        one(&[("A", missing(&[])), ("B", missing(&["Iris"]))]),
        "the GPU \"Radeon\" was not found (found: Iris)"
    );
    assert_eq!(
        one(&[("A", none.clone()), ("B", none.clone())]),
        none.to_string()
    );
    assert_eq!(one(&[("A", none), ("B", blind.clone())]), blind.to_string());
    assert_eq!(
        one(&[("A", blind), ("B", OpenError::Device("hung".into()))]),
        "A: Radeon can't present on this screen; B: can't open the GPU device: hung"
    );
}

#[test]
fn every_hardware_gpu_is_listed_once_by_name() {
    use wgpu::{Backend, DeviceType::*};
    let infos = [
        offer("NVIDIA GeForce RTX 4060/PCIe/SSE2", Other, Backend::Gl),
        offer("Old Card/PCIe/SSE2", Other, Backend::Gl),
        offer("NVIDIA GeForce RTX 4060", DiscreteGpu, Backend::Vulkan),
        offer("NVIDIA GeForce RTX 4060", DiscreteGpu, Backend::Dx12),
        offer("llvmpipe", Cpu, Backend::Vulkan),
    ]
    .map(|o| o.info);
    let names = gpu_names(&infos);
    assert_eq!(names, ["NVIDIA GeForce RTX 4060", "Old Card/PCIe/SSE2"]);
    assert_eq!(find_gpu(&names, "nvidia geforce rtx 4060"), Some(0));
    assert_eq!(find_gpu(&names, "Old Card"), Some(1));
    assert_eq!(find_gpu(&names, "NVIDIA GeForce"), None);
    // Every listed name can be chosen.
    let offers = infos.map(|info| Offer {
        info,
        compute: true,
        presents: true,
    });
    for listed in names {
        assert!(choose(&offers, &name(&listed)).is_ok(), "{listed}");
    }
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
    // Breaks a device of its own, but only while no other test uses one.
    let _shared = device();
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

/// A device that draws one blank grid of its own size, or fails when told.
struct Fake {
    software: bool,
    broken: Rc<Shared<bool>>,
}

impl Compute for Fake {
    fn draw(&mut self, _: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
        self.check()?;
        if frame.input.seed == BAD_SHADER {
            return Err("bad shader".into());
        }
        Ok(Grid::new(1, 1, Cell::blank(Rgb::BLACK, Rgb::BLACK)))
    }
    fn check(&self) -> Result<(), String> {
        if self.broken.get() {
            return Err(format!("{} failed: device lost", self.adapter().name));
        }
        Ok(())
    }
    fn is_software(&self) -> bool {
        self.software
    }
    fn adapter(&self) -> AdapterId {
        let (name, class) = if self.software {
            ("Soft", wgpu::DeviceType::Cpu)
        } else {
            ("Hard", wgpu::DeviceType::DiscreteGpu)
        };
        AdapterId {
            name: name.into(),
            backend: wgpu::Backend::Vulkan,
            class,
        }
    }
}

const BAD_SHADER: u32 = 99;
const MS: Duration = Duration::from_millis(1);

/// A shared device whose real ones are fakes: the choices it opened, and a
/// switch that breaks the open one.
struct Bench {
    device: SharedDevice,
    opened: Rc<RefCell<Vec<AdapterChoice>>>,
    /// The preference each was opened with.
    preferred: Rc<RefCell<Vec<GpuPreference>>>,
    /// Breaks the open device.
    broken: Rc<Shared<bool>>,
    /// No adapter can be opened.
    absent: Rc<Shared<bool>>,
    program: Program,
    start: Instant,
}

impl Bench {
    fn new(choice: AdapterChoice) -> Bench {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let preferred = Rc::new(RefCell::new(Vec::new()));
        let gpus = preferred.clone();
        let broken = Rc::new(Shared::new(false));
        let absent = Rc::new(Shared::new(false));
        let (log, switch, none) = (opened.clone(), broken.clone(), absent.clone());
        let device = SharedDevice::with(choice, move |choice, gpu| {
            log.borrow_mut().push(choice);
            gpus.borrow_mut().push(gpu.clone());
            if none.get() {
                return Err("no adapter".into());
            }
            switch.set(false);
            Ok(Box::new(Fake {
                software: choice == AdapterChoice::Software,
                broken: switch.clone(),
            }))
        });
        let source = "fn cell(c: Cell) -> Out { return draw(32u, vec3f(0.0), vec3f(0.0)); }\n";
        Bench {
            device,
            opened,
            preferred,
            broken,
            absent,
            program: compile("", source).unwrap(),
            start: Instant::now(),
        }
    }

    /// Draws a frame `ms` after the start.
    fn draw(&mut self, ms: u32, seed: u32) -> Result<Grid, DrawError> {
        let frame = ShaderFrame {
            program: &self.program,
            size: SIZE,
            input: Input {
                seed,
                ..input(0.0, &[])
            },
            finish: &Finish::none(),
        };
        self.device
            .draw(&mut Runner::new(), &frame, self.start + MS * ms)
    }

    /// Loses the device at `ms`; returns the delay before the next attempt.
    fn lose(&mut self, ms: u32) -> Option<Duration> {
        self.broken.set(true);
        match self.draw(ms, 0).unwrap_err() {
            DrawError::Lost { error, retry } => {
                assert!(error.contains("device lost"), "{error}");
                Some(retry - (self.start + MS * ms))
            }
            DrawError::Failed(error) => {
                assert!(error.contains("device lost"), "{error}");
                None
            }
        }
    }
}

#[test]
fn a_lost_device_is_closed_and_reopened_after_a_delay() {
    let mut b = Bench::new(AdapterChoice::Software);
    b.draw(0, 0).unwrap();
    assert_eq!(b.device.name().as_deref(), Some("Soft (Vulkan, software)"));
    assert_eq!(b.lose(10), Some(MS * 500));
    assert_eq!(b.device.name(), None, "not reported while it is gone");
    // Other targets that still ask don't use or reopen it early.
    assert!(matches!(b.draw(500, 0), Err(DrawError::Lost { .. })));
    assert_eq!(b.opened.borrow().len(), 1);
    b.draw(510, 0).unwrap();
    assert_eq!(b.opened.borrow().len(), 2);
    assert_eq!(b.device.name().as_deref(), Some("Soft (Vulkan, software)"));
}

#[test]
fn a_device_that_keeps_failing_is_given_up_with_its_reason() {
    let mut b = Bench::new(AdapterChoice::Software);
    b.draw(0, 0).unwrap();
    assert_eq!(b.lose(0), Some(MS * 500));
    // One good frame in between doesn't refill the attempts.
    b.draw(500, 0).unwrap();
    assert_eq!(b.lose(600), Some(MS * 3_000));
    b.draw(3_600, 0).unwrap();
    assert_eq!(b.lose(3_700), None);
    for ms in [3_701, 30_000, 63_000] {
        assert!(matches!(b.draw(ms, 0), Err(DrawError::Failed(_))));
    }
    assert_eq!(b.opened.borrow().len(), 3, "not probed on every frame");
    assert!(
        b.opened
            .borrow()
            .iter()
            .all(|c| *c == AdapterChoice::Software)
    );
    // After a calm minute it may try again.
    b.draw(63_701, 0).unwrap();
    assert_eq!(b.lose(130_000), Some(MS * 500));
}

#[test]
fn an_adapter_missing_after_a_reset_is_waited_for() {
    let mut b = Bench::new(AdapterChoice::Hardware);
    b.draw(0, 0).unwrap();
    b.lose(0);
    // The driver is still restarting.
    b.absent.set(true);
    let Err(DrawError::Lost { error, retry }) = b.draw(500, 0) else {
        panic!("expected another attempt")
    };
    assert_eq!(
        (error.as_str(), retry),
        ("no adapter", b.start + MS * 3_500)
    );
    b.absent.set(false);
    b.draw(3_500, 0).unwrap();
}

#[test]
fn any_moves_to_software_once_hardware_keeps_failing() {
    let mut b = Bench::new(AdapterChoice::Any);
    b.draw(0, 0).unwrap();
    assert_eq!(
        b.device.name().as_deref(),
        Some("Hard (Vulkan, DiscreteGpu)")
    );
    b.lose(0);
    b.draw(500, 0).unwrap();
    b.lose(500);
    b.draw(3_500, 0).unwrap();
    assert_eq!(b.lose(3_500), Some(Duration::ZERO), "at once");
    b.draw(3_500, 0).unwrap();
    assert_eq!(b.device.name().as_deref(), Some("Soft (Vulkan, software)"));
    assert_eq!(b.opened.borrow().last(), Some(&AdapterChoice::Software));
}

#[test]
fn a_new_preference_reopens_the_device_and_forgets_failures() {
    let mut b = Bench::new(AdapterChoice::Any);
    assert!(!b.device.prefer(&GpuPreference::Auto));
    b.draw(0, 0).unwrap();
    b.lose(0);
    b.draw(500, 0).unwrap();
    b.lose(500);
    b.draw(3_500, 0).unwrap();
    b.lose(3_500);
    b.draw(3_500, 0).unwrap();
    assert_eq!(b.device.name().as_deref(), Some("Soft (Vulkan, software)"));
    // Any other GPU deserves a try, with all its attempts.
    let named = GpuPreference::Named("Other".into());
    assert!(b.device.prefer(&named));
    assert_eq!(b.device.name(), None);
    b.draw(3_501, 0).unwrap();
    assert_eq!(
        b.device.name().as_deref(),
        Some("Hard (Vulkan, DiscreteGpu)")
    );
    assert_eq!(b.preferred.borrow().last(), Some(&named));
    assert!(!b.device.prefer(&named), "the same setting changes nothing");
    assert_eq!(b.lose(3_502), Some(MS * 500));
    // Nothing is opened just because a setting changed.
    let opened = b.opened.borrow().len();
    b.device.prefer(&GpuPreference::PowerSaving);
    assert!(!b.device.prefer(&GpuPreference::HighPerformance));
    assert_eq!(b.opened.borrow().len(), opened);
}

#[test]
fn a_bad_shader_is_not_a_lost_device() {
    let mut b = Bench::new(AdapterChoice::Software);
    let error = b.draw(0, BAD_SHADER).unwrap_err();
    assert_eq!(error, DrawError::Failed("bad shader".into()));
    b.draw(1, 0).unwrap();
    assert_eq!(b.opened.borrow().len(), 1, "the same device");
}

#[test]
fn a_missing_adapter_is_probed_once_until_nobody_asks() {
    let mut b = Bench::new(AdapterChoice::Software);
    b.absent.set(true);
    for ms in [0, 1, 100_000] {
        assert_eq!(b.draw(ms, 0), Err(DrawError::Failed("no adapter".into())));
    }
    assert_eq!(b.opened.borrow().len(), 1);
    b.device.release_unless(true);
    assert!(b.draw(100_001, 0).is_err());
    assert_eq!(b.opened.borrow().len(), 1);
    b.device.release_unless(false);
    assert!(b.draw(100_002, 0).is_err());
    assert_eq!(b.opened.borrow().len(), 2);
}

/// Buffers of a lost device must never reach its replacement, even when the
/// same scene goes on with the same runner.
#[test]
fn a_runner_starts_over_on_another_device() {
    let Some(mut first) = device() else { return };
    let program = compile(
        "memory = true\n",
        "fn cell(c: Cell) -> Out {
    let me = prev(i32(c.col), i32(c.row));
    return draw_state(48u + u32(me.x), vec3f(1.0), vec3f(0.0), vec4f(me.x + 1.0, 0.0, 0.0, 0.0));
}
",
    )
    .unwrap();
    let choice = if first.is_software() {
        AdapterChoice::Software
    } else {
        AdapterChoice::Hardware
    };
    let mut second = Gpu::open(choice).unwrap();
    let mut runner = Runner::new();
    let mut draw = |gpu: &mut Gpu, time| {
        let grid = gpu.run(&mut runner, &program, SIZE, &input(time, &[]));
        grid.unwrap().get(0, 0).unwrap().ch
    };
    assert_eq!(draw(&mut first, 0.0), '0');
    assert_eq!(draw(&mut first, 0.1), '1');
    assert_eq!(
        draw(&mut second, 0.2),
        '0',
        "memory is gone with its device"
    );
    assert_eq!(draw(&mut second, 0.3), '1');
    assert_eq!(second.check(), Ok(()));
}
