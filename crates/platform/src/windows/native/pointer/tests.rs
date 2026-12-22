use std::sync::mpsc;

use super::super::tests::still;
use super::*;

const LEFT: Area = Area {
    x: -2560,
    y: -300,
    width: 2560,
    height: 1440,
};
const RIGHT: Area = Area {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};

#[test]
fn signed_physical_geometry_not_scaled_positions_routes_across_edges() {
    let screens = [(1, LEFT), (2, RIGHT)];
    let p = locate(&screens, (-1, 200), true).unwrap();
    assert_eq!((p.id, p.x, p.y), (1, 2559.0, 500.0));
    let p = locate(&screens, (0, 200), false).unwrap();
    assert_eq!((p.id, p.x, p.y), (2, 0.0, 200.0));
    assert!(locate(&screens, (1920, 200), true).is_none());
    assert!(locate(&screens, (0, -1), true).is_none());
    assert!(locate(&[(1, LEFT), (2, LEFT)], (-1, 0), true).is_none());
    let far = Area { x: -65_000, ..LEFT };
    assert_eq!(locate(&[(3, far)], (-64_999, 0), true).unwrap().x, 1.0);
}

#[test]
fn mode_filters_actions_and_clears_a_desktop_drag_over_apps() {
    let bare = locate(&[(1, LEFT)], (-100, 10), true).unwrap();
    let app = Location {
        x: 400.0,
        bare: false,
        ..bare
    };
    for (mode, motion_over_app) in [
        (MouseMode::Desktop, false),
        (MouseMode::Everywhere, true),
        (MouseMode::Off, false),
    ] {
        let mut d = Delivery::default();
        let mut seen = Vec::new();
        for sample in [
            Sample::Hover(Some(bare)),
            Sample::Button(bare, Button::Left, true),
            Sample::Wheel(bare, 0.5, -1.0),
            Sample::Hover(Some(app)),
            Sample::Button(app, Button::Left, false),
            Sample::Wheel(app, 0.0, 1.0),
            Sample::Hover(Some(bare)),
            Sample::Button(bare, Button::Left, false), // inherited release
            Sample::Button(bare, Button::Right, true),
            Sample::Button(bare, Button::Right, false),
        ] {
            d.sample(mode, sample, &mut |id, event| seen.push((id, event)));
        }
        if mode == MouseMode::Off {
            assert!(seen.is_empty());
            continue;
        }
        assert_eq!(
            seen.iter()
                .filter(|(_, e)| *e == PointerEvent::Left)
                .count(),
            1
        );
        assert_eq!(
            seen.iter()
                .filter(|(_, e)| matches!(e, PointerEvent::Moved { x, .. } if *x == app.x))
                .count(),
            usize::from(motion_over_app)
        );
        let actions: Vec<_> = seen
            .iter()
            .filter_map(|&(_, event)| match event {
                PointerEvent::Scroll { .. } | PointerEvent::Button { .. } => Some(event),
                _ => None,
            })
            .collect();
        let button = |button, pressed| PointerEvent::Button {
            button,
            pressed,
            x: bare.x,
            y: bare.y,
        };
        assert_eq!(
            actions,
            [
                button(Button::Left, true),
                PointerEvent::Scroll { dx: 0.5, dy: -1.0 },
                button(Button::Right, true),
                button(Button::Right, false)
            ]
        );
    }
}

#[test]
fn host_clears_hover_and_discards_queued_input_on_boundaries() {
    let (send, receive) = mpsc::channel();
    let input = Input::new(MouseMode::Desktop, send);
    let mut host = still();
    let mut delivery = Delivery::default();
    let a = locate(&[(1, LEFT)], (-1, 200), true).unwrap();
    let b = locate(&[(2, RIGHT)], (0, 200), true).unwrap();
    let desktop = Desktop {
        pid: 1,
        icons: 2,
        host: 3,
        worker: 4,
    };
    let make_available = || input.set_desktop(Some((desktop, vec![(1, LEFT), (2, RIGHT)])));
    make_available();
    for boundary in 0..4 {
        let generation = input.state.lock().unwrap().generation;
        input.submit(generation, Sample::Hover(Some(a)), Instant::now());
        assert!(matches!(receive.try_recv(), Ok(Event::Mouse)));
        input.dispatch(&mut host, &mut delivery);
        assert_eq!(
            host.pointer_events.pop(),
            Some((1, PointerEvent::Moved { x: a.x, y: a.y }))
        );
        input.submit(
            generation,
            Sample::Button(a, Button::Left, true),
            Instant::now(),
        );
        match boundary {
            0 => input.invalidate(),      // foreground change
            1 => input.set_desktop(None), // lock, disconnect, or sleep
            2 => input.set_desktop(Some((desktop, vec![(2, RIGHT)]))), // topology
            _ => input.set_mode(MouseMode::Off),
        }
        input.submit(generation, Sample::Wheel(a, 0.0, 1.0), Instant::now());
        assert!(matches!(receive.try_recv(), Ok(Event::Mouse)));
        assert!(receive.try_recv().is_err());
        input.dispatch(&mut host, &mut delivery);
        assert_eq!(
            mem::take(&mut host.pointer_events),
            [(1, PointerEvent::Left)]
        );
        make_available();
    }
    input.set_mode(MouseMode::Everywhere);
    let generation = input.state.lock().unwrap().generation;
    input.submit(generation, Sample::Hover(Some(b)), Instant::now());
    input.dispatch(&mut host, &mut delivery);
    assert_eq!(
        host.pointer_events.pop(),
        Some((2, PointerEvent::Moved { x: b.x, y: b.y }))
    );
    input.stop();
    input.dispatch(&mut host, &mut delivery);
    assert_eq!(host.pointer_events, [(2, PointerEvent::Left)]);
}

#[test]
fn a_slow_host_drops_expired_actions_and_abandons_an_overflowed_gesture() {
    let (send, _) = mpsc::channel();
    let input = Input::new(MouseMode::Everywhere, send);
    let mut host = still();
    let mut delivery = Delivery::default();
    let at = Instant::now();
    let a = locate(&[(1, LEFT)], (-1, 200), true).unwrap();
    input.submit(0, Sample::Hover(Some(a)), at);
    input.dispatch(&mut host, &mut delivery);
    host.pointer_events.clear();
    input.submit(0, Sample::Button(a, Button::Left, true), at - MAX_AGE * 2);
    input.dispatch(&mut host, &mut delivery);
    assert_eq!(
        mem::take(&mut host.pointer_events),
        [(1, PointerEvent::Left)]
    );
    let generation = input.state.lock().unwrap().generation;
    input.submit(generation, Sample::Hover(Some(a)), at);
    input.dispatch(&mut host, &mut delivery);
    host.pointer_events.clear();
    for _ in 0..=MAX_PENDING {
        input.submit(generation, Sample::Wheel(a, 0.0, 1.0), at);
    }
    input.dispatch(&mut host, &mut delivery);
    assert_eq!(host.pointer_events, [(1, PointerEvent::Left)]);
}
