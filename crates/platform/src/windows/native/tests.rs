//! Drive the same Host loop without opening windows or messaging Explorer.

use super::*;
use crate::{Adapters, Frame, KeyboardEvent, MouseMode, PointerEvent};
use asciimural_core::{Cell, Grid, Placement, Rgb};

struct Still {
    grid: Grid,
    dirty: bool,
    shown: usize,
    connected: bool,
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
    fn redraw(&mut self, _: ScreenId) {
        self.dirty = true;
    }
    fn desktop_error(&mut self, message: &str) {
        self.error = Some(message.into());
    }
    fn screen(&mut self, _: &Screen) {
        self.connected = true;
        self.dirty = true;
    }
    fn screen_removed(&mut self, _: ScreenId) {
        self.connected = false;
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
    fn next_frame(&mut self, _: ScreenId, now: Instant) -> Option<Instant> {
        self.dirty.then_some(now)
    }
    fn frame(&mut self, _: ScreenId, _: Instant) -> Option<Frame<'_>> {
        assert!(self.dirty);
        self.dirty = false;
        Some(Frame {
            picture: Picture::Grid(&self.grid),
            placement: Placement::covering(12.0, 8, 8, Font::bundled().cell_metrics()),
            background: Rgb::BLACK,
        })
    }
    fn adapters(&mut self, _: Adapters) {}
    fn shown(&mut self, _: ScreenId, _: Instant, drawn: Drawn) {
        assert!(self.connected && drawn.presented);
        self.shown += 1;
    }
}

#[test]
fn static_surface_repaints_on_damage_then_keeps_serving_after_stack_loss() {
    let mut host = Still {
        grid: Grid::new(1, 1, Cell::blank(Rgb::WHITE, Rgb::BLACK)),
        dirty: false,
        connected: false,
        shown: 0,
        error: None,
        quit: false,
    };
    let (send, events) = mpsc::channel();
    let screen = Screen {
        id: PRIMARY,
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
    send.send(Event::Attached(screen, pump)).unwrap();
    let shell = std::thread::spawn(move || {
        for i in 0..2 {
            let canvas = receive
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_eq!(canvas.format(), PixelFormat::Bgra);
            send.send(Event::Presented(canvas)).unwrap();
            if i == 0 {
                send.send(Event::Invalidate).unwrap();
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
    assert!(!host.connected && host.quit);
    assert_eq!(host.error.as_deref(), Some("stack lost"));
}
