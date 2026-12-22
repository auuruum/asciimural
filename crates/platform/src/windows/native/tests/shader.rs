//! Shader wallpapers through the same Host loop: the renderer setting
//! decides which adapter class runs them, and a failure stays on its screen.

use std::cell::Cell as Shared;
use std::rc::Rc;

use super::super::graphics::{Api, Failure, Kind};
use super::gpu::{Fake, Run, start};
use super::*;
use crate::ShaderFrame;
use asciimural_core::Wallpaper;
use asciimural_core::asc::ParamValue;
use asciimural_shader::{
    AdapterChoice, AdapterId, Compute, Finish, GridSize, Input, Mouse, Program, SharedDevice,
};

/// A shader that fills the screen with `params.tint`.
pub(super) struct Scene {
    program: Program,
    params: Vec<ParamValue>,
    finish: Finish,
    placement: Placement,
}

impl Scene {
    pub fn frame(&self) -> Frame<'_> {
        let p = self.placement;
        Frame {
            picture: Picture::Shader(ShaderFrame {
                program: &self.program,
                size: GridSize {
                    cols: p.cols as u32,
                    rows: p.rows as u32,
                    aspect: p.cell_aspect(),
                },
                input: Input {
                    scene: 1,
                    time: 0.0,
                    seed: 0,
                    mouse: Mouse::default(),
                    params: &self.params,
                },
                finish: &self.finish,
            }),
            placement: p,
            background: Rgb::BLACK,
        }
    }
}

pub(super) const TINT: Rgb = Rgb::new(10, 200, 30);

pub(super) fn scene() -> Scene {
    let text = "asciimural 1\nkind = \"shader\"\nname = \"t\"\nabi = 1\n\n[params]\n\
                tint = { type = \"color\", default = \"#ff0000\", label = \"Tint\" }\n---\n@wgsl\n\
                fn cell(c: Cell) -> Out { return draw(32u, params.tint, params.tint); }\n";
    let wallpaper = Wallpaper::parse(text).unwrap().wallpaper;
    Scene {
        program: Program::compile(&wallpaper).unwrap(),
        params: vec![ParamValue::Color(TINT)],
        finish: Finish::none(),
        placement: Placement::covering(24.0, 1920, 1080, Font::bundled().cell_metrics()),
    }
}

pub(super) fn shader_host(mode: RendererMode) -> Still {
    let mut host = still();
    host.mode = mode;
    host.shaders.insert(1, scene());
    host
}

/// A software adapter that draws one color and takes `cost` of CPU time on
/// a clock of its own.
struct FakeWarp {
    clock: Rc<Shared<Duration>>,
    cost: Duration,
    /// Set to lose this device; it stays lost.
    lost: Arc<Mutex<bool>>,
    dead: bool,
}

impl Compute for FakeWarp {
    fn draw(&mut self, _: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
        self.dead |= std::mem::take(&mut *self.lost.lock().unwrap());
        self.check()?;
        self.clock.set(self.clock.get() + self.cost);
        let ParamValue::Color(tint) = frame.input.params[0] else {
            panic!("the color param")
        };
        Ok(Grid::new(
            frame.size.cols as usize,
            frame.size.rows as usize,
            Cell::blank(tint, tint),
        ))
    }
    fn check(&self) -> Result<(), String> {
        if self.dead {
            return Err(format!("{} failed: device lost", self.adapter()));
        }
        Ok(())
    }
    fn is_software(&self) -> bool {
        true
    }
    fn adapter(&self) -> AdapterId {
        AdapterId {
            name: "Fake WARP".into(),
            backend: wgpu::Backend::Dx12,
            class: wgpu::DeviceType::Cpu,
        }
    }
}

/// Replaces the software adapter and the CPU clock. Returns how often the
/// adapter was opened.
pub(super) fn warp(devices: &mut Devices, cost: Duration) -> Rc<Shared<usize>> {
    warp_losing(devices, cost, Arc::default())
}

/// Like [`warp`]; setting `lost` loses the open adapter once.
pub(super) fn warp_losing(
    devices: &mut Devices,
    cost: Duration,
    lost: Arc<Mutex<bool>>,
) -> Rc<Shared<usize>> {
    let clock = Rc::new(Shared::new(Duration::ZERO));
    let opened = Rc::new(Shared::new(0));
    let (time, count) = (Rc::clone(&clock), Rc::clone(&opened));
    devices.cpu_time = Box::new(move || Some(time.get()));
    devices.software = SharedDevice::with(AdapterChoice::Software, move |choice, _| {
        assert_eq!(choice, AdapterChoice::Software);
        count.set(count.get() + 1);
        Ok(Box::new(FakeWarp {
            clock: Rc::clone(&clock),
            cost,
            lost: Arc::clone(&lost),
            dead: false,
        }))
    });
    opened
}

/// A machine without a software adapter.
fn no_warp(devices: &mut Devices) -> Rc<Shared<usize>> {
    let opened = Rc::new(Shared::new(0));
    let count = Rc::clone(&opened);
    devices.software = SharedDevice::with(AdapterChoice::Software, move |choice, _| {
        assert_eq!(choice, AdapterChoice::Software);
        count.set(count.get() + 1);
        Err("no software GPU adapter for shaders on the CPU: WARP did not start".into())
    });
    opened
}

/// The next GDI frame; gives its canvas back and returns one pixel's color.
fn present(run: &Run) -> (ScreenId, Rgb) {
    let frame = run
        .frames
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    let [b, g, r] = [0, 1, 2].map(|i| frame.canvas.pixels()[i]);
    let id = frame.id;
    run.shell.send.send(Event::Returned(frame, true)).unwrap();
    (id, Rgb::new(r, g, b))
}

pub(super) fn software_names(host: &Still) -> Vec<Option<&str>> {
    let names = host
        .adapters
        .iter()
        .map(|a| a.software.as_ref().map(|a| a.name.as_str()));
    names.collect()
}

pub(super) const WARP: Option<&str> = Some("Fake WARP");

#[test]
fn auto_runs_shaders_on_hardware_and_reports_their_gpu_time() {
    let mut host = shader_host(RendererMode::Auto);
    let (fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    let (events, mut run, mut devices) = start(fake);
    let opened = warp(&mut devices, Duration::ZERO);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(run.frames.try_recv().is_err(), "nothing went through GDI");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    assert_eq!(log.lock().unwrap().draws.len(), 1);
    assert_eq!(opened.get(), 0, "no software adapter was opened");
    let (_, drawn) = host.drawn.last().unwrap();
    assert_eq!(drawn.gpu, Some(Duration::from_micros(700)));
    assert!(drawn.presented && !drawn.software);
    assert!(host.failed.is_empty());
}

#[test]
fn auto_without_hardware_runs_the_shader_on_the_software_adapter() {
    let mut host = shader_host(RendererMode::Auto);
    let (fake, log, _) = Fake::new(&[Api::Dx12], &[Api::Dx12]);
    let (events, mut run, mut devices) = start(fake);
    let opened = warp(&mut devices, Duration::from_millis(40));
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        assert_eq!(run.shell.handle(), Request::Release(2));
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Gdi));
        assert_eq!(present(&run), (1, TINT), "the param reached the screen");
        assert!(run.shell.requests.try_recv().is_err(), "no retry");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    assert_eq!(log.lock().unwrap().opened.len(), 1);
    assert_eq!(opened.get(), 1);
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Cpu))));
    assert_eq!(software_names(&host), [WARP]);
    let (_, drawn) = host.drawn.last().unwrap();
    assert!(drawn.presented && drawn.software);
    assert_eq!(drawn.cpu, Duration::from_millis(40));
    assert!(host.failed.is_empty(), "{:?}", host.failed);
}

#[test]
fn explicit_cpu_never_touches_hardware_and_closes_the_adapter_after_the_shader() {
    let mut host = shader_host(RendererMode::Cpu);
    host.shaders_on_wake.push((1, None));
    host.quit_after_wakes = 2;
    let (fake, log, _) = Fake::new(&[Api::Dx12, Api::Vulkan], &[]);
    let (events, mut run, mut devices) = start(fake);
    warp(&mut devices, Duration::ZERO);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(present(&run), (1, TINT));
        // The user picks a still.
        run.shell.send.send(Event::Wake).unwrap();
        assert_eq!(present(&run), (1, Rgb::BLACK));
        assert!(run.shell.requests.try_recv().is_err(), "GDI throughout");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    assert!(log.lock().unwrap().opened.is_empty());
    assert_eq!(software_names(&host), [WARP, None]);
    let software: Vec<_> = host.drawn.iter().map(|(_, d)| d.software).collect();
    assert_eq!(software, [true, false]);
}

#[test]
fn explicit_gpu_without_hardware_explains_instead_of_using_software() {
    let mut host = shader_host(RendererMode::Gpu);
    // Choosing another shader asks for hardware again.
    host.shaders_on_wake.push((1, Some(scene())));
    host.quit_after_wakes = 2;
    let (fake, log, _) = Fake::new(&[], &[]);
    let (events, mut run, mut devices) = start(fake);
    let opened = warp(&mut devices, Duration::ZERO);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(present(&run), (1, Rgb::BLACK), "the error wallpaper");
        run.shell.send.send(Event::Wake).unwrap();
        assert_eq!(present(&run), (1, Rgb::BLACK), "again, not the shader");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    assert!(log.lock().unwrap().opened.is_empty());
    assert_eq!(opened.get(), 0, "never silently WARP");
    assert_eq!(host.failed.len(), 2);
    for (_, message) in &host.failed {
        assert!(message.contains("no DirectX 12 or Vulkan hardware GPU"));
    }
    assert!(host.drawn.iter().all(|(_, d)| !d.software));
}

#[test]
fn missing_compute_names_both_reasons_and_is_not_probed_every_frame() {
    let mut host = shader_host(RendererMode::Auto);
    host.ticks_per_color = Some(1);
    let (mut fake, log, _) = Fake::new(&[Api::Dx12], &[]);
    fake.shader_errors = vec![Failure::Unsupported(
        "this GPU can't run compute shaders".into(),
    )];
    let (events, mut run, mut devices) = start(fake);
    let opened = no_warp(&mut devices);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        assert_eq!(run.shell.handle(), Request::Release(2));
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Gdi));
        for _ in 0..3 {
            assert_eq!(present(&run).0, 1, "the error wallpaper keeps playing");
        }
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    assert_eq!(log.lock().unwrap().draws.len(), 1);
    assert_eq!(opened.get(), 1);
    let [(1, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("can't run compute shaders"), "{message}");
    assert!(message.contains("WARP did not start"), "{message}");
    assert!(host.adapters.iter().all(|a| a.software.is_none()));
}

#[test]
fn explicit_gpu_without_compute_fails_the_shader_but_keeps_the_gpu() {
    let mut host = shader_host(RendererMode::Gpu);
    let (mut fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    fake.shader_errors = vec![Failure::Unsupported(
        "this GPU can't run compute shaders".into(),
    )];
    let (events, mut run, mut devices) = start(fake);
    let opened = warp(&mut devices, Duration::ZERO);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        // The error wallpaper is a grid, which this GPU still draws.
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(run.shell.requests.try_recv().is_err(), "same window");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    assert_eq!(opened.get(), 0);
    assert_eq!(log.lock().unwrap().opened.len(), 1);
    assert_eq!(host.failed.len(), 1);
}

#[test]
fn a_shader_the_gpu_rejects_only_fails_its_own_screen() {
    let mut host = shader_host(RendererMode::Gpu);
    host.shaders.insert(2, scene());
    host.ticks_per_color = Some(1);
    let (mut fake, _, presented) = Fake::new(&[Api::Dx12], &[]);
    fake.shader_errors = vec![Failure::Shader("the GPU rejected the shader".into())];
    let (events, mut run, mut devices) = start(fake);
    warp(&mut devices, Duration::ZERO);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![
            display("a", 0, 1920, 96),
            display("b", 1920, 1920, 96),
        ]);
        run.shell.handle();
        run.shell.handle();
        let mut seen = BTreeSet::new();
        while seen.len() < 2 {
            seen.insert(presented.recv_timeout(Duration::from_secs(5)).unwrap().0);
        }
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    let [(failed, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("rejected"));
    let others: Vec<_> = host.shaders.keys().filter(|id| *id != failed).collect();
    assert_eq!(others.len(), 1, "the other shader still plays");
}

#[test]
fn another_screens_software_shader_is_not_charged_to_a_frame_in_flight() {
    // Screen 1 is drawn first, so its still is in flight meanwhile.
    let mut host = still();
    host.shaders.insert(2, scene());
    let (fake, _, _) = Fake::new(&[], &[]);
    let (events, mut run, mut devices) = start(fake);
    warp(&mut devices, Duration::from_millis(40));
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![
            display("a", 0, 1920, 96),
            display("b", 1920, 1920, 96),
        ]);
        // Both canvases are with the shell before either comes back.
        let frames: Vec<_> = (0..2)
            .map(|_| {
                run.frames
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap()
                    .unwrap()
            })
            .collect();
        assert_eq!([frames[0].id, frames[1].id], [1, 2]);
        for frame in frames {
            run.shell.send.send(Event::Returned(frame, true)).unwrap();
        }
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    let cost: BTreeMap<_, _> = host.drawn.iter().map(|(id, d)| (*id, d.cpu)).collect();
    assert_eq!(cost[&1], Duration::ZERO);
    assert_eq!(cost[&2], Duration::from_millis(40));
}

#[test]
fn cpu_time_of_software_worker_threads_counts() {
    /// Draws on two threads of its own, like WARP and lavapipe.
    struct Workers;
    const EACH: Duration = Duration::from_millis(60);
    impl Compute for Workers {
        fn draw(&mut self, _: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
            let until = process::cpu_time().unwrap() + EACH * 2;
            std::thread::scope(|s| {
                for _ in 0..2 {
                    s.spawn(|| while process::cpu_time().unwrap() < until {});
                }
            });
            Ok(Grid::new(
                frame.size.cols as usize,
                frame.size.rows as usize,
                Cell::blank(TINT, TINT),
            ))
        }
        fn check(&self) -> Result<(), String> {
            Ok(())
        }
        fn is_software(&self) -> bool {
            true
        }
        fn adapter(&self) -> AdapterId {
            AdapterId {
                name: "Workers".into(),
                backend: wgpu::Backend::Noop,
                class: wgpu::DeviceType::Cpu,
            }
        }
    }
    if process::cpu_time().is_none() {
        return;
    }
    let mut host = shader_host(RendererMode::Cpu);
    let (fake, _, _) = Fake::new(&[], &[]);
    let (events, mut run, mut devices) = start(fake);
    devices.software = SharedDevice::with(AdapterChoice::Software, |_, _| Ok(Box::new(Workers)));
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        present(&run);
        run.shell.quit();
    });
    serve_with(&mut host, events, None, devices);
    shell.join().unwrap();
    let (_, drawn) = host.drawn.last().unwrap();
    assert!(drawn.software && drawn.cpu >= EACH * 2, "{drawn:?}");
}

/// The whole software path with the machine's real adapter: WARP on
/// Windows, lavapipe on Linux. Prints which one ran;
/// `ASCIIMURAL_REQUIRE_GPU_TEST=software` fails instead of skipping.
#[test]
fn the_real_software_adapter_draws_through_the_host_loop() {
    let mut host = shader_host(RendererMode::Cpu);
    let (fake, _, _) = Fake::new(&[], &[]);
    let (events, mut run, devices) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        let (_, color) = present(&run);
        run.shell.quit();
        color
    });
    serve_with(&mut host, events, None, devices);
    let color = shell.join().unwrap();
    if let [(_, reason)] = host.failed.as_slice() {
        let required = std::env::var("ASCIIMURAL_REQUIRE_GPU_TEST").as_deref() == Ok("software");
        assert!(!required && reason.contains("no software"), "{reason}");
        eprintln!("software shader playback: skipped, {reason}");
        return;
    }
    assert_eq!(color, TINT);
    let adapter = host.adapters[0].software.as_ref().unwrap().to_string();
    eprintln!("software shader playback: {adapter}");
    assert!(adapter.ends_with("software)"));
    if cfg!(windows) && std::env::var("WGPU_BACKEND").as_deref() == Ok("dx12") {
        assert!(adapter.contains("Dx12"), "{adapter}");
    }
    assert!(host.drawn.last().unwrap().1.software);
}
