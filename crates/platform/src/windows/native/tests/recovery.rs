//! Lost surfaces, devices and software adapters through the same Host
//! loop: what is replaced, how often, and what other screens notice.

use super::super::graphics::{Api, Kind};
use super::auto::{Desk, FRAME, LIGHT, WAIT, dx12, play, play_on};
use super::gpu::Log;
use super::shader::{TINT, WARP, scene, software_names, warp_losing};
use super::*;

/// The delays before a lost device is opened again.
const FIRST: Duration = Duration::from_millis(500);
const SECOND: Duration = Duration::from_secs(3);

fn animated(mode: RendererMode) -> Still {
    let mut host = still();
    host.mode = mode;
    host.ticks_per_color = Some(1);
    host
}

impl Desk {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap()
    }

    /// Attaches `n` screens that all present with DirectX 12.
    fn gpu_screens(&mut self, n: i32) {
        self.screens(n);
        for _ in 0..n {
            let request = self.run.shell.handle();
            assert!(matches!(request, Request::Window(_, Kind::Dxgi)));
        }
        for id in 1..=n as ScreenId {
            self.presents(id);
        }
    }

    /// Breaks the device under the next frame and waits until the loop
    /// noticed.
    pub(super) fn hang(&self) {
        self.log().hang = true;
        self.advance_until(|desk| !desk.log().hang && desk.log().dead.is_empty());
    }

    /// Lets frames come due until `done`.
    pub(super) fn advance_until(&self, done: impl Fn(&Desk) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(started.elapsed() < WAIT, "nothing happened");
            self.pass(Duration::from_millis(1));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The old window is given back and the next one is of the same kind.
    fn replaced(&mut self, ids: &[ScreenId]) {
        let mut replaced = Vec::new();
        for _ in ids {
            assert!(matches!(self.run.shell.handle(), Request::Release(_)));
            let Request::Replace(id) = self.run.shell.handle() else {
                panic!("expected a fresh window")
            };
            replaced.push(id);
        }
        replaced.sort();
        assert_eq!(replaced, ids);
    }

    /// Explorer drew over the window.
    fn damage(&self, id: ScreenId) {
        self.run.shell.send.send(Event::Invalidate(id)).unwrap();
    }

    fn opened(&self, id: ScreenId) -> usize {
        self.log().opened.iter().filter(|o| o.0 == id).count()
    }
}

fn renderers(host: &Still, id: ScreenId) -> Vec<Option<ActiveRenderer>> {
    let mut seen: Vec<_> = host.renderers.iter().filter(|r| r.0 == id).collect();
    seen.dedup();
    seen.into_iter().map(|r| r.1).collect()
}

const GPU: Option<ActiveRenderer> = Some(ActiveRenderer::Gpu);
const CPU: Option<ActiveRenderer> = Some(ActiveRenderer::Cpu);

#[test]
fn a_driver_reset_reopens_the_device_on_fresh_windows() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(2);
        desk.hang();
        desk.quiet();
        assert_eq!(desk.log().closed.len(), 2, "both swapchains at once");
        desk.pass(FIRST);
        desk.replaced(&[1, 2]);
        desk.presents(1);
        desk.presents(2);
    });
    assert!(host.failed.is_empty(), "{:?}", host.failed);
    let gpu: Vec<_> = host.adapters.iter().map(|a| a.gpu.is_some()).collect();
    assert_eq!(gpu, [true, false, true], "never reported while it was lost");
    for id in [1, 2] {
        let seen = renderers(&host, id);
        assert!(seen.ends_with(&[GPU, None, GPU]), "{seen:?}");
    }
    assert_eq!(host.drawn.last().unwrap().1.video_memory, 7);
}

#[test]
fn screens_on_another_gpu_or_the_cpu_keep_drawing_through_a_loss() {
    let mut host = animated(RendererMode::Gpu);
    host.modes.insert(3, RendererMode::Cpu);
    play(&mut host, dx12(), |desk| {
        desk.log().adapter.insert(2, 1);
        desk.screens(3);
        desk.run.shell.handle();
        desk.run.shell.handle();
        desk.presents(1);
        desk.presents(2);
        let frame = desk.frame();
        assert_eq!(frame.id, 3);
        desk.log().keeps_hanging = false;
        // Only the first screen draws when its device fails.
        desk.rest(2, Rest::Paused);
        std::thread::sleep(Duration::from_millis(60));
        desk.hang();
        desk.resting.lock().unwrap().clear();
        desk.pass(FRAME);
        desk.copy(frame, LIGHT);
        for _ in 0..5 {
            desk.presents(2);
            desk.copy(desk.frame(), LIGHT);
        }
        assert_eq!(desk.opened(1), 1, "its time hasn't come");
        desk.pass(FIRST);
        desk.replaced(&[1]);
        desk.presents(1);
        assert_eq!(desk.opened(2), 1, "the same window throughout");
    });
    assert!(host.failed.is_empty());
    assert!(!renderers(&host, 2)[1..].contains(&None));
    assert_eq!(renderers(&host, 3), [CPU]);
}

#[test]
fn a_device_that_keeps_failing_is_given_up_and_explained() {
    let mut host = animated(RendererMode::Gpu);
    host.modes_on_wake = vec![RendererMode::Auto, RendererMode::Gpu];
    host.quit_after_wakes = 3;
    play(&mut host, dx12(), |desk| {
        // Every device presents one frame and dies with the next.
        desk.log().keeps_hanging = true;
        desk.screens(1);
        desk.run.shell.handle();
        for (attempt, delay) in [FIRST, SECOND].into_iter().enumerate() {
            desk.advance_until(|desk| desk.log().closed.len() > attempt);
            desk.quiet();
            desk.pass(delay);
            desk.replaced(&[1]);
        }
        desk.advance_until(|desk| desk.log().closed.len() > 2);
        desk.back_to_gdi(1);
        desk.pass(FRAME);
        for _ in 0..20 {
            desk.round(1, |_| LIGHT);
        }
        desk.run.shell.requests.try_recv().unwrap_err();
        assert_eq!(desk.opened(1), 3);
        // Choosing the GPU again tries again.
        desk.log().keeps_hanging = false;
        desk.run.shell.quit();
        desk.run.shell.quit();
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Dxgi));
        desk.presents(1);
    });
    let [(1, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("GPU device lost: hung"), "{message}");
    assert!(message.contains("Choose CPU or Auto"), "{message}");
}

#[test]
fn auto_moves_a_shader_to_software_only_after_its_attempts() {
    let mut host = animated(RendererMode::Auto);
    host.shaders.insert(1, scene());
    let setup = |devices: &mut Devices| {
        warp_losing(devices, Duration::ZERO, Arc::default());
    };
    play_on(&mut host, dx12(), setup, |desk| {
        desk.log().keeps_hanging = true;
        desk.screens(1);
        desk.run.shell.handle();
        for (attempt, delay) in [FIRST, SECOND].into_iter().enumerate() {
            desk.advance_until(|desk| desk.log().closed.len() > attempt);
            desk.pass(delay);
            desk.replaced(&[1]);
        }
        desk.advance_until(|desk| desk.log().closed.len() > 2);
        desk.back_to_gdi(1);
        assert_eq!(desk.copy(desk.next(), LIGHT), TINT);
        desk.pass(FRAME);
        desk.quiet();
        assert_eq!(desk.opened(1), 3);
    });
    assert!(host.failed.is_empty(), "{:?}", host.failed);
    assert_eq!(software_names(&host).last(), Some(&WARP));
    assert!(host.adapters.last().unwrap().gpu.is_none());
}

#[test]
fn an_adapter_missing_after_a_reset_is_looked_for_again() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(1);
        desk.hang();
        // The driver is being replaced.
        desk.log().absent = true;
        let probes = desk.log().probes;
        desk.pass(FIRST);
        desk.advance_until(|desk| desk.log().probes > probes);
        desk.quiet();
        assert_eq!(desk.log().probes, probes + 1);
        desk.log().absent = false;
        desk.pass(SECOND);
        desk.replaced(&[1]);
        desk.presents(1);
    });
    assert!(host.failed.is_empty(), "{:?}", host.failed);
}

#[test]
fn a_device_lost_while_another_screen_switches_is_not_reused() {
    let mut host = animated(RendererMode::Cpu);
    host.modes.insert(1, RendererMode::Gpu);
    host.modes_on_wake = vec![RendererMode::Gpu];
    host.quit_after_wakes = 2;
    play(&mut host, dx12(), |desk| {
        desk.screens(2);
        desk.run.shell.handle();
        desk.presents(1);
        desk.copy(desk.frame(), LIGHT);
        // Screen 2 asks for a window; the device dies before it arrives.
        desk.run.shell.quit();
        std::thread::sleep(Duration::from_millis(60));
        desk.hang();
        assert_eq!(desk.run.shell.handle(), Request::Window(2, Kind::Dxgi));
        desk.presents(2);
        desk.pass(FIRST);
        desk.replaced(&[1]);
        desk.presents(1);
    });
    assert!(host.failed.is_empty(), "{:?}", host.failed);
}

#[test]
fn choosing_the_cpu_during_recovery_ends_it() {
    let mut host = animated(RendererMode::Gpu);
    host.modes_on_wake = vec![RendererMode::Cpu];
    host.quit_after_wakes = 2;
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(1);
        desk.hang();
        desk.run.shell.quit();
        desk.back_to_gdi(1);
        desk.pass(SECOND * 2);
        desk.round(1, |_| LIGHT);
        desk.round(1, |_| LIGHT);
        assert!(desk.run.shell.requests.try_recv().is_err());
        assert_eq!(desk.opened(1), 1);
    });
    assert_eq!(renderers(&host, 1).last(), Some(&CPU));
    assert!(host.failed.is_empty());
}

#[test]
fn a_still_notices_a_reset_without_drawing_and_shows_its_picture_again() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(1);
        desk.rest(1, Rest::Paused);
        std::thread::sleep(Duration::from_millis(60));
        let (showed, draws) = {
            let log = desk.log();
            (log.grids[&1].clone(), log.draws.len())
        };
        // Nothing wakes the loop: no frame is submitted.
        desk.log().dead.insert(0);
        desk.pass(Duration::from_secs(5));
        desk.advance_until(|desk| desk.log().dead.is_empty());
        assert_eq!(desk.log().draws.len(), draws);
        desk.log().grids.clear();
        desk.pass(FIRST);
        desk.replaced(&[1]);
        desk.presented.recv_timeout(WAIT).unwrap();
        assert_eq!(desk.log().grids[&1], showed);
        desk.quiet();
    });
    assert!(host.failed.is_empty());
}

#[test]
fn a_locked_session_recovers_after_unlock() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(1);
        desk.run.shell.send.send(Event::Suspended).unwrap();
        desk.log().dead.insert(0);
        desk.pass(SECOND * 10);
        desk.quiet();
        assert_eq!(desk.opened(1), 1);
        desk.run.shell.send.send(Event::Resumed(1)).unwrap();
        desk.advance_until(|desk| desk.log().dead.is_empty());
        desk.pass(FIRST);
        desk.replaced(&[1]);
        desk.presents(1);
    });
    assert!(host.failed.is_empty());
}

#[test]
fn a_lost_window_is_replaced_without_touching_its_neighbour() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(2);
        desk.rest(2, Rest::Paused);
        std::thread::sleep(Duration::from_millis(60));
        desk.log().keeps_closing = true;
        desk.advance_until(|desk| !desk.log().closed.is_empty());
        desk.log().keeps_closing = false;
        desk.resting.lock().unwrap().clear();
        desk.pass(FRAME);
        desk.presents(2);
        desk.replaced(&[1]);
        desk.presents(1);
        assert_eq!(desk.log().closed, [1]);
        assert_eq!(desk.opened(2), 1);
    });
    assert_eq!(
        renderers(&host, 2).iter().filter(|r| r.is_none()).count(),
        1
    );
    assert!(host.adapters.iter().all(|a| a.gpu.is_some()), "still open");
    assert!(host.failed.is_empty());
}

#[test]
fn a_window_lost_after_every_frame_is_not_replaced_forever() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.log().keeps_closing = true;
        desk.screens(1);
        desk.run.shell.handle();
        for lost in 1..=2 {
            desk.advance_until(|desk| desk.log().closed.len() == lost);
            desk.replaced(&[1]);
        }
        desk.advance_until(|desk| desk.log().closed.len() == 3);
        desk.back_to_gdi(1);
        desk.copy(desk.next(), LIGHT);
        assert_eq!(desk.opened(1), 3);
    });
    assert_eq!(host.failed.len(), 1);
    assert!(host.failed[0].1.contains("surface lost"));
}

#[test]
fn a_window_gone_before_its_swapchain_opens_keeps_the_same_api() {
    let mut host = animated(RendererMode::Gpu);
    let fake = super::gpu::Fake::new(&[Api::Dx12, Api::Vulkan], &[]);
    let log = play(&mut host, fake, |desk| {
        desk.log().vanish = 1;
        desk.screens(1);
        assert_eq!(desk.run.shell.handle(), Request::Window(1, Kind::Dxgi));
        desk.replaced(&[1]);
        desk.presents(1);
    });
    let apis: Vec<_> = log.lock().unwrap().opened.iter().map(|o| o.1).collect();
    assert_eq!(apis, [Api::Dx12, Api::Dx12]);
}

#[test]
fn an_occluded_screen_is_asked_again_a_few_times_per_second() {
    let mut host = animated(RendererMode::Gpu);
    play(&mut host, dx12(), |desk| {
        desk.gpu_screens(1);
        desk.log().later = usize::MAX;
        desk.advance_until(|desk| desk.log().later < usize::MAX);
        let before = desk.log().draws.len();
        // Ten seconds, with a chance to draw every 10 ms.
        for _ in 0..1000 {
            desk.pass(Duration::from_millis(10));
            std::thread::sleep(Duration::from_micros(200));
        }
        let asked = desk.log().draws.len() - before;
        assert!((10..=50).contains(&asked), "{asked} times in 10 s");
        assert!(desk.log().closed.is_empty(), "occlusion isn't a loss");
        desk.log().later = 0;
        desk.advance_until(|desk| desk.presented.try_recv().is_ok());
        assert!(desk.run.shell.requests.try_recv().is_err());
    });
    assert!(host.failed.is_empty());
}

#[test]
fn a_screen_without_pixels_draws_nothing_until_it_has_some() {
    for mode in [RendererMode::Gpu, RendererMode::Cpu] {
        let mut host = animated(mode);
        play(&mut host, dx12(), move |desk| {
            let path = |height| {
                let mut path = display("0", 0, 8, 96);
                path.pixels.height = height;
                path
            };
            desk.run.shell.sync(vec![path(0)]);
            if mode == RendererMode::Gpu {
                desk.run.shell.handle();
            }
            desk.pass(FRAME);
            desk.quiet();
            assert!(desk.log().draws.is_empty());
            desk.run.shell.sync(vec![path(8)]);
            if mode == RendererMode::Gpu {
                desk.presents(1);
            } else {
                desk.copy(desk.frame(), LIGHT);
            }
        });
    }
}

#[test]
fn a_lost_software_adapter_is_reopened_behind_the_last_picture() {
    let mut host = animated(RendererMode::Cpu);
    host.shaders.insert(1, scene());
    host.shaders.insert(2, scene());
    let lost = Arc::new(Mutex::new(false));
    let lose = Arc::clone(&lost);
    let setup = |devices: &mut Devices| {
        warp_losing(devices, Duration::ZERO, lost);
    };
    play_on(&mut host, dx12(), setup, move |desk| {
        desk.screens(3);
        for _ in 0..3 {
            desk.copy(desk.frame(), LIGHT);
        }
        let waiting = desk.next();
        assert_eq!(waiting.id, 3, "the shaders' cells didn't change");
        *lose.lock().unwrap() = true;
        desk.advance_until(|_| !*lose.lock().unwrap());
        desk.copy(waiting, LIGHT);
        // The grid on screen 3 plays on while the shaders wait, even if
        // their windows need a new copy.
        desk.damage(1);
        desk.damage(2);
        for _ in 0..3 {
            let frame = desk.next();
            assert_eq!(frame.id, 3);
            desk.copy(frame, LIGHT);
        }
        desk.pass(FIRST);
        let mut shaders = BTreeSet::new();
        while shaders.len() < 2 {
            let frame = desk.next();
            let id = frame.id;
            if desk.copy(frame, LIGHT) == TINT {
                shaders.insert(id);
            }
        }
        assert_eq!(shaders, [1, 2].into());
        assert!(desk.run.shell.requests.try_recv().is_err(), "same windows");
    });
    assert!(host.failed.is_empty(), "{:?}", host.failed);
    // Closing the desk can close the adapter again.
    assert!(software_names(&host).starts_with(&[WARP, None, WARP]));
}

#[test]
fn a_software_adapter_that_keeps_failing_is_explained_on_its_screens_only() {
    let mut host = animated(RendererMode::Cpu);
    host.shaders.insert(1, scene());
    let lost = Arc::new(Mutex::new(false));
    let lose = Arc::clone(&lost);
    let setup = |devices: &mut Devices| {
        warp_losing(devices, Duration::ZERO, lost);
    };
    play_on(&mut host, dx12(), setup, move |desk| {
        desk.screens(1);
        for delay in [FIRST, SECOND] {
            assert_eq!(desk.copy(desk.next(), LIGHT), TINT);
            *lose.lock().unwrap() = true;
            desk.advance_until(|_| !*lose.lock().unwrap());
            desk.damage(1);
            desk.quiet();
            desk.pass(delay);
        }
        assert_eq!(desk.copy(desk.next(), LIGHT), TINT);
        *lose.lock().unwrap() = true;
        desk.advance_until(|_| !*lose.lock().unwrap());
        // The error wallpaper is a grid and needs no adapter.
        for _ in 0..3 {
            assert_ne!(desk.copy(desk.next(), LIGHT), TINT);
        }
    });
    let names = software_names(&host);
    assert_eq!(names, [WARP, None, WARP, None, WARP, None]);
    let [(1, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("device lost"), "{message}");
}

#[test]
fn a_frame_beyond_the_gpus_limits_is_drawn_by_the_cpu() {
    for mode in [RendererMode::Gpu, RendererMode::Auto] {
        let mut host = animated(mode);
        if mode == RendererMode::Auto {
            host.shaders.insert(1, scene());
        }
        let setup = |devices: &mut Devices| {
            warp_losing(devices, Duration::ZERO, Arc::default());
        };
        play_on(&mut host, dx12(), setup, |desk| {
            desk.log().too_big = true;
            desk.screens(1);
            desk.run.shell.handle();
            desk.back_to_gdi(1);
            desk.copy(desk.next(), LIGHT);
            assert_eq!(desk.opened(1), 1, "another window wouldn't help");
        });
        let failed: Vec<_> = host.failed.iter().map(|f| f.1.as_str()).collect();
        match mode {
            RendererMode::Gpu => assert!(failed[0].contains("texture limit"), "{failed:?}"),
            _ => assert!(failed.is_empty(), "{failed:?}"),
        }
    }
}
