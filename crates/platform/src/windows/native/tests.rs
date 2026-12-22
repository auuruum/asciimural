//! Drive the same Host loop without opening windows or messaging Explorer.

mod auto;
mod gpu;
mod preference;
mod recovery;
mod shader;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use super::topology::Attach;
use super::*;
use crate::Area;
use crate::{Adapters, Frame, KeyboardEvent, MouseMode, PointerEvent};
use asciimural_core::{Cell, Fit, Grid, Placement, Rgb};

pub(super) struct Still {
    grid: Grid,
    dirty: BTreeSet<ScreenId>,
    shown: usize,
    screens: BTreeMap<ScreenId, Screen>,
    history: Vec<Screen>,
    error: Option<String>,
    quit: bool,
    pub ticks_per_color: Option<usize>,
    pub ticks: BTreeMap<ScreenId, Vec<Instant>>,
    skipped: usize,
    pub pointer_events: Vec<(ScreenId, PointerEvent)>,
    /// What [`Host::covered`] was told; a covered screen pauses.
    pub coverage: Vec<(ScreenId, bool)>,
    pub mode: RendererMode,
    /// Screens with a renderer setting of their own.
    pub modes: BTreeMap<ScreenId, RendererMode>,
    pub preference: GpuPreference,
    /// GPU settings that each wake applies in turn.
    pub preferences_on_wake: Vec<GpuPreference>,
    pub gpus: Vec<(ScreenId, ScreenGpu)>,
    pub failed: Vec<(ScreenId, String)>,
    pub renderers: Vec<(ScreenId, Option<ActiveRenderer>)>,
    pub adapters: Vec<Adapters>,
    pub drawn: Vec<(ScreenId, Drawn)>,
    /// Quit on this many wakes; earlier wakes reload settings.
    pub quit_after_wakes: usize,
    /// Renderer settings that each wake applies in turn.
    pub modes_on_wake: Vec<RendererMode>,
    /// Screens showing a shader, until it fails.
    shaders: BTreeMap<ScreenId, shader::Scene>,
    /// Shaders that each wake installs in turn.
    shaders_on_wake: Vec<(ScreenId, Option<shader::Scene>)>,
    /// Screens that stopped animating, changed while the loop runs.
    resting: Arc<Mutex<BTreeMap<ScreenId, Rest>>>,
    /// Takes the scene's share of preparing a frame, before any drawing.
    prepare: Box<dyn Fn()>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Rest {
    /// Draws only what was invalidated.
    Static,
    /// Draws nothing, like a paused or covered screen.
    Paused,
}

impl Host for Still {
    fn started(&mut self, _: Waker) -> Result<(), Error> {
        Ok(())
    }
    fn woken(&mut self) {
        if !self.modes_on_wake.is_empty() {
            self.mode = self.modes_on_wake.remove(0);
        }
        if !self.preferences_on_wake.is_empty() {
            self.preference = self.preferences_on_wake.remove(0);
        }
        if !self.shaders_on_wake.is_empty() {
            let (id, scene) = self.shaders_on_wake.remove(0);
            self.shaders.remove(&id);
            self.shaders.extend(scene.map(|scene| (id, scene)));
            self.redraw(id);
        }
        self.quit_after_wakes = self.quit_after_wakes.saturating_sub(1);
        self.quit = self.quit_after_wakes == 0;
    }
    fn should_quit(&self) -> bool {
        self.quit
    }
    fn suspended(&mut self, _: bool) {}
    fn mouse_mode(&self) -> MouseMode {
        MouseMode::Off
    }
    fn renderer_mode(&self, id: ScreenId) -> RendererMode {
        self.modes.get(&id).copied().unwrap_or(self.mode)
    }
    fn gpu_preference(&self) -> &GpuPreference {
        &self.preference
    }
    fn gpu_changed(&mut self, id: ScreenId, gpu: ScreenGpu) {
        self.gpus.push((id, gpu));
    }
    fn shows_shader(&self, id: ScreenId) -> bool {
        self.shaders.contains_key(&id)
    }
    fn wallpaper_failed(&mut self, id: ScreenId, message: &str) {
        let shader = self.shaders.remove(&id).is_some();
        assert!(
            shader || self.renderer_mode(id) == RendererMode::Gpu,
            "{message}"
        );
        self.failed.push((id, message.to_owned()));
    }
    fn renderer_changed(&mut self, id: ScreenId, renderer: Option<ActiveRenderer>) {
        assert!(
            self.renderer_mode(id) != RendererMode::Cpu || renderer != Some(ActiveRenderer::Gpu)
        );
        self.renderers.push((id, renderer));
    }
    fn redraw(&mut self, id: ScreenId) {
        self.dirty.insert(id);
    }
    fn desktop_error(&mut self, message: Option<&str>) {
        self.error = message.map(str::to_owned);
    }
    fn screen(&mut self, screen: &Screen) {
        self.history.push(screen.clone());
        self.screens.insert(screen.id, screen.clone());
        self.redraw(screen.id);
    }
    fn screen_removed(&mut self, id: ScreenId) {
        self.screens.remove(&id).unwrap();
        self.dirty.remove(&id);
    }
    fn covered(&mut self, id: ScreenId, covered: bool) {
        self.coverage.push((id, covered));
        if !covered {
            self.redraw(id);
        }
    }
    fn pointer(&mut self, id: ScreenId, event: PointerEvent, _: Instant) {
        self.pointer_events.push((id, event));
    }
    fn wants_keyboard(&self, _: ScreenId) -> bool {
        unreachable!("Windows must not even ask about keyboard permissions")
    }
    fn keyboard(&mut self, _: ScreenId, _: KeyboardEvent) {
        unreachable!()
    }
    fn next_frame(&mut self, id: ScreenId, now: Instant) -> Option<Instant> {
        let covered = self.coverage.iter().rev().find(|c| c.0 == id);
        if covered.is_some_and(|&(_, covered)| covered) {
            return None;
        }
        let animated = match self.resting.lock().unwrap().get(&id) {
            Some(Rest::Paused) => return None,
            Some(Rest::Static) => false,
            None => self.ticks_per_color.is_some(),
        };
        (animated || self.dirty.contains(&id)).then_some(now)
    }
    fn frame(&mut self, id: ScreenId, now: Instant) -> Option<Frame<'_>> {
        assert!(self.dirty.remove(&id) || self.ticks_per_color.is_some());
        let ticks = self.ticks.entry(id).or_default();
        if let Some(hold) = self.ticks_per_color {
            let red = (ticks.len() / hold % 2) as u8 * 255;
            self.grid.cells_mut()[0] = Cell::blank(Rgb::WHITE, Rgb::new(red, 0, 0));
        }
        ticks.push(now);
        (self.prepare)();
        if let Some(scene) = self.shaders.get(&id) {
            return Some(scene.frame());
        }
        Some(Frame {
            picture: Picture::Grid(&self.grid),
            placement: Placement::for_art(1, 1, 8, 8, Font::bundled().cell_metrics(), Fit::Fill),
            background: Rgb::BLACK,
        })
    }
    fn adapters(&mut self, adapters: Adapters) {
        self.adapters.push(adapters);
    }
    fn shown(&mut self, id: ScreenId, _: Instant, drawn: Drawn) {
        assert!(self.screens.contains_key(&id));
        self.drawn.push((id, drawn));
        if drawn.presented {
            self.shown += 1;
        } else {
            self.skipped += 1;
        }
    }
}

pub(super) fn still() -> Still {
    Still {
        grid: Grid::new(1, 1, Cell::blank(Rgb::WHITE, Rgb::BLACK)),
        dirty: BTreeSet::new(),
        screens: BTreeMap::new(),
        shown: 0,
        history: Vec::new(),
        error: None,
        quit: false,
        ticks_per_color: None,
        ticks: BTreeMap::new(),
        skipped: 0,
        pointer_events: Vec::new(),
        coverage: Vec::new(),
        mode: RendererMode::Cpu,
        modes: BTreeMap::new(),
        preference: GpuPreference::Auto,
        preferences_on_wake: Vec::new(),
        gpus: Vec::new(),
        failed: Vec::new(),
        renderers: Vec::new(),
        adapters: Vec::new(),
        drawn: Vec::new(),
        quit_after_wakes: 1,
        modes_on_wake: Vec::new(),
        shaders: BTreeMap::new(),
        shaders_on_wake: Vec::new(),
        resting: Arc::default(),
        prepare: Box::new(|| {}),
    }
}

pub(super) fn display(target: &str, x: i32, width: u32, dpi: u32) -> DisplayPath {
    DisplayPath {
        target: target.into(),
        model: "Same model".into(),
        pixels: Area {
            x,
            y: 0,
            width,
            height: 1080,
        },
        dpi,
        refresh_mhz: Some(59_940),
    }
}

/// What the shell sends right after a new [`Event::Screen`].
fn announced(id: ScreenId) -> Event {
    Event::Restored(id, 0, ().announce())
}

#[test]
fn mixed_dpi_screens_report_logical_layout_but_present_full_source_pixels() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let shell = std::thread::spawn(move || {
        let mut outputs = Outputs::default();
        let mut opened = Vec::new();
        outputs
            .sync(
                vec![display("a", -1920, 1920, 144), display("b", 0, 2560, 96)],
                &send,
                |_| Ok(()),
                |_, pixels| {
                    opened.push((pixels.x, pixels.width));
                    Ok(())
                },
            )
            .unwrap();
        opened.sort();
        assert_eq!(opened, [(-1920, 1920), (0, 2560)]);
        let mut sizes = Vec::new();
        for _ in 0..2 {
            let frame = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            sizes.push((frame.canvas.width(), frame.canvas.height()));
            send.send(Event::Returned(frame, true)).unwrap();
        }
        sizes.sort();
        assert_eq!(sizes, [(1920, 1080), (2560, 1080)]);
        send.send(Event::Wake).unwrap();
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.shown, 2);
    let screens: Vec<_> = host.screens.values().collect();
    assert_eq!(screens.len(), 2);
    assert_ne!(screens[0].name, screens[1].name);
    assert_eq!(screens[0].width, 2560);
    assert_eq!(
        screens[1].area,
        Some(Area {
            x: -1280,
            y: 0,
            width: 1280,
            height: 720
        })
    );
    assert_eq!(screens[1].refresh_mhz, Some(59_940));
}

#[test]
fn a_new_screen_draws_its_first_frame_once_its_window_is_announced() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let shell = std::thread::spawn(move || {
        let mut outputs = Outputs::default();
        let (queue, queued) = mpsc::channel();
        outputs
            .sync(
                vec![display("a", 0, 1920, 96)],
                &queue,
                |_| Ok(()),
                |_, _| Ok(()),
            )
            .unwrap();
        // The shell thread can be interrupted between the two.
        let screen = queued.try_recv().unwrap();
        assert!(matches!(screen, Event::Screen(_)));
        send.send(screen).unwrap();
        let early = receive.recv_timeout(Duration::from_millis(100));
        let window = queued.try_recv().unwrap();
        assert!(matches!(window, Event::Restored(..)));
        send.send(window).unwrap();
        let frame = early
            .is_err()
            .then(|| receive.recv_timeout(Duration::from_secs(5)));
        if let Some(Ok(Some(frame))) = frame {
            send.send(Event::Returned(frame, true)).unwrap();
        }
        send.send(Event::Wake).unwrap();
        assert!(early.is_err(), "drawn before the window was announced");
        receive
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.shown, 1);
}

#[test]
fn docking_rotation_and_primary_changes_do_not_swap_or_duplicate_surfaces() {
    use std::cell::Cell;
    struct Window<'a>(&'a Cell<u32>);
    impl topology::Attach for Window<'_> {
        fn announce(&mut self) -> graphics::NativeWindow {
            ().announce()
        }
    }
    impl Drop for Window<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, _receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let count = Cell::new(0);
    let mut outputs = Outputs::default();
    let mut scan = |paths: Vec<DisplayPath>| {
        let n = paths.len();
        outputs
            .sync(
                paths,
                &send,
                |_| {
                    count.set(count.get() + 1);
                    Ok(Window(&count))
                },
                |_, _| Ok(()),
            )
            .unwrap();
        assert_eq!(count.get(), n as u32);
    };
    scan(vec![
        display("a", 0, 1920, 96),
        display("b", 1920, 1920, 144),
    ]);
    scan(vec![
        display("b", 1920, 1920, 144),
        display("a", 0, 1920, 96),
    ]);
    let mut portrait = display("B", 0, 1080, 144);
    portrait.pixels.height = 1920;
    portrait.refresh_mhz = Some(120_000);
    scan(vec![portrait, display("a", -1600, 1600, 96)]);
    scan(vec![display("a", 0, 1600, 96)]);
    scan(vec![
        display("a", 0, 1600, 96),
        display("b", 1600, 1920, 96),
    ]);
    send.send(Event::Wake).unwrap();
    serve(&mut host, events);
    assert_eq!(host.screens.len(), 2);
    let [a, b, rotated, moved, _, reconnected] = host.history.as_slice() else {
        panic!("{:?}", host.history)
    };
    assert_eq!((b.id, &b.name), (rotated.id, &rotated.name));
    assert_eq!(b.area.unwrap().x, 1920);
    assert_eq!(
        (rotated.width, rotated.height, rotated.refresh_mhz),
        (1080, 1920, Some(120_000))
    );
    assert_eq!(rotated.area.unwrap().x, 0);
    assert_eq!(moved.id, a.id);
    assert_eq!(moved.width, 1600);
    assert_eq!(reconnected.name, b.name);
    assert_ne!(reconnected.id, b.id);
}

#[test]
fn lost_surface_is_replaced_without_reconnecting_a_surviving_output() {
    use std::cell::{Cell, RefCell};

    struct Window<'a> {
        origin: Cell<i32>,
        live: &'a RefCell<Vec<i32>>,
    }
    impl topology::Attach for Window<'_> {
        fn announce(&mut self) -> graphics::NativeWindow {
            ().announce()
        }
    }
    impl Drop for Window<'_> {
        fn drop(&mut self) {
            self.live.borrow_mut().retain(|x| *x != self.origin.get());
        }
    }

    let mut host = still();
    let (send, events) = mpsc::channel();
    let live = RefCell::new(Vec::new());
    let destroyed = Cell::new(None);
    let mut outputs = Outputs::default();
    let mut scan = |paths| {
        outputs.sync(
            paths,
            &send,
            |_| {
                Ok(Window {
                    origin: Cell::new(i32::MIN),
                    live: &live,
                })
            },
            |window, pixels| {
                if destroyed.get() == Some(window.origin.get()) {
                    return Err("Explorer destroyed this child");
                }
                let mut live = live.borrow_mut();
                if window.origin.get() != pixels.x {
                    assert!(!live.contains(&pixels.x), "duplicate wallpaper window");
                    live.push(pixels.x);
                    window.origin.set(pixels.x);
                }
                Ok(())
            },
        )
    };
    let a = || display("a", 0, 1920, 96);
    let b = || display("b", 1920, 1920, 96);
    scan(vec![a(), b()]).unwrap();
    for _ in 0..2 {
        destroyed.set(Some(0));
        scan(vec![a(), b()]).unwrap();
    }
    destroyed.set(None);
    scan(vec![a(), display("c", -1920, 1920, 96)]).unwrap();
    send.send(Event::Wake).unwrap();
    serve(&mut host, events);
    let primary = host.screens.values().find(|screen| screen.primary).unwrap();
    assert_eq!(primary.id, host.history[0].id);
    assert_eq!(host.screens.len(), 2);
    assert_eq!(*live.borrow(), [0, -1920]);
}

#[test]
fn transient_attach_failure_never_advertises_an_unplaced_screen() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let mut outputs = Outputs::default();
    // Explorer has not caught up with a short-lived two-display layout.
    let result = outputs.sync(
        vec![display("a", 0, 1920, 96), display("b", 1920, 1920, 96)],
        &send,
        |_| Ok(()),
        |_, pixels| {
            if pixels.x == 0 {
                Ok(())
            } else {
                Err("parent too small")
            }
        },
    );
    assert!(result.is_err());
    outputs
        .sync(
            vec![display("b", 0, 2560, 96)],
            &send,
            |_| Ok(()),
            |_, _| Ok(()),
        )
        .unwrap();
    send.send(Event::Wake).unwrap();
    serve(&mut host, events);
    assert_eq!(host.history.len(), 1);
    assert_eq!(host.history[0].width, 2560);
}

#[test]
fn mirrored_targets_share_one_assignment_distinct_from_both_extended_views() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, _receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let mut outputs = Outputs::default();
    let mut scan = |paths| {
        outputs
            .sync(paths, &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap()
    };
    let a = || display("a", 0, 1920, 96);
    let b = |x| display("b", x, 1920, 96);
    scan(vec![a(), b(1920)]);
    scan(vec![a(), b(0)]);
    scan(vec![b(0), a()]);
    scan(vec![a(), b(1920)]);
    send.send(Event::Wake).unwrap();
    serve(&mut host, events);
    let [a, b, mirror, again_a, again_b] = host.history.as_slice() else {
        panic!("{:?}", host.history)
    };
    assert_ne!(mirror.name, a.name);
    assert_ne!(mirror.name, b.name);
    assert_eq!(a.name, again_a.name);
    assert_eq!(b.name, again_b.name);
    assert_eq!(host.screens.len(), 2);
}

#[test]
fn ambiguous_targets_get_no_persistent_key_even_inside_a_clone_group() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, _receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let mut outputs = Outputs::default();
    outputs
        .sync(
            vec![
                display("same", 0, 1920, 96),
                display("distinct", 0, 1920, 96),
                display("SAME", 1920, 1920, 96),
                display("", -1920, 1920, 96),
                display("valid", 3840, 1920, 96),
            ],
            &send,
            |_| Ok(()),
            |_, _| Ok(()),
        )
        .unwrap();
    send.send(Event::Wake).unwrap();
    serve(&mut host, events);
    assert_eq!(host.screens.len(), 4);
    let mut names = BTreeSet::new();
    for screen in host.screens.values() {
        assert!(names.insert(&screen.name));
        if screen.area.unwrap().x == 3840 {
            assert!(screen.assignment_warning.is_none());
            assert_eq!(screen.settings_key(), screen.name);
        } else {
            assert!(
                screen
                    .assignment_warning
                    .as_ref()
                    .unwrap()
                    .contains("default")
            );
            assert_eq!(screen.settings_key(), "default");
        }
    }
}

#[test]
fn animated_views_wake_on_their_own_refresh_deadlines() {
    let mut host = still();
    host.ticks_per_color = Some(1);
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    for (id, rate) in [(1, 20_000), (2, 59_940)] {
        send.send(Event::Screen(Screen {
            id,
            primary: id == 1,
            name: format!("display-{id}"),
            assignment_warning: None,
            description: String::new(),
            width: 8,
            height: 8,
            area: None,
            refresh_mhz: Some(rate),
        }))
        .unwrap();
        send.send(announced(id)).unwrap();
    }
    let shell = std::thread::spawn(move || {
        let mut count = [0; 2];
        while count[0] < 2 || count[1] < 3 {
            let frame = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            count[frame.id as usize - 1] += 1;
            send.send(Event::Returned(frame, true)).unwrap();
        }
        send.send(Event::Wake).unwrap();
    });
    serve(&mut host, events);
    shell.join().unwrap();
    for (id, minimum) in [
        (1, Duration::from_millis(50)),
        (2, Duration::from_micros(16_683)),
    ] {
        assert!(
            host.ticks[&id]
                .windows(2)
                .all(|pair| pair[1] - pair[0] >= minimum)
        );
    }
}

#[test]
fn identical_cpu_frames_do_not_submit_again() {
    let mut host = still();
    host.ticks_per_color = Some(2);
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    send.send(Event::Screen(Screen {
        id: 1,
        primary: true,
        name: "primary".into(),
        assignment_warning: None,
        description: String::new(),
        width: 8,
        height: 8,
        area: None,
        refresh_mhz: Some(60_000),
    }))
    .unwrap();
    send.send(announced(1)).unwrap();
    let shell = std::thread::spawn(move || {
        let mut colors = Vec::new();
        for _ in 0..2 {
            let frame = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            colors.push(frame.canvas.get(4, 4));
            send.send(Event::Returned(frame, true)).unwrap();
        }
        send.send(Event::Wake).unwrap();
        colors
    });
    serve(&mut host, events);
    assert_eq!(shell.join().unwrap(), [Rgb::BLACK, Rgb::new(255, 0, 0)]);
    assert_eq!((host.shown, host.skipped), (2, 1));
}

#[test]
fn one_failed_monitor_does_not_block_a_retained_screen_on_resume() {
    let (send, events) = mpsc::channel();
    let mut outputs = Outputs::default();
    let paths = || vec![display("a", 0, 8, 96), display("b", 8, 8, 96)];
    outputs
        .sync(paths(), &send, |_| Ok(()), |_, _| Ok(()))
        .unwrap();
    let mut host = still();
    send.send(Event::Suspended).unwrap();
    let scan = outputs
        .sync(
            vec![display("a", 0, 16, 96), display("b", 16, 12, 96)],
            &send,
            |_| Err("failed to attach"),
            |_, area| if area.x == 0 { Err("lost") } else { Ok(()) },
        )
        .unwrap();
    assert!(matches!(scan, topology::Scan::Partial("failed to attach")));
    send.send(Event::Resumed(1)).unwrap();
    send.send(Event::Wake).unwrap();
    serve(&mut host, events);
    assert_eq!(
        host.screens.values().find(|s| !s.primary).unwrap().width,
        12
    );
}

#[test]
fn sleep_discards_pending_damage_and_repaints_only_retained_screens_after_rescan() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let shell = std::thread::spawn(move || {
        let mut outputs = Outputs::default();
        let a = display("a", 0, 8, 96);
        let b = display("b", 8, 8, 96);
        outputs
            .sync(vec![a.clone(), b], &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap();
        let first = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let second = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let retained = first.id;
        assert_eq!(first.generation, 0);
        send.send(Event::Returned(first, true)).unwrap();
        send.send(Event::Suspended).unwrap();
        send.send(Event::Returned(second, false)).unwrap();
        assert!(matches!(
            receive.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        ));
        outputs
            .sync(vec![a], &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap();
        send.send(Event::Resumed(42)).unwrap();
        let repaint = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(repaint.id, retained);
        assert_eq!(repaint.generation, 42);
        send.send(Event::Returned(repaint, true)).unwrap();
        assert!(matches!(
            receive.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        ));
        send.send(Event::Wake).unwrap();
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.screens.len(), 1);
    assert_eq!(host.shown, 2);
}

#[test]
fn idle_wallpaper_does_not_submit_to_a_lost_window_and_repaints_on_return() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let shell = std::thread::spawn(move || {
        let mut outputs = Outputs::default();
        let mut path = display("a", 0, 8, 96);
        path.pixels.height = 8;
        outputs
            .sync(vec![path.clone()], &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap();
        let frame = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let id = frame.id;
        send.send(Event::Returned(frame, true)).unwrap();
        assert!(
            outputs
                .sync(
                    vec![path.clone()],
                    &send,
                    |_| Err("Explorer absent"),
                    |_, _| Err("lost window")
                )
                .is_err()
        );
        send.send(Event::DesktopStatus(Some("Explorer absent")))
            .unwrap();
        // Damage can be queued just before the shell disappears.
        send.send(Event::Invalidate(id)).unwrap();
        assert!(matches!(
            receive.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        ));
        outputs
            .sync(vec![path], &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap();
        send.send(Event::DesktopStatus(None)).unwrap();
        let frame = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(frame.id, id);
        assert_eq!(frame.canvas.get(4, 4), Rgb::BLACK);
        send.send(Event::Returned(frame, true)).unwrap();
        // Lose the shell twice more, docking another display during the
        // outage. The static scene must repaint every time, but the healthy
        // docked view must not acquire another window or submit again.
        for round in 0..2 {
            outputs.views.get_mut(&id).unwrap().detach(&send).unwrap();
            let mut dock = display("dock", 8, 8, 96);
            dock.pixels.height = 8;
            let mut primary = display("a", 0, 8, 96);
            primary.pixels.height = 8;
            outputs
                .sync(vec![primary, dock], &send, |_| Ok(()), |_, _| Ok(()))
                .unwrap();
            for _ in 0..if round == 0 { 2 } else { 1 } {
                let frame = receive
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert!(
                    outputs
                        .views
                        .get_mut(&frame.id)
                        .unwrap()
                        .present(&frame, |_, _| Ok(()))
                        .unwrap()
                );
                send.send(Event::Returned(frame, true)).unwrap();
            }
            assert_eq!(outputs.views.len(), 2);
        }
        send.send(Event::Wake).unwrap();
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.history.len(), 2);
    assert_eq!(host.shown, 5);
    assert_eq!(host.error, None);
}

#[test]
fn a_frame_in_flight_at_shell_loss_is_not_counted_on_the_replacement() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let shell = std::thread::spawn(move || {
        let mut outputs = Outputs::default();
        let mut path = display("a", 0, 8, 96);
        path.pixels.height = 8;
        outputs
            .sync(vec![path.clone()], &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap();
        let old = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let id = old.id;
        assert!(
            outputs
                .sync(
                    vec![path.clone()],
                    &send,
                    |_| Err("Explorer absent"),
                    |_, _| Err("lost window")
                )
                .is_err()
        );
        outputs
            .sync(vec![path], &send, |_| Ok(()), |_, _| Ok(()))
            .unwrap();
        let view = outputs.views.get_mut(&id).unwrap();
        let submitted = view
            .present(&old, |_, _| panic!("submitted to the wrong window"))
            .unwrap();
        send.send(Event::Returned(old, submitted)).unwrap();
        let frame = receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(frame.id, id);
        assert!(view.present(&frame, |_, _| Ok(())).unwrap());
        send.send(Event::Returned(frame, true)).unwrap();
        send.send(Event::Wake).unwrap();
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.shown, 1);
}

#[test]
fn recovery_backs_off_then_waits_for_a_fresh_desktop_change() {
    use super::recovery::Retry;

    let start = Instant::now();
    let mut retry = Retry::default();
    retry.request(start);
    for ms in [0, 200, 600, 1_400, 3_000] {
        let at = start + Duration::from_millis(ms);
        assert_eq!(retry.deadline(), Some(at));
        // A burst of desktop messages cannot shorten an active backoff.
        retry.request(at - Duration::from_millis(1));
        assert_eq!(retry.deadline(), Some(at));
        retry.failed(at);
    }
    assert_eq!(
        retry.deadline(),
        None,
        "no more probes without an external wake"
    );
    let explorer_recreated = start + Duration::from_secs(30);
    retry.request(explorer_recreated);
    assert_eq!(retry.deadline(), Some(explorer_recreated));
    retry.failed(explorer_recreated);
    assert_eq!(
        retry.deadline(),
        Some(explorer_recreated + Duration::from_millis(200))
    );
    retry.succeeded(|_| true);
    assert_eq!(retry.deadline(), None);
}

#[test]
fn a_window_that_attaches_but_cannot_present_does_not_restart_the_retry_burst() {
    use super::recovery::Retry;

    let start = Instant::now();
    let mut retry = Retry::default();
    for (ms, cooldown) in [(0, 200), (200, 400), (600, 800), (1_400, 1_600)] {
        let at = start + Duration::from_millis(ms);
        retry.presentation_failed(1, at);
        assert_eq!(retry.deadline(), Some(at + Duration::from_millis(cooldown)));
        retry.succeeded(|_| true); // reattachment alone doesn't prove presentation works
        retry.presented(2); // a separate screen kept running
    }
    let at = start + Duration::from_secs(3);
    retry.presentation_failed(1, at);
    assert_eq!(retry.deadline(), None);
    retry.request(at + Duration::from_secs(10)); // a new Explorer event
    retry.succeeded(|_| true);
    retry.presented(1);
    retry.presentation_failed(1, at + Duration::from_secs(20));
    assert_eq!(retry.deadline(), Some(at + Duration::from_millis(20_200)));
}

#[test]
fn static_surface_repaints_on_damage_then_keeps_serving_after_stack_loss() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let screen = Screen {
        primary: false,
        assignment_warning: None,
        id: 1,
        name: "primary".into(),
        description: String::new(),
        width: 8,
        height: 8,
        area: None,
        refresh_mhz: None,
    };
    let (frames, receive) = mpsc::channel();
    let pump = Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    };
    send.send(Event::Ready(pump)).unwrap();
    send.send(Event::Screen(screen)).unwrap();
    send.send(announced(1)).unwrap();
    let shell = std::thread::spawn(move || {
        for i in 0..2 {
            let frame = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            let id = frame.id;
            assert_eq!(frame.canvas.format(), PixelFormat::Bgra);
            send.send(Event::Returned(frame, true)).unwrap();
            if i == 0 {
                send.send(Event::Invalidate(id)).unwrap();
            }
        }
        send.send(Event::Failed("stack lost")).unwrap();
        send.send(Event::Wake).unwrap();
        assert!(
            receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .is_none()
        );
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.shown, 2);
    assert!(host.screens.is_empty() && host.quit);
    assert_eq!(host.error.as_deref(), Some("stack lost"));
}

#[test]
fn a_covered_screen_stops_drawing_while_the_others_go_on() {
    let mut host = still();
    host.ticks_per_color = Some(1);
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
        requests: mpsc::channel().0,
        wake: Box::new(|| true),
    }))
    .unwrap();
    let mut outputs = Outputs::default();
    outputs
        .sync(
            vec![display("a", 0, 1920, 96), display("b", 1920, 1920, 96)],
            &send,
            |_| Ok(()),
            |_, _| Ok(()),
        )
        .unwrap();
    let [a, b] = [0, 1920].map(|x| {
        let view = outputs.views.values().find(|v| v.pixels.x == x).unwrap();
        view.screen.id
    });
    // Queued before the loop starts, so `a` never draws while covered.
    send.send(Event::Covered(a, true)).unwrap();
    // A screen that is already gone.
    send.send(Event::Covered(99, true)).unwrap();
    let shell = std::thread::spawn(move || {
        let next = || {
            let frame = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            let id = frame.id;
            send.send(Event::Returned(frame, true)).unwrap();
            id
        };
        for _ in 0..3 {
            assert_eq!(next(), b, "only the uncovered screen draws");
        }
        send.send(Event::Covered(a, false)).unwrap();
        while next() != a {}
        send.send(Event::Wake).unwrap();
    });
    serve(&mut host, events);
    shell.join().unwrap();
    assert_eq!(host.coverage, [(a, true), (a, false)]);
}
