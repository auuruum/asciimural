//! `auto` for wallpapers that aren't shaders, through the same Host loop:
//! screens move to the GPU when the CPU gets expensive and back when idle.
//! The shell's copies and a clock only the test advances set every cost.

use super::super::graphics::{Api, Kind};
use super::gpu::{Fake, Log, Presented, Run, start};
use super::*;

/// Time between frames: 20 fps, so 1 ms per frame is 2% of a core.
pub(super) const FRAME: Duration = Duration::from_millis(50);
pub(super) const LIGHT: Duration = Duration::from_micros(1_000);
pub(super) const HEAVY: Duration = Duration::from_micros(1_100);
/// Frames that complete the first measurement: one opens the window.
const WINDOW: usize = 61;
pub(super) const WAIT: Duration = Duration::from_secs(10);
/// Long enough for a loop that has something to do to do it.
const QUIET: Duration = Duration::from_millis(60);

#[derive(Clone)]
pub(super) struct Clock(Arc<Mutex<Instant>>);

impl Clock {
    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
}

/// The shell's side of a test, on its own thread.
pub(super) struct Desk {
    pub run: Run,
    pub clock: Clock,
    pub log: Arc<Mutex<Log>>,
    pub presented: mpsc::Receiver<Presented>,
    pub resting: Arc<Mutex<BTreeMap<ScreenId, Rest>>>,
}

impl Desk {
    pub fn screens(&mut self, n: i32) {
        let displays = (0..n).map(|i| {
            let mut d = display(&format!("{i}"), i * 8, 8, 96);
            d.pixels.height = 8;
            d
        });
        self.run.shell.sync(displays.collect());
    }

    pub fn frame(&self) -> Submission {
        self.run.frames.recv_timeout(WAIT).unwrap().unwrap()
    }

    /// The next frame once its refresh interval passed.
    pub fn next(&self) -> Submission {
        self.pass(FRAME);
        self.frame()
    }

    /// Copies a frame, taking `cost`, and returns the color it showed.
    pub fn copy(&self, mut frame: Submission, cost: Duration) -> Rgb {
        let color = frame.canvas.get(4, 4);
        frame.copied = cost;
        self.run
            .shell
            .send
            .send(Event::Returned(frame, true))
            .unwrap();
        color
    }

    /// One frame on each of `screens` CPU screens, with a cost per screen.
    pub fn round(&self, screens: usize, cost: impl Fn(ScreenId) -> Duration) {
        let frames: Vec<_> = (0..screens).map(|_| self.frame()).collect();
        let ids: BTreeSet<_> = frames.iter().map(|f| f.id).collect();
        assert_eq!(ids.len(), screens, "one frame in flight per screen");
        self.clock.advance(FRAME);
        for frame in frames {
            let cost = cost(frame.id);
            self.copy(frame, cost);
        }
    }

    /// Moves every one of `screens` to the GPU.
    pub fn promote(&mut self, screens: usize) {
        for _ in 0..WINDOW {
            self.round(screens, |_| HEAVY);
        }
        let mut open = BTreeSet::new();
        for _ in 0..screens {
            let Request::Window(id, Kind::Dxgi) = self.run.shell.handle() else {
                panic!("expected a DirectX 12 window")
            };
            open.insert(id);
        }
        while !open.is_empty() {
            open.remove(&self.presented.recv_timeout(WAIT).unwrap().0);
        }
    }

    /// Lets time pass and the loop notice.
    pub fn pass(&self, time: Duration) {
        self.clock.advance(time);
        self.run.shell.send.send(Event::Invalidate(99)).unwrap();
    }

    pub fn rest(&self, id: ScreenId, rest: Rest) {
        self.resting.lock().unwrap().insert(id, rest);
    }

    pub fn quiet(&self) {
        std::thread::sleep(QUIET);
        assert!(self.run.frames.try_recv().is_err(), "a GDI frame");
        let request = self.run.shell.requests.try_recv();
        assert!(request.is_err(), "{request:?}");
    }

    /// Waits for a swapchain frame on `id` drawn after this call.
    pub fn presents(&self, id: ScreenId) {
        while self.presented.try_recv().is_ok() {}
        self.clock.advance(FRAME);
        while self.presented.recv_timeout(WAIT).unwrap().0 != id {}
    }

    /// The next requests give back a GPU window for a GDI one.
    pub fn back_to_gdi(&mut self, id: ScreenId) {
        assert!(matches!(self.run.shell.handle(), Request::Release(_)));
        assert_eq!(self.run.shell.handle(), Request::Window(id, Kind::Gdi));
    }
}

pub(super) fn auto() -> Still {
    let mut host = still();
    host.mode = RendererMode::Auto;
    host.ticks_per_color = Some(1);
    host
}

pub(super) fn play(
    host: &mut Still,
    fake: (Fake, Arc<Mutex<Log>>, mpsc::Receiver<Presented>),
    shell: impl FnOnce(&mut Desk) + Send + 'static,
) -> Arc<Mutex<Log>> {
    play_on(host, fake, |_| {}, shell)
}

/// Like [`play`], after `setup` changed the devices.
pub(super) fn play_on(
    host: &mut Still,
    (fake, log, presented): (Fake, Arc<Mutex<Log>>, mpsc::Receiver<Presented>),
    setup: impl FnOnce(&mut Devices),
    shell: impl FnOnce(&mut Desk) + Send + 'static,
) -> Arc<Mutex<Log>> {
    let (events, run, mut devices) = start(fake);
    setup(&mut devices);
    let clock = Clock(Arc::new(Mutex::new(Instant::now())));
    let time = clock.clone();
    devices.now = Box::new(move || time.now());
    let mut desk = Desk {
        run,
        clock,
        log: Arc::clone(&log),
        presented,
        resting: Arc::clone(&host.resting),
    };
    let shell = std::thread::spawn(move || {
        shell(&mut desk);
        desk.run.shell.quit();
    });
    serve_with(host, events, None, devices);
    shell.join().unwrap();
    log
}

pub(super) fn dx12() -> (Fake, Arc<Mutex<Log>>, mpsc::Receiver<Presented>) {
    Fake::new(&[Api::Dx12], &[])
}

#[test]
fn only_the_screen_above_two_percent_for_three_seconds_moves_to_the_gpu() {
    let mut host = auto();
    let cost = |id| if id == 2 { HEAVY } else { LIGHT };
    let log = play(&mut host, dx12(), move |desk| {
        desk.screens(2);
        // Both submit every frame until the window is complete.
        for _ in 0..WINDOW {
            desk.round(2, cost);
        }
        assert_eq!(
            desk.run.shell.handle(),
            Request::Window(2, Kind::Dxgi),
            "a fresh window"
        );
        desk.presents(2);
        // Exactly 2% stays on the CPU, however long it plays.
        for _ in 0..WINDOW * 3 {
            desk.round(1, cost);
        }
        assert!(desk.run.shell.requests.try_recv().is_err());
    });
    let log = log.lock().unwrap();
    assert_eq!(log.opened.len(), 1);
    assert_eq!(log.opened[0].0, 2);
    let changes = |id| {
        host.renderers
            .iter()
            .filter(move |r| r.0 == id)
            .map(|r| r.1)
    };
    assert!(changes(1).all(|r| r == Some(ActiveRenderer::Cpu)));
    assert_eq!(changes(2).next(), Some(Some(ActiveRenderer::Cpu)));
    assert_eq!(changes(2).next_back(), Some(Some(ActiveRenderer::Gpu)));
}

#[test]
fn idle_screens_leave_the_gpu_one_by_one_and_the_last_closes_the_device() {
    let mut host = auto();
    let log = play(&mut host, dx12(), |desk| {
        desk.screens(2);
        desk.promote(2);
        desk.rest(2, Rest::Static);
        desk.presents(1);
        desk.pass(Duration::from_secs(29));
        desk.presents(1);
        desk.quiet();
        // 30 seconds after its last frame, the still redraws once with GDI.
        desk.pass(Duration::from_secs(1));
        desk.back_to_gdi(2);
        let frame = desk.frame();
        assert_eq!(frame.id, 2);
        desk.copy(frame, HEAVY);
        desk.presents(1);
        desk.quiet();
        assert_eq!(desk.log.lock().unwrap().closed, [2], "the other plays on");
        desk.rest(1, Rest::Static);
        desk.pass(Duration::from_secs(31));
        desk.back_to_gdi(1);
        desk.copy(desk.frame(), LIGHT);
        // Busy again: back to the GPU for another measured reason.
        desk.resting.lock().unwrap().remove(&2);
        desk.pass(Duration::ZERO);
        desk.promote(1);
    });
    let opened: Vec<_> = log.lock().unwrap().opened.iter().map(|o| o.0).collect();
    assert_eq!(opened[2..], [2]);
    let gpu: Vec<_> = host.adapters.iter().map(|a| a.gpu.is_some()).collect();
    assert_eq!(gpu, [true, false, true], "open once for both, then again");
    assert!(host.failed.is_empty());
}

#[test]
fn a_paused_screen_keeps_its_picture_when_the_gpu_is_released() {
    let mut host = auto();
    play(&mut host, dx12(), |desk| {
        desk.screens(1);
        desk.promote(1);
        desk.rest(1, Rest::Paused);
        desk.pass(Duration::from_secs(31));
        desk.back_to_gdi(1);
        let showed = desk.log.lock().unwrap().grids[&1].cells()[0].bg;
        // A copy that missed its window isn't the end of the picture.
        let frame = desk.frame();
        assert_eq!(frame.canvas.get(4, 4), showed);
        let send = &desk.run.shell.send;
        send.send(Event::Returned(frame, false)).unwrap();
        let frame = desk.next();
        assert_eq!(desk.copy(frame, LIGHT), showed);
        desk.quiet();
    });
    let frames = host.ticks[&1].len();
    assert_eq!(
        frames + 1,
        host.drawn.len(),
        "one picture without the scene"
    );
}

#[test]
fn a_paused_screen_keeps_its_picture_through_an_explicit_change_both_ways() {
    let mut host = auto();
    host.mode = RendererMode::Cpu;
    host.modes_on_wake = vec![RendererMode::Gpu, RendererMode::Cpu];
    host.quit_after_wakes = 3;
    play(&mut host, dx12(), |desk| {
        desk.screens(1);
        desk.copy(desk.frame(), LIGHT);
        let frame = desk.next();
        desk.rest(1, Rest::Paused);
        let showed = desk.copy(frame, LIGHT);
        assert_eq!(showed, Rgb::new(255, 0, 0));
        desk.run.shell.quit();
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Dxgi));
        desk.pass(FRAME);
        desk.presented.recv_timeout(WAIT).unwrap();
        assert_eq!(desk.log.lock().unwrap().grids[&1].cells()[0].bg, showed);
        desk.run.shell.quit();
        desk.back_to_gdi(1);
        assert_eq!(desk.copy(desk.next(), LIGHT), showed);
        desk.quiet();
    });
    assert_eq!(host.ticks[&1].len(), 2);
}

#[test]
fn a_failed_promotion_keeps_playing_on_the_cpu_and_is_not_tried_again() {
    let mut host = auto();
    host.modes_on_wake = vec![RendererMode::Cpu, RendererMode::Auto];
    host.quit_after_wakes = 3;
    let fake = Fake::new(&[Api::Dx12, Api::Vulkan], &[Api::Dx12, Api::Vulkan]);
    play(&mut host, fake, |desk| {
        desk.screens(1);
        let fail = |desk: &mut Desk| {
            for _ in 0..WINDOW {
                desk.round(1, |_| HEAVY);
            }
            assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Dxgi));
            assert!(matches!(desk.run.shell.handle(), Request::Release(_)));
            assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Vulkan));
            desk.back_to_gdi(1);
        };
        fail(desk);
        let probes = desk.log.lock().unwrap().probes;
        for _ in 0..WINDOW * 4 {
            desk.round(1, |_| HEAVY);
        }
        assert!(desk.run.shell.requests.try_recv().is_err());
        assert_eq!(desk.log.lock().unwrap().probes, probes);
        // Choosing `auto` again asks again.
        desk.run.shell.quit();
        desk.run.shell.quit();
        fail(desk);
    });
    assert!(host.failed.is_empty(), "no error wallpaper");
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Cpu))));
}

#[test]
fn a_still_shows_again_after_its_promoted_device_fails() {
    let mut host = auto();
    host.quit_after_wakes = 2;
    play(&mut host, dx12(), |desk| {
        desk.screens(1);
        desk.promote(1);
        desk.rest(1, Rest::Paused);
        std::thread::sleep(QUIET);
        let showed = desk.log.lock().unwrap().grids[&1].cells()[0].bg;
        desk.log.lock().unwrap().fail = Some("GPU device lost: hung".into());
        desk.run.shell.quit();
        desk.back_to_gdi(1);
        assert_eq!(desk.copy(desk.next(), HEAVY), showed);
        desk.resting.lock().unwrap().clear();
        desk.pass(FRAME);
        for _ in 0..WINDOW * 2 {
            desk.round(1, |_| HEAVY);
        }
        assert!(desk.run.shell.requests.try_recv().is_err(), "not again");
    });
    assert!(host.failed.is_empty());
    assert!(host.adapters.last().unwrap().gpu.is_none());
}

#[test]
fn light_static_and_explicit_cpu_screens_never_look_for_a_gpu() {
    for (mode, cost) in [(RendererMode::Auto, LIGHT), (RendererMode::Cpu, HEAVY)] {
        let mut host = auto();
        host.mode = mode;
        // The scene's own work wouldn't get cheaper on a GPU.
        let scene = Arc::new(Mutex::new(None::<Clock>));
        let clock = Arc::clone(&scene);
        host.prepare = Box::new(move || {
            if let Some(clock) = &*clock.lock().unwrap() {
                clock.advance(HEAVY * 2);
            }
        });
        let log = play(&mut host, dx12(), move |desk| {
            *scene.lock().unwrap() = Some(desk.clock.clone());
            desk.screens(2);
            for _ in 0..WINDOW * 3 {
                desk.round(2, |_| cost);
            }
            let last = [desk.frame(), desk.frame()];
            desk.rest(1, Rest::Static);
            desk.rest(2, Rest::Static);
            last.into_iter().for_each(|frame| {
                desk.copy(frame, cost);
            });
            desk.pass(Duration::from_secs(60));
            desk.quiet();
        });
        assert_eq!(log.lock().unwrap().probes, 0, "{mode}");
        assert!(host.adapters.iter().all(|a| a.gpu.is_none()));
    }
}

#[test]
fn explicit_gpu_takes_over_a_promoted_screen_and_never_idles_out() {
    let mut host = auto();
    host.modes_on_wake = vec![RendererMode::Gpu, RendererMode::Auto];
    host.quit_after_wakes = 3;
    let log = play(&mut host, dx12(), |desk| {
        desk.screens(1);
        desk.promote(1);
        desk.run.shell.quit();
        desk.presents(1);
        desk.rest(1, Rest::Static);
        desk.pass(Duration::from_secs(600));
        desk.quiet();
        // `auto` starts over on the CPU.
        desk.run.shell.quit();
        desk.back_to_gdi(1);
        desk.copy(desk.frame(), LIGHT);
    });
    assert_eq!(log.lock().unwrap().opened.len(), 1, "the same swapchain");
}

#[test]
fn a_setting_changed_before_the_gpu_window_arrives_ends_on_gdi() {
    let mut host = auto();
    host.modes_on_wake = vec![RendererMode::Cpu];
    host.quit_after_wakes = 2;
    let log = play(&mut host, dx12(), |desk| {
        desk.screens(1);
        for _ in 0..WINDOW {
            desk.round(1, |_| HEAVY);
        }
        // Explorer is slow; the user picks the CPU renderer meanwhile.
        desk.run.shell.quit();
        std::thread::sleep(QUIET);
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Dxgi));
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Gdi));
        assert!(matches!(desk.run.shell.handle(), Request::Release(_)));
        desk.round(1, |_| HEAVY);
        desk.round(1, |_| HEAVY);
    });
    assert!(log.lock().unwrap().opened.is_empty());
    assert_eq!(host.renderers.last(), Some(&(1, Some(ActiveRenderer::Cpu))));
}

#[test]
fn a_still_is_drawn_in_full_when_its_canvas_was_given_up_meanwhile() {
    let mut host = auto();
    host.mode = RendererMode::Cpu;
    host.modes_on_wake = vec![RendererMode::Gpu, RendererMode::Cpu];
    host.quit_after_wakes = 3;
    play(&mut host, dx12(), |desk| {
        desk.screens(1);
        desk.copy(desk.frame(), LIGHT);
        let frame = desk.next();
        desk.rest(1, Rest::Static);
        // The canvas comes back after the GPU was asked for, and the GPU is
        // given up before its window arrives.
        desk.run.shell.quit();
        let showed = desk.copy(frame, LIGHT);
        assert_eq!(showed, Rgb::new(255, 0, 0));
        desk.run.shell.quit();
        std::thread::sleep(QUIET);
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Dxgi));
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Gdi));
        // The scene still shows the same frame.
        desk.rest(1, Rest::Paused);
        assert_eq!(desk.copy(desk.next(), LIGHT), showed);
    });
}
