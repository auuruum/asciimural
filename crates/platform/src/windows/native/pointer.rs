//! Input crosses two boundaries: the native probe must prove a bare hit for
//! actions, and the Host must still be in the generation that observed it.

#[cfg(windows)]
pub(super) mod win32;

use std::mem;
use std::sync::{Condvar, Mutex, mpsc::Sender};
use std::time::{Duration, Instant};

use super::Event;
use crate::{Area, Button, Host, MouseMode, PointerEvent, ScreenId};

const MAX_AGE: Duration = Duration::from_millis(100);
const MAX_PENDING: usize = 32;

type Point = (i32, i32);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Desktop {
    pid: u32,
    icons: usize,
    host: usize,
    worker: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Location {
    id: ScreenId,
    x: f32,
    y: f32,
    bare: bool,
}

fn locate(screens: &[(ScreenId, Area)], (x, y): Point, bare: bool) -> Option<Location> {
    let mut matching = screens.iter().filter_map(|&(id, a)| {
        let x = i64::from(x) - i64::from(a.x);
        let y = i64::from(y) - i64::from(a.y);
        (x >= 0 && x < i64::from(a.width) && y >= 0 && y < i64::from(a.height)).then_some(
            Location {
                id,
                x: x as f32,
                y: y as f32,
                bare,
            },
        )
    });
    let first = matching.next()?;
    matching.next().is_none().then_some(first)
}

#[derive(Clone, Copy)]
enum Sample {
    Hover(Option<Location>),
    Button(Location, Button, bool),
    Wheel(Location, f32, f32),
}

struct State {
    mode: MouseMode,
    desktop: Option<(Desktop, Vec<(ScreenId, Area)>)>,
    generation: u64,
    queued: Vec<(Sample, Instant)>,
    notified: bool,
    stopped: bool,
}

pub(super) struct Input {
    state: Mutex<State>,
    changed: Condvar,
    events: Sender<Event>,
}

impl Input {
    pub fn new(mode: MouseMode, events: Sender<Event>) -> Self {
        Self {
            state: Mutex::new(State {
                mode,
                desktop: None,
                generation: 0,
                queued: Vec::new(),
                notified: false,
                stopped: false,
            }),
            changed: Condvar::new(),
            events,
        }
    }

    fn notify(&self, state: &mut State) {
        if !mem::replace(&mut state.notified, true) {
            let _ = self.events.send(Event::Mouse);
        }
    }

    fn reset(&self, state: &mut State) {
        state.generation += 1;
        state.queued.clear();
        self.notify(state);
        self.changed.notify_one();
    }

    pub fn set_mode(&self, mode: MouseMode) {
        let mut state = self.state.lock().unwrap();
        if state.mode != mode {
            state.mode = mode;
            self.reset(&mut state);
        }
    }

    fn set_desktop(&self, desktop: Option<(Desktop, Vec<(ScreenId, Area)>)>) {
        let mut state = self.state.lock().unwrap();
        if state.desktop != desktop {
            state.desktop = desktop;
            self.reset(&mut state);
        }
    }

    fn invalidate(&self) {
        let mut state = self.state.lock().unwrap();
        self.reset(&mut state);
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.stopped = true;
        self.reset(&mut state);
    }

    fn submit(&self, generation: u64, sample: Sample, at: Instant) {
        let mut state = self.state.lock().unwrap();
        if state.generation != generation || state.mode == MouseMode::Off || state.stopped {
            return;
        }
        if let (Sample::Hover(Some(next)), Some((Sample::Hover(Some(prev)), stamp))) =
            (sample, state.queued.last_mut())
            && (next.id, next.bare) == (prev.id, prev.bare)
        {
            *prev = next;
            *stamp = at;
        } else if state.queued.len() < MAX_PENDING {
            state.queued.push((sample, at));
        } else {
            // Losing a release or a leave is a state boundary, not permission
            // to replay the rest of the gesture.
            self.reset(&mut state);
        }
        self.notify(&mut state);
    }

    pub fn dispatch(&self, host: &mut dyn Host, delivery: &mut Delivery) {
        let (generation, mode, samples) = {
            let mut state = self.state.lock().unwrap();
            state.notified = false;
            (state.generation, state.mode, mem::take(&mut state.queued))
        };
        let mut emit = |id, event| host.pointer(id, event, Instant::now());
        if delivery.generation != generation {
            delivery.generation = generation;
            delivery.leave(&mut emit);
        }
        for (sample, at) in samples {
            if self.state.lock().unwrap().generation != generation {
                delivery.leave(&mut emit);
                break;
            }
            if at.elapsed() > MAX_AGE {
                self.invalidate();
                delivery.leave(&mut emit);
                break;
            }
            delivery.sample(mode, sample, &mut emit);
        }
    }
}

#[derive(Default)]
pub(super) struct Delivery {
    generation: u64,
    hover: Option<Location>,
    down: u8,
}

impl Delivery {
    pub fn leave(&mut self, emit: &mut impl FnMut(ScreenId, PointerEvent)) {
        self.down = 0;
        if let Some(old) = self.hover.take() {
            emit(old.id, PointerEvent::Left);
        }
    }

    fn hover(&mut self, next: Option<Location>, emit: &mut impl FnMut(ScreenId, PointerEvent)) {
        if next == self.hover {
            return;
        }
        if let Some(old) = self.hover
            && next.is_none_or(|p| p.id != old.id || (old.bare && !p.bare))
        {
            self.leave(emit);
        }
        self.hover = next;
        if let Some(Location { id, x, y, .. }) = next {
            emit(id, PointerEvent::Moved { x, y });
        }
    }

    fn sample(
        &mut self,
        mode: MouseMode,
        sample: Sample,
        emit: &mut impl FnMut(ScreenId, PointerEvent),
    ) {
        match (mode, sample) {
            (MouseMode::Off, _) => self.leave(emit),
            (_, Sample::Hover(hit)) => self.hover(
                hit.filter(|p| p.bare || mode == MouseMode::Everywhere),
                emit,
            ),
            (_, Sample::Button(p, button, pressed)) if p.bare => {
                self.hover(Some(p), emit);
                let mask = match button {
                    Button::Left => 1,
                    Button::Right => 2,
                    Button::Middle => 4,
                };
                if pressed {
                    self.down |= mask;
                } else if self.down & mask != 0 {
                    self.down &= !mask;
                } else {
                    return;
                }
                emit(
                    p.id,
                    PointerEvent::Button {
                        button,
                        pressed,
                        x: p.x,
                        y: p.y,
                    },
                );
            }
            (_, Sample::Wheel(p, dx, dy)) if p.bare => {
                self.hover(Some(p), emit);
                emit(p.id, PointerEvent::Scroll { dx, dy });
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests;
