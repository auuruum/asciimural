//! The GPU setting through the same Host loop, with the real selection
//! policy over fake GPUs: what opens, what is reported, and what happens
//! when the setting changes or its GPU is missing.

use asciimural_shader::Offer;
use wgpu::{AdapterInfo, Backend, DeviceType};

use super::super::graphics::{Api, Kind};
use super::auto::{Desk, FRAME, LIGHT, dx12, play, play_on};
use super::shader::{WARP, scene, software_names, warp};
use super::*;

const IRIS: &str = "Iris";
const GEFORCE: &str = "GeForce";

fn gpus(names: &[&str]) -> Vec<Offer> {
    let offer = |name: &&str| Offer {
        info: AdapterInfo {
            name: name.to_string(),
            ..AdapterInfo::new(
                if *name == IRIS {
                    DeviceType::IntegratedGpu
                } else {
                    DeviceType::DiscreteGpu
                },
                Backend::Dx12,
            )
        },
        compute: true,
        presents: true,
    };
    names.iter().map(offer).collect()
}

fn named(name: &str) -> GpuPreference {
    GpuPreference::Named(name.into())
}

fn host(mode: RendererMode, preference: GpuPreference) -> Still {
    let mut host = still();
    host.mode = mode;
    host.preference = preference;
    host.ticks_per_color = Some(1);
    host
}

/// The GPUs that presented `id` in turn, and the reasons there was none.
fn seen(host: &Still, id: ScreenId) -> Vec<&str> {
    let of = host.gpus.iter().filter(|g| g.0 == id);
    of.map(|(_, gpu)| match gpu {
        ScreenGpu::Unused => "unused",
        ScreenGpu::Used(gpu) => &gpu.name,
        ScreenGpu::Unavailable(reason) => reason,
    })
    .collect()
}

fn gpu_window(desk: &mut Desk, id: ScreenId) {
    assert_eq!(desk.run.shell.handle(), Request::Window(id, Kind::Dxgi));
    desk.presents(id);
}

#[test]
fn every_screen_gets_the_gpu_the_setting_asks_for() {
    for (preference, gpu) in [
        (GpuPreference::Auto, IRIS),
        (GpuPreference::PowerSaving, IRIS),
        (GpuPreference::HighPerformance, GEFORCE),
        (named(GEFORCE), GEFORCE),
    ] {
        let mut host = host(RendererMode::Gpu, preference);
        play(&mut host, dx12(), |desk| {
            desk.log.lock().unwrap().gpus = gpus(&[GEFORCE, IRIS]);
            desk.screens(1);
            gpu_window(desk, 1);
        });
        assert_eq!(seen(&host, 1), [gpu]);
        assert!(host.failed.is_empty());
    }
}

#[test]
fn a_gpu_that_cannot_present_on_one_screen_only_matters_there() {
    let mut host = host(RendererMode::Gpu, GpuPreference::Auto);
    play(&mut host, dx12(), |desk| {
        let mut log = desk.log.lock().unwrap();
        log.gpus = gpus(&[IRIS, GEFORCE]);
        log.blind.insert((2, IRIS.into()));
        drop(log);
        desk.screens(2);
        desk.run.shell.handle();
        desk.run.shell.handle();
        desk.presents(1);
        desk.presents(2);
    });
    assert_eq!(seen(&host, 1), [IRIS]);
    assert_eq!(seen(&host, 2), [GEFORCE]);
    assert!(host.failed.is_empty());
}

#[test]
fn an_explicit_gpu_that_cannot_present_is_explained_not_replaced() {
    let mut host = host(RendererMode::Gpu, named(IRIS));
    play(&mut host, dx12(), |desk| {
        let mut log = desk.log.lock().unwrap();
        log.gpus = gpus(&[IRIS, GEFORCE]);
        log.blind.insert((2, IRIS.into()));
        drop(log);
        desk.screens(2);
        desk.run.shell.handle();
        desk.run.shell.handle();
        desk.presents(1);
        desk.back_to_gdi(2);
        desk.copy(desk.next(), LIGHT);
    });
    assert_eq!(seen(&host, 1), [IRIS], "the other screen keeps it");
    let [(2, message)] = host.failed.as_slice() else {
        panic!("{:?}", host.failed)
    };
    assert!(message.contains("Iris (Dx12, IntegratedGpu) can't present"));
    assert!(message.contains("Choose another GPU"), "{message}");
}

#[test]
fn a_missing_gpu_is_explained_and_never_replaced_by_another() {
    // `gpu`: the screen says so and keeps working.
    let mut required = host(RendererMode::Gpu, named("Radeon"));
    play(&mut required, dx12(), |desk| {
        desk.log.lock().unwrap().gpus = gpus(&[IRIS]);
        desk.screens(1);
        desk.copy(desk.frame(), LIGHT);
        desk.copy(desk.next(), LIGHT);
        assert_eq!(desk.log.lock().unwrap().probes, 1, "not on every frame");
    });
    let [(1, message)] = required.failed.as_slice() else {
        panic!("{:?}", required.failed)
    };
    let reason = "the GPU \"Radeon\" was not found (found: Iris)";
    assert!(message.contains(reason), "{message}");
    assert_eq!(seen(&required, 1), [reason]);

    // `auto`: a shader runs on the software adapter, with the reason.
    let mut auto = host(RendererMode::Auto, named("Radeon"));
    auto.shaders.insert(1, scene());
    let setup = |devices: &mut Devices| {
        warp(devices, Duration::ZERO);
    };
    play_on(&mut auto, dx12(), setup, |desk| {
        desk.log.lock().unwrap().gpus = gpus(&[IRIS]);
        desk.screens(1);
        desk.copy(desk.frame(), LIGHT);
    });
    assert!(auto.failed.is_empty(), "{:?}", auto.failed);
    assert_eq!(software_names(&auto).last(), Some(&WARP));
    assert_eq!(seen(&auto, 1), [reason]);
}

#[test]
fn a_new_gpu_setting_moves_gpu_screens_to_a_fresh_window() {
    let mut host = host(RendererMode::Gpu, GpuPreference::Auto);
    host.preferences_on_wake = vec![named(GEFORCE), named("Radeon"), GpuPreference::Auto];
    host.quit_after_wakes = 4;
    play(&mut host, dx12(), |desk| {
        desk.log.lock().unwrap().gpus = gpus(&[IRIS, GEFORCE]);
        desk.screens(1);
        gpu_window(desk, 1);
        desk.run.shell.quit();
        assert!(matches!(desk.run.shell.handle(), Request::Release(_)));
        assert_eq!(desk.run.shell.handle(), Request::Replace(1));
        desk.presents(1);
        // A missing one closes the GPU instead of staying on the old one.
        desk.run.shell.quit();
        desk.back_to_gdi(1);
        desk.copy(desk.next(), LIGHT);
        // The next setting starts afresh.
        desk.run.shell.quit();
        gpu_window(desk, 1);
    });
    let seen = seen(&host, 1);
    let used: Vec<_> = seen.iter().filter(|s| **s != "unused").collect();
    assert_eq!(used.len(), 4, "{seen:?}");
    assert_eq!([used[0], used[1], used[3]], [&IRIS, &GEFORCE, &IRIS]);
    assert!(used[2].contains("\"Radeon\" was not found"), "{seen:?}");
    assert_eq!(host.failed.len(), 1);
}

#[test]
fn screens_that_need_no_gpu_never_look_for_one() {
    let mut host = host(RendererMode::Cpu, GpuPreference::Auto);
    host.modes.insert(2, RendererMode::Auto);
    host.preferences_on_wake = vec![GpuPreference::HighPerformance, named(GEFORCE)];
    host.quit_after_wakes = 3;
    play(&mut host, dx12(), |desk| {
        desk.screens(2);
        for _ in 0..2 {
            desk.round(2, |_| LIGHT);
            desk.run.shell.quit();
        }
        desk.round(2, |_| LIGHT);
        assert_eq!(desk.log.lock().unwrap().probes, 0);
    });
    assert!(host.gpus.is_empty(), "{:?}", host.gpus);
}

#[test]
fn a_chosen_gpu_that_disappears_is_waited_for_then_explained() {
    let mut host = host(RendererMode::Gpu, named(GEFORCE));
    play(&mut host, dx12(), |desk| {
        desk.log.lock().unwrap().gpus = gpus(&[IRIS, GEFORCE]);
        desk.screens(1);
        gpu_window(desk, 1);
        // An external GPU is unplugged.
        let mut log = desk.log.lock().unwrap();
        log.gpus = gpus(&[IRIS]);
        drop(log);
        desk.hang();
        for delay in [Duration::from_millis(500), Duration::from_secs(3)] {
            let probes = desk.log.lock().unwrap().probes;
            desk.quiet();
            assert_eq!(desk.log.lock().unwrap().probes, probes, "not before");
            desk.pass(delay);
            desk.advance_until(|desk| desk.log.lock().unwrap().probes > probes);
        }
        desk.back_to_gdi(1);
        desk.pass(FRAME);
        desk.copy(desk.frame(), LIGHT);
        assert_eq!(desk.log.lock().unwrap().opened.len(), 1, "never on Iris");
    });
    let last = seen(&host, 1).pop().unwrap();
    assert!(
        last.contains("\"GeForce\" was not found (found: Iris)"),
        "{last}"
    );
    assert_eq!(host.failed.len(), 1);
}

#[test]
fn shaders_ask_for_compute_and_grids_do_not() {
    let mut host = host(RendererMode::Gpu, GpuPreference::Auto);
    host.shaders.insert(2, scene());
    play(&mut host, dx12(), |desk| {
        desk.screens(2);
        desk.run.shell.handle();
        desk.run.shell.handle();
        desk.presents(1);
        desk.presents(2);
        let log = desk.log.lock().unwrap();
        let compute: Vec<_> = log.requests.iter().map(|r| r.compute).collect();
        assert_eq!(compute, [false, true]);
        assert!(log.opened.iter().all(|o| o.1 == Api::Dx12));
    });
}
