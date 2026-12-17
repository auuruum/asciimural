//! The GPU presentation path through the same Host loop, with a fake
//! device backend and a simulated shell thread.

use super::super::graphics::{Api, Failure, Graphics, Kept, Kind, Lost, NativeWindow, Shown};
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
    presented: mpsc::Sender<Presented>,
    /// Report this many unavailable swapchain images first.
    later: usize,
    /// For each window opened in turn, how many draws lose its surface.
    lost: Vec<usize>,
    lost_now: usize,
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
                presented,
                later: 0,
                lost: Vec::new(),
                lost_now: 0,
                shader_errors: Vec::new(),
            },
            log,
            receive,
        )
    }
}

impl Graphics for Fake {
    fn next_api(&mut self, tried: &[Api]) -> Option<Api> {
        self.log.lock().unwrap().probes += 1;
        self.apis.iter().copied().find(|api| !tried.contains(api))
    }
    fn open(&mut self, id: ScreenId, api: Api, window: NativeWindow) -> Result<(), String> {
        assert_eq!(window.kind, api.window(), "{api:?} needs its own window");
        assert!(!self.open.contains_key(&id), "one swapchain per screen");
        self.log.lock().unwrap().opened.push((id, api, window));
        if self.refuse.contains(&api) {
            return Err(format!("{} can't present here", api.name()));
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
        let (_, shown) = self.open.get_mut(&id).expect("draw on an open swapchain");
        self.log.lock().unwrap().draws.push((id, size, force));
        let grid = match &frame.picture {
            Picture::Grid(grid) => *grid,
            // Shader frames are always new.
            Picture::Shader(_) if self.shader_errors.is_empty() => {
                let _ = self.presented.send((id, size));
                return Ok(Shown::Presented);
            }
            Picture::Shader(_) => return Err(self.shader_errors.remove(0)),
        };
        if self.later > 0 {
            self.later -= 1;
            return Ok(Shown::Later);
        }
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
        let (_, image) = self.open.remove(&id)?;
        self.log.lock().unwrap().closed.push(id);
        Some(image?.0)
    }
    fn failures(&mut self) -> Vec<Lost> {
        let Some(reason) = self.log.lock().unwrap().fail.take() else {
            return Vec::new();
        };
        let ids: Vec<_> = self.open.keys().copied().collect();
        ids.into_iter()
            .map(|id| Lost {
                id,
                error: reason.clone(),
                kept: self.close(id),
            })
            .collect()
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
fn a_failed_device_shows_the_reason_on_gdi_and_is_not_retried_every_frame() {
    let mut host = gpu_host();
    host.ticks_per_color = Some(1);
    host.quit_after_wakes = 2;
    let (fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    let fail = Arc::clone(&log);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        run.shell.sync(vec![display("a", 0, 1920, 96)]);
        run.shell.handle();
        presented.recv_timeout(Duration::from_secs(5)).unwrap();
        // The device callback wakes the loop.
        fail.lock().unwrap().fail = Some("GPU device lost: hung".into());
        run.shell.send.send(Event::Wake).unwrap();
        assert_eq!(run.shell.handle(), Request::Release(2));
        assert_eq!(run.shell.handle(), Request::Window(1, Kind::Gdi));
        for _ in 0..3 {
            let frame = run
                .frames
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            run.shell.send.send(Event::Returned(frame, true)).unwrap();
        }
        assert!(run.shell.requests.try_recv().is_err(), "no new GPU attempt");
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    assert_eq!(log.lock().unwrap().opened.len(), 1);
    let [(1, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("GPU device lost: hung"));
    assert!(host.adapters.last().unwrap().gpu.is_none());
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
    let (mut fake, log, presented) = Fake::new(&[Api::Dx12], &[]);
    fake.later = 2;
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
    let (fake, _, presented) = Fake::new(&[Api::Dx12], &[]);
    let (events, mut run, graphics) = start(fake);
    let shell = std::thread::spawn(move || {
        let mut slow = display("slow", 1920, 1920, 96);
        slow.refresh_mhz = Some(20_000);
        run.shell.sync(vec![display("a", 0, 1920, 96), slow]);
        run.shell.handle();
        run.shell.handle();
        let mut count = BTreeMap::<ScreenId, usize>::new();
        while count.values().filter(|&&n| n >= 3).count() < 2 {
            let (id, _) = presented.recv_timeout(Duration::from_secs(5)).unwrap();
            *count.entry(id).or_default() += 1;
        }
        run.shell.quit();
    });
    serve_with(&mut host, events, None, graphics);
    shell.join().unwrap();
    let slow = host.screens.values().find(|s| !s.primary).unwrap().id;
    for (id, ticks) in &host.ticks {
        let minimum = if *id == slow {
            Duration::from_millis(50)
        } else {
            Duration::from_micros(16_683)
        };
        assert!(ticks.windows(2).all(|pair| pair[1] - pair[0] >= minimum));
    }
    let fast = host.ticks.iter().find(|(id, _)| **id != slow).unwrap().1;
    assert!(
        fast.len() > host.ticks[&slow].len(),
        "the slow screen didn't hold back the fast one"
    );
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
