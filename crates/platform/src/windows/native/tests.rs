//! Drive the same Host loop without opening windows or messaging Explorer.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::Area;
use crate::{Adapters, Frame, KeyboardEvent, MouseMode, PointerEvent};
use asciimural_core::{Cell, Grid, Placement, Rgb};

struct Still {
    grid: Grid,
    dirty: BTreeSet<ScreenId>,
    shown: usize,
    screens: BTreeMap<ScreenId, Screen>,
    history: Vec<Screen>,
    error: Option<String>,
    quit: bool,
}

impl Host for Still {
    fn started(&mut self, _: Waker) -> Result<(), Error> {
        Ok(())
    }
    fn woken(&mut self) {
        self.quit = true;
    }
    fn should_quit(&self) -> bool {
        self.quit
    }
    fn mouse_mode(&self) -> MouseMode {
        MouseMode::Off
    }
    fn renderer_mode(&self, _: ScreenId) -> RendererMode {
        RendererMode::Cpu
    }
    fn shows_shader(&self, _: ScreenId) -> bool {
        false
    }
    fn wallpaper_failed(&mut self, _: ScreenId, _: &str) {
        unreachable!()
    }
    fn renderer_changed(&mut self, _: ScreenId, renderer: Option<ActiveRenderer>) {
        assert_eq!(renderer, Some(ActiveRenderer::Cpu));
    }
    fn redraw(&mut self, id: ScreenId) {
        self.dirty.insert(id);
    }
    fn desktop_error(&mut self, message: &str) {
        self.error = Some(message.into());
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
    fn covered(&mut self, _: ScreenId, _: bool) {}
    fn pointer(&mut self, _: ScreenId, _: PointerEvent, _: Instant) {
        unreachable!()
    }
    fn wants_keyboard(&self, _: ScreenId) -> bool {
        false
    }
    fn keyboard(&mut self, _: ScreenId, _: KeyboardEvent) {
        unreachable!()
    }
    fn next_frame(&mut self, id: ScreenId, now: Instant) -> Option<Instant> {
        self.dirty.contains(&id).then_some(now)
    }
    fn frame(&mut self, id: ScreenId, _: Instant) -> Option<Frame<'_>> {
        assert!(self.dirty.remove(&id));
        Some(Frame {
            picture: Picture::Grid(&self.grid),
            placement: Placement::covering(12.0, 8, 8, Font::bundled().cell_metrics()),
            background: Rgb::BLACK,
        })
    }
    fn adapters(&mut self, _: Adapters) {}
    fn shown(&mut self, id: ScreenId, _: Instant, drawn: Drawn) {
        assert!(self.screens.contains_key(&id) && drawn.presented);
        self.shown += 1;
    }
}

fn still() -> Still {
    Still {
        grid: Grid::new(1, 1, Cell::blank(Rgb::WHITE, Rgb::BLACK)),
        dirty: BTreeSet::new(),
        screens: BTreeMap::new(),
        shown: 0,
        history: Vec::new(),
        error: None,
        quit: false,
    }
}

fn display(target: &str, x: i32, width: u32, dpi: u32) -> DisplayPath {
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

#[test]
fn mixed_dpi_screens_report_logical_layout_but_present_full_source_pixels() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let (frames, receive) = mpsc::channel();
    send.send(Event::Ready(Pump {
        frames,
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
                || Ok(()),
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
            let (id, canvas) = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            sizes.push((canvas.width(), canvas.height()));
            send.send(Event::Presented(id, canvas)).unwrap();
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
fn docking_rotation_and_primary_changes_do_not_swap_or_duplicate_surfaces() {
    use std::cell::Cell;
    struct Window<'a>(&'a Cell<u32>);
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
                || {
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
fn transient_attach_failure_never_advertises_an_unplaced_screen() {
    let mut host = still();
    let (send, events) = mpsc::channel();
    let mut outputs = Outputs::default();
    // Explorer has not caught up with a short-lived two-display layout.
    let result = outputs.sync(
        vec![display("a", 0, 1920, 96), display("b", 1920, 1920, 96)],
        &send,
        || Ok(()),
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
            || Ok(()),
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
        wake: Box::new(|| true),
    }))
    .unwrap();
    let mut outputs = Outputs::default();
    let mut scan = |paths| {
        outputs
            .sync(paths, &send, || Ok(()), |_, _| Ok(()))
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
            || Ok(()),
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
        wake: Box::new(|| true),
    };
    send.send(Event::Ready(pump)).unwrap();
    send.send(Event::Screen(screen)).unwrap();
    let shell = std::thread::spawn(move || {
        for i in 0..2 {
            let (id, canvas) = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_eq!(canvas.format(), PixelFormat::Bgra);
            send.send(Event::Presented(id, canvas)).unwrap();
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
