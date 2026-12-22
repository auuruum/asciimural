//! The GPU presentation path through the same Host loop, with a fake
//! device backend and a simulated shell thread.

use asciimural_shader::{AdapterId, Kinds, Offer, explain};

use super::super::graphics::{
    Api, Failure, Graphics, Kept, Kind, Lost, NO_HARDWARE, NativeWindow, Shown,
};
use super::super::topology::Attach;
use super::*;

/// What the fake device backend was asked to do.
#[derive(Default)]
pub(super) struct Log {
    pub opened: Vec<(ScreenId, Api, NativeWindow)>,
    pub closed: Vec<ScreenId>,
    /// How often adapters were looked for.
    pub probes: usize,
    /// The last grid each swapchain showed.
    pub grids: BTreeMap<ScreenId, Grid>,
    pub draws: Vec<(ScreenId, (u32, u32), bool)>,
    /// Device failure to report on the next check.
    pub fail: Option<String>,
    /// The next draw loses its device.
    pub hang: bool,
    /// Every device is lost on the second frame of a swapchain.
    pub keeps_hanging: bool,
    /// Every window is lost on the second frame of its swapchain.
    pub keeps_closing: bool,
    /// Windows that Explorer closes before their swapchain opens.
    pub vanish: usize,
    /// Report this many unavailable swapchain images.
    pub later: usize,
    /// Every screen is larger than the GPU allows.
    pub too_big: bool,
    /// No adapter can be found for now.
    pub absent: bool,
    /// Which adapter presents on a screen; 0 unless set.
    pub adapter: BTreeMap<ScreenId, u32>,
    /// The computer's GPUs, when a test cares which one is used. They are
    /// chosen by the real policy.
    pub gpus: Vec<Offer>,
    /// GPUs that can't present on a screen.
    pub blind: BTreeSet<(ScreenId, String)>,
    /// What each screen asked for, every time a GPU was looked for.
    pub requests: Vec<GpuRequest>,
    /// Adapters whose lost device still has swapchains.
    pub dead: BTreeSet<u32>,
}

impl Log {
    fn adapter(&self, id: ScreenId) -> u32 {
        self.adapter.get(&id).copied().unwrap_or(0)
    }

    /// The GPU of `self.gpus` for `request` on a screen, if one is known.
    fn choose(&self, request: &GpuRequest, id: Option<ScreenId>) -> Result<String, String> {
        let mut offers = self.gpus.clone();
        for offer in &mut offers {
            let blind = |id| self.blind.contains(&(id, offer.info.name.clone()));
            offer.presents = !id.is_some_and(blind);
        }
        match Kinds::default().choose(&offers, request) {
            Ok(order) => Ok(offers[order[0]].info.name.clone()),
            Err(e) => Err(explain(&[("Fake", e)])),
        }
    }
}

/// The last frame a fake swapchain shows, and its size.
type Image = Option<(Kept, (u32, u32))>;
/// A screen and the size of a frame it presented.
pub(super) type Presented = (ScreenId, (u32, u32));

pub(super) struct Fake {
    apis: Vec<Api>,
    /// APIs whose surfaces can't present on any window.
    refuse: Vec<Api>,
    log: Arc<Mutex<Log>>,
    open: BTreeMap<ScreenId, (Api, Image)>,
    /// The GPU each screen got, when the test names them.
    on: BTreeMap<ScreenId, String>,
    presented: mpsc::Sender<Presented>,
    /// For each window opened in turn, how many draws lose its surface.
    lost: Vec<usize>,
    lost_now: usize,
    /// Swapchains that were drawn to.
    used: BTreeMap<ScreenId, bool>,
    /// How each shader frame in turn fails.
    pub shader_errors: Vec<Failure>,
}

impl Fake {
    pub fn new(apis: &[Api], refuse: &[Api]) -> (Self, Arc<Mutex<Log>>, mpsc::Receiver<Presented>) {
        let log = Arc::new(Mutex::new(Log::default()));
        let (presented, receive) = mpsc::channel();
        (
            Self {
                apis: apis.to_vec(),
                refuse: refuse.to_vec(),
                log: Arc::clone(&log),
                open: BTreeMap::new(),
                on: BTreeMap::new(),
                presented,
                lost: Vec::new(),
                lost_now: 0,
                used: BTreeMap::new(),
                shader_errors: Vec::new(),
            },
            log,
            receive,
        )
    }
}

impl Graphics for Fake {
    fn next_api(&mut self, request: &GpuRequest, tried: &[Api]) -> Result<Api, String> {
        let mut log = self.log.lock().unwrap();
        log.probes += 1;
        log.requests.push(request.clone());
        if log.absent {
            return Err(NO_HARDWARE.into());
        }
        if !log.gpus.is_empty() {
            log.choose(request, None)?;
        }
        let mut apis = self.apis.iter().copied();
        apis.find(|api| !tried.contains(api))
            .ok_or_else(|| NO_HARDWARE.into())
    }
    fn open(
        &mut self,
        id: ScreenId,
        api: Api,
        request: &GpuRequest,
        window: NativeWindow,
    ) -> Result<(), Failure> {
        assert_eq!(window.kind, api.window(), "{api:?} needs its own window");
        assert!(!self.open.contains_key(&id), "one swapchain per screen");
        let mut log = self.log.lock().unwrap();
        // DirectX returns the lost device until nothing uses it any more.
        let adapter = log.adapter(id);
        assert!(!log.dead.contains(&adapter), "reopened a lost device");
        log.opened.push((id, api, window));
        if log.vanish > 0 {
            log.vanish -= 1;
            return Err(Failure::Surface("the window is gone".into()));
        }
        if !log.gpus.is_empty() {
            let gpu = log.choose(request, Some(id)).map_err(Failure::Device)?;
            self.on.insert(id, gpu);
        }
        drop(log);
        if self.refuse.contains(&api) {
            return Err(Failure::Device(format!(
                "{} can't present here",
                api.name()
            )));
        }
        self.open.insert(id, (api, None));
        self.lost_now = if self.lost.is_empty() {
            0
        } else {
            self.lost.remove(0)
        };
        Ok(())
    }
    fn draw(
        &mut self,
        id: ScreenId,
        frame: &Frame<'_>,
        size: (u32, u32),
        force: bool,
    ) -> Result<Shown, Failure> {
        assert!(size.0 > 0 && size.1 > 0, "a swapchain without pixels");
        let mut log = self.log.lock().unwrap();
        log.draws.push((id, size, force));
        let adapter = log.adapter(id);
        let used = std::mem::replace(self.used.entry(id).or_default(), true);
        if std::mem::take(&mut log.hang) || (log.keeps_hanging && used) {
            log.dead.insert(adapter);
        }
        if log.dead.contains(&adapter) {
            return Err(Failure::Device("GPU device lost: hung".into()));
        }
        if log.keeps_closing && used {
            return Err(Failure::Surface("surface lost".into()));
        }
        if log.too_big {
            return Err(Failure::Unsupported("exceeds the texture limit".into()));
        }
        if log.later > 0 {
            log.later -= 1;
            return Ok(Shown::Later);
        }
        drop(log);
        let (_, shown) = self.open.get_mut(&id).expect("draw on an open swapchain");
        let grid = match &frame.picture {
            Picture::Grid(grid) => *grid,
            // Shader frames are always new.
            Picture::Shader(_) if self.shader_errors.is_empty() => {
                let _ = self.presented.send((id, size));
                return Ok(Shown::Presented);
            }
            Picture::Shader(_) => return Err(self.shader_errors.remove(0)),
        };
        if self.lost_now > 0 {
            self.lost_now -= 1;
            return Err(Failure::Surface("surface lost".into()));
        }
        let image = Kept {
            grid: grid.clone(),
            placement: frame.placement,
            background: frame.background,
        };
        if !force && shown.as_ref() == Some(&(image.clone(), size)) {
            return Ok(Shown::Unchanged);
        }
        *shown = Some((image, size));
        self.log.lock().unwrap().grids.insert(id, grid.clone());
        let _ = self.presented.send((id, size));
        Ok(Shown::Presented)
    }
    fn gpu_time(&mut self, id: ScreenId) -> Option<Duration> {
        let shader = self.open.get(&id)?.1.is_none();
        shader.then_some(Duration::from_micros(700))
    }
    fn close(&mut self, id: ScreenId) -> Option<Kept> {
        self.used.remove(&id);
        let (_, image) = self.open.remove(&id)?;
        self.log.lock().unwrap().closed.push(id);
        Some(image?.0)
    }
    fn failures(&mut self) -> Vec<Lost> {
        let mut log = self.log.lock().unwrap();
        let dead = std::mem::take(&mut log.dead);
        let all = log.fail.take();
        let ids = self.open.keys().copied();
        let lost = |id: &ScreenId| all.is_some() || dead.contains(&log.adapter(*id));
        let ids: Vec<_> = ids.filter(lost).collect();
        drop(log);
        let error = all.unwrap_or_else(|| "GPU device lost: hung".into());
        ids.into_iter()
            .map(|id| Lost {
                id,
                error: error.clone(),
                kept: self.close(id),
            })
            .collect()
    }
    fn adapter(&self, id: ScreenId) -> Option<AdapterId> {
        let (api, _) = self.open.get(&id)?;
        let named = self.on.get(&id).cloned();
        Some(AdapterId {
            name: named.unwrap_or_else(|| format!("Fake {}", api.name())),
            backend: match api {
                Api::Dx12 => wgpu::Backend::Dx12,
                Api::Vulkan => wgpu::Backend::Vulkan,
            },
            class: wgpu::DeviceType::DiscreteGpu,
        })
    }
    fn adapters(&self) -> Adapters {
        let mut names: Vec<_> = self
            .open
            .values()
            .map(|(api, _)| format!("Fake {}", api.name()))
            .collect();
        names.sort();
        names.dedup();
        Adapters {
            gpu: (!names.is_empty()).then(|| names.join(", ")),
            gpu_memory: u64::from(!names.is_empty()),
            software: None,
        }
    }
    fn video_memory(&self, id: ScreenId) -> u64 {
        if self.open.contains_key(&id) { 7 } else { 0 }
    }
}

/// A window the simulated shell attached.
pub(super) struct Win(NativeWindow);

impl Attach for Win {
    fn announce(&mut self) -> NativeWindow {
        self.0
    }
}

/// The shell thread's side of the protocol, without Explorer.
pub(super) struct Shell {
    pub send: mpsc::Sender<Event>,
    pub requests: mpsc::Receiver<Request>,
    outputs: Outputs<Win>,
    kinds: BTreeMap<ScreenId, Kind>,
    next_hwnd: usize,
    paths: Vec<DisplayPath>,
    released: Vec<usize>,
}

impl Shell {
    pub fn sync(&mut self, paths: Vec<DisplayPath>) {
        self.paths = paths.clone();
        let kinds = &self.kinds;
        let next = &mut self.next_hwnd;
        self.outputs
            .sync(
                paths,
                &self.send,
                |id| {
                    *next += 1;
                    Ok(Win(NativeWindow {
                        hwnd: *next,
                        kind: kinds.get(&id).copied().unwrap_or(Kind::Gdi),
                    }))
                },
                |_, _| Ok(()),
            )
            .unwrap();
    }

    /// Handles the next request the way the shell thread does.
    pub fn handle(&mut self) -> Request {
        let request = self.requests.recv_timeout(Duration::from_secs(5)).unwrap();
        match request {
            Request::Window(id, kind) => {
                self.kinds.insert(id, kind);
                let view = self.outputs.views.get_mut(&id).unwrap();
                if view.surface.as_ref().is_some_and(|w| w.0.kind != kind) {
                    view.detach(&self.send).unwrap();
                    self.sync(self.paths.clone());
                }
            }
            Request::Release(hwnd) => self.released.push(hwnd),
            Request::Replace(id) => {
                let view = self.outputs.views.get_mut(&id).unwrap();
                if view.surface.is_some() {
                    view.detach(&self.send).unwrap();
                    self.sync(self.paths.clone());
                }
            }
        }
        request
    }

    pub fn quit(&self) {
        self.send.send(Event::Wake).unwrap();
    }
}

pub(super) struct Run {
    pub shell: Shell,
    pub frames: mpsc::Receiver<Option<Submission>>,
}

/// A Host loop with `graphics`, and the channels of its shell.
pub(super) fn start(graphics: Fake) -> (mpsc::Receiver<Event>, Run, Devices) {
    let (send, events) = mpsc::channel();
    let (frames, frames_out) = mpsc::channel();
    let (requests, requests_out) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests,
        wake: Box::new(|| true),
    }))
    .unwrap();
    (
        events,
        Run {
            shell: Shell {
                send,
                requests: requests_out,
                outputs: Outputs::default(),
                kinds: BTreeMap::new(),
                next_hwnd: 0,
                paths: Vec::new(),
                released: Vec::new(),
            },
            frames: frames_out,
        },
        Devices::new(Box::new(graphics)),
    )
}

fn gpu_host() -> Still {
    let mut host = still();
    host.mode = RendererMode::Gpu;
    host
}

#[test]
fn explicit_gpu_presents_on_a_fresh_dx12_window_and_reports_the_adapter() {
    let mut host = gpu_host();
    let (fake, log, presented) = Fake::new(&[Api::Dx12, Api::Vulkan], &[]);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        assert_eq!(
            presented.recv_timeout(Duration::from_secs(5)).unwrap(),
            (1, (1920, 1080))
        );
        assert!(run.frames.try_recv().is_err(), "nothing went through GDI");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    let log = log.lock().unwrap();
    let dxgi = NativeWindow {
        hwnd: 2,
        kind: Kind::Dxgi,
    };
    assert_eq!(log.opened, [(1, Api::Dx12, dxgi)]);
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Gpu))));
    assert_eq!(
        host.adapters.last().and_then(|a| a.gpu.as_deref()),
        Some("Fake DirectX 12")
    );
    let (_, drawn) = host.drawn.last().unwrap();
    assert!(drawn.presented);
    assert_eq!(drawn.video_memory, 7);
    assert!(host.failed.is_empty());
}

#[test]
fn a_dx12_surface_failure_falls_back_to_vulkan_on_a_fresh_window() {
    let mut host = gpu_host();
    let (fake, log, presented) = Fake::new(&[Api::Dx12, Api::Vulkan], &[Api::Dx12]);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        // The flip-model window is never reused for Vulkan.
        assert_eq!(run.shell.handle(), Request::Release(2));
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Vulkan));
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    let log = log.lock().unwrap();
    let opened: Vec<_> = log.opened.iter().map(|(_, api, w)| (*api, *w)).collect();
    assert_eq!(
        opened,
        [
            (
                Api::Dx12,
                NativeWindow {
                    hwnd: 2,
                    kind: Kind::Dxgi
                }
            ),
            (
                Api::Vulkan,
                NativeWindow {
                    hwnd: 3,
                    kind: Kind::Vulkan
                }
            ),
        ]
    );
    assert_eq!(
        host.adapters.last().and_then(|a| a.gpu.as_deref()),
        Some("Fake Vulkan")
    );
    assert!(host.failed.is_empty());
}

#[test]
fn without_hardware_explicit_gpu_explains_why_and_keeps_the_screen_on_gdi() {
    let mut host = gpu_host();
    let (fake, log, _) = Fake::new(&[], &[]);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        let frame = run
            .frames
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(frame.canvas.width(), 1920);
        run.shell.send.send(Event::Returned(frame, true)).unwrap();
        assert!(run.shell.requests.try_recv().is_err(), "no GPU window");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    assert!(log.lock().unwrap().opened.is_empty());
    let [(1, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("no DirectX 12 or Vulkan hardware GPU"));
    assert!(message.contains("Choose CPU or Auto"));
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Cpu))));
    assert_eq!(host.shown, 1);
}

#[test]
fn a_static_gpu_screen_idles_through_damage_and_redraws_once_at_a_new_size() {
    let mut host = gpu_host();
    let (fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        run.shell.handle();
        assert_eq!(
            presented.recv_timeout(Duration::from_secs(5)).unwrap().1,
            (1920, 1080)
        );
        // Explorer damage doesn't touch a swapchain's image.
        run.shell.send.send(Event::Invalidate(1)).unwrap();
        assert!(presented.recv_timeout(Duration::from_millis(100)).is_err());
        // Mixed DPI: a rescale changes the source size, never the window.
        run.shell.sync(vec![display("a", 0, 2560, 144)]);
        assert_eq!(
            presented.recv_timeout(Duration::from_secs(5)).unwrap().1,
            (2560, 1080)
        );
        assert!(presented.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(run.shell.requests.try_recv().is_err(), "same window");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    let log = log.lock().unwrap();
    assert_eq!(log.opened.len(), 1);
    assert_eq!(
        log.draws,
        [(1, (1920, 1080), true), (1, (2560, 1080), true)],
        "zero submissions while idle"
    );
}

#[test]
fn switching_back_to_cpu_closes_the_swapchain_before_releasing_its_window() {
    let mut host = gpu_host();
    host.quit_after_wakes = 2;
    host.modes_on_wake.push(RendererMode::Cpu);
    let (fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    let closed = Arc::clone(&log);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        run.shell.handle();
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        // The user picks the CPU renderer for this screen.
        run.shell.send.send(Event::Wake).unwrap();
        assert_eq!(run.shell.handle(), Request::Release(2));
        assert_eq!(closed.lock().unwrap().closed, [1], "closed before release");
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Gdi));
        let frame = run
            .frames
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(frame.attachment, 2, "a fresh GDI window");
        run.shell.send.send(Event::Returned(frame, true)).unwrap();
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    assert_eq!(log.lock().unwrap().opened.len(), 1);
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Cpu))));
    assert!(host.adapters.last().unwrap().gpu.is_none());
    assert!(host.failed.is_empty());
    assert!(host.drawn.last().unwrap().1.presented);
}

#[test]
fn explorer_loss_closes_the_swapchain_then_reopens_on_the_replacement_window() {
    let mut host = gpu_host();
    let (fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        let paths = vec![display("a", 0, 1920, 96)];
        run.shell.sync(paths.clone());
        run.shell.handle();
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        let view = run.shell.outputs.views.get_mut(&1).unwrap();
        view.detach(&run.shell.send).unwrap();
        assert_eq!(run.shell.handle(), Request::Release(2));
        run.shell.sync(paths);
        // A static scene is redrawn on the new window.
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(run.shell.requests.try_recv().is_err());
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    let log = log.lock().unwrap();
    let windows: Vec<_> = log.opened.iter().map(|(_, _, w)| w.hwnd).collect();
    assert_eq!(windows, [2, 3]);
    assert_eq!(log.closed, [1, 1], "on loss, then at shutdown");
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Gpu))));
}

#[test]
fn an_unavailable_swapchain_image_is_retried_without_losing_the_frame() {
    let mut host = gpu_host();
    let (fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    log.lock().unwrap().later = 2;
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        run.shell.handle();
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        run.shell.quit();
    });
    let started = Instant::now();
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    assert!(started.elapsed() >= GPU_RETRY * 2);
    let forced: Vec<_> = log.lock().unwrap().draws.iter().map(|d| d.2).collect();
    assert_eq!(forced, [true, true, true]);
    assert_eq!(host.drawn.len(), 1);
}

#[test]
fn animated_gpu_screens_keep_their_own_refresh_pacing() {
    let mut host = gpu_host();
    host.ticks_per_color = Some(1);
    super::auto::play(&mut host, super::auto::dx12(), |desk| {
        let mut slow = display("slow", 1920, 1920, 96);
        slow.refresh_mhz = Some(20_000);
        desk.run.shell.sync(vec![display("a", 0, 1920, 96), slow]);
        desk.run.shell.handle();
        desk.run.shell.handle();
        let next = || desk.presented.recv_timeout(super::auto::WAIT).unwrap().0;
        let mut first = [next(), next()];
        first.sort_unstable();
        assert_eq!(first, [1, 2]);

        // Drive the real host loop with virtual time. A busy runner may
        // otherwise miss entire refresh intervals on the faster screen.
        let mut previous = 0;
        for (ms, screen) in [
            (17, 1),
            (34, 1),
            (50, 2),
            (51, 1),
            (68, 1),
            (85, 1),
            (100, 2),
        ] {
            desk.pass(Duration::from_millis(ms - previous));
            assert_eq!(next(), screen, "presentation at {ms} ms");
            previous = ms;
        }
    });
    let start = host.ticks[&1][0];
    for (id, expected) in [(1, &[0, 17, 34, 51, 68, 85][..]), (2, &[0, 50, 100][..])] {
        let ticks: Vec<_> = host.ticks[&id].iter().map(|&at| at - start).collect();
        let expected: Vec<_> = expected
            .iter()
            .copied()
            .map(Duration::from_millis)
            .collect();
        assert_eq!(ticks, expected, "screen {id}");
    }
}

#[test]
fn a_lost_surface_is_presented_again_on_a_fresh_window() {
    let mut host = gpu_host();
    host.ticks_per_color = Some(1);
    let (mut fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    // Explorer destroyed the window under an animation.
    fake.lost = vec![1];
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        assert_eq!(run.shell.handle(), Request::Release(2));
        assert_eq!(run.shell.handle(), Request::Replace(1));
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    let windows: Vec<_> = log
        .lock()
        .unwrap()
        .opened
        .iter()
        .map(|o| o.2.hwnd)
        .collect();
    assert_eq!(windows, [2, 3]);
    assert!(host.failed.is_empty());
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Gpu))));
}

#[test]
fn repeated_surface_losses_stop_retrying_and_explain_why() {
    let mut host = gpu_host();
    let (mut fake, log, _) = Fake::new(&[Api::Dx12], &[]);
    fake.lost = vec![1, 1, 1];
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Dxgi));
        for hwnd in [2, 3] {
            assert_eq!(run.shell.handle(), Request::Release(hwnd));
            assert_eq!(run.shell.handle(), Request::Replace(1));
        }
        assert_eq!(run.shell.handle(), Request::Release(4));
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Gdi));
        let frame = run
            .frames
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        run.shell.send.send(Event::Returned(frame, true)).unwrap();
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    assert_eq!(log.lock().unwrap().opened.len(), 3);
    let [(1, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("surface lost"), "{message}");
}
