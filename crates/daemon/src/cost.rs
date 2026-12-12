//! What each screen costs, measured as it draws: heavy screens (ADR 0024)
//! and the shader budget guard.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use asciimural_ipc::{Heavy, HeavyReason};
use asciimural_platform::{Drawn, RendererMode};

/// A screen is heavy above this share of one core...
pub const HEAVY_SHARE: f64 = 0.05;
/// ...averaged over this long.
pub const HEAVY_WINDOW: Duration = Duration::from_secs(10);
/// One measurement window.
pub const WINDOW: Duration = Duration::from_secs(1);
/// The shader budget, as `asciimural check` measures it at 1920×1080 and
/// 12 px (about 30,000 cells): GPU time per frame...
pub const GPU_BUDGET: Duration = Duration::from_millis(2);
/// ...or share of one core on the software adapter.
pub const SOFTWARE_BUDGET: f64 = 0.05;
/// Cells the budgets are defined for; larger grids get proportionally more.
pub const BUDGET_CELLS: f64 = 30_000.0;
/// Consecutive windows over budget before the guard acts.
pub const OVER_FOR: u32 = 3;

/// One finished window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Window {
    pub span: Duration,
    pub cpu: Duration,
    pub frames: u32,
    /// GPU time summed over the frames that had a measurement.
    pub gpu: Duration,
    pub gpu_frames: u32,
    pub software: bool,
    pub video_memory: u64,
}

impl Window {
    pub fn cpu_share(&self) -> f64 {
        share(self.cpu, self.span)
    }

    pub fn gpu_per_frame(&self) -> Option<Duration> {
        (self.gpu_frames > 0).then(|| self.gpu / self.gpu_frames)
    }

    pub fn cpu_per_frame(&self) -> Duration {
        self.cpu.checked_div(self.frames).unwrap_or_default()
    }
}

fn share(time: Duration, span: Duration) -> f64 {
    if span.is_zero() {
        0.0
    } else {
        time.as_secs_f64() / span.as_secs_f64()
    }
}

/// What the guard wants done about a shader.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Fine,
    /// Over budget for [`OVER_FOR`] windows: halve the frame rate.
    SlowDown(String),
    /// Over budget at the slowest rate too: stop it.
    Stop(String),
}

/// One screen's meter.
#[derive(Default)]
pub struct Meter {
    since: Option<Instant>,
    current: Window,
    history: VecDeque<Window>,
    over: u32,
    /// The guard slowed the shader down (reported as heavy).
    pub slowed: bool,
}

impl Meter {
    /// Adds a drawn frame; returns the window it completed, if any.
    pub fn record(&mut self, drawn: &Drawn, now: Instant) -> Option<Window> {
        let Some(since) = self.since else {
            // The first draw opens the adapter, compiles the pipeline and
            // allocates buffers. Its cost isn't recurring work.
            self.since = Some(now);
            return None;
        };
        let w = &mut self.current;
        w.cpu += drawn.cpu;
        if drawn.presented {
            w.frames += 1;
        }
        if let Some(g) = drawn.gpu {
            w.gpu += g;
            w.gpu_frames += 1;
        }
        w.software |= drawn.software;
        w.video_memory = drawn.video_memory;
        let span = now.saturating_duration_since(since);
        if span < WINDOW {
            return None;
        }
        let mut done = std::mem::take(&mut self.current);
        done.span = span;
        self.since = Some(now);
        self.history.push_back(done);
        let mut total = Duration::ZERO;
        for w in self.history.iter().rev() {
            total += w.span;
        }
        while total > HEAVY_WINDOW + WINDOW
            && let Some(old) = self.history.pop_front()
        {
            total -= old.span;
        }
        Some(done)
    }

    pub fn starting(&self) -> bool {
        self.since.is_none()
    }

    /// Forgets everything, for a new wallpaper or renderer.
    pub fn reset(&mut self) {
        *self = Meter::default();
    }

    /// Drawing stopped (paused, idle) or its grid changed: the next draw
    /// starts a new window, the guard's streak starts over, and averages
    /// cover only the drawing that follows. A slowdown stays.
    pub fn interrupt(&mut self) {
        *self = Meter {
            slowed: self.slowed,
            ..Meter::default()
        };
    }

    /// The share of one core over the last [`HEAVY_WINDOW`].
    pub fn cpu_share(&self) -> f64 {
        let (cpu, span) = self
            .history
            .iter()
            .fold((Duration::ZERO, Duration::ZERO), |(c, s), w| {
                (c + w.cpu, s + w.span)
            });
        share(cpu, span)
    }

    /// Averages over the last [`HEAVY_WINDOW`]: frames per second, CPU and
    /// GPU time per frame.
    pub fn averages(&self) -> (f64, Duration, Option<Duration>) {
        let mut sum = Window::default();
        for w in &self.history {
            sum.span += w.span;
            sum.cpu += w.cpu;
            sum.frames += w.frames;
            sum.gpu += w.gpu;
            sum.gpu_frames += w.gpu_frames;
        }
        let fps = if sum.span.is_zero() {
            0.0
        } else {
            f64::from(sum.frames) / sum.span.as_secs_f64()
        };
        (fps, sum.cpu_per_frame(), sum.gpu_per_frame())
    }

    /// Whether the screen is heavy, and why. `mode` is its renderer setting.
    pub fn heavy(&self, mode: RendererMode) -> Option<Heavy> {
        let full: Duration = self.history.iter().map(|w| w.span).sum();
        let software = self.history.back().is_some_and(|w| w.software);
        let share = self.cpu_share();
        let percent = format!("{:.1}% of a core", share * 100.0);
        if software && mode != RendererMode::Cpu {
            return Some(Heavy {
                reason: HeavyReason::SoftwareNoGpu,
                detail: format!("software adapter: no GPU · {percent}"),
            });
        }
        if self.slowed {
            return Some(Heavy {
                reason: HeavyReason::SlowShader,
                detail: format!("slow shader: frame rate lowered · {percent}"),
            });
        }
        if full < HEAVY_WINDOW || share <= HEAVY_SHARE {
            return None;
        }
        Some(if software {
            Heavy {
                reason: HeavyReason::SoftwareChosen,
                detail: format!("software adapter: chosen · {percent}"),
            }
        } else {
            Heavy {
                reason: HeavyReason::Busy,
                detail: percent,
            }
        })
    }

    /// The budget guard for a shader of `cells` cells: checks the window
    /// that just finished. `at_minimum`: it already runs at the slowest
    /// rate.
    pub fn guard(&mut self, window: &Window, cells: u64, at_minimum: bool) -> Verdict {
        let scale = (cells as f64 / BUDGET_CELLS).max(1.0);
        let over = if window.software {
            let budget = SOFTWARE_BUDGET * scale;
            let share = window.cpu_share();
            (share > budget).then(|| {
                format!(
                    "it takes {:.1}% of a core on the software adapter (budget {:.1}% for this screen)",
                    share * 100.0,
                    budget * 100.0
                )
            })
        } else {
            let budget = GPU_BUDGET.mul_f64(scale);
            // A window without a GPU sample says nothing either way.
            let Some(t) = window.gpu_per_frame() else {
                return Verdict::Fine;
            };
            (t > budget).then(|| {
                format!(
                    "it takes {:.2} ms of GPU time per frame (budget {:.2} ms for this screen)",
                    t.as_secs_f64() * 1000.0,
                    budget.as_secs_f64() * 1000.0
                )
            })
        };
        let Some(why) = over else {
            self.over = 0;
            return Verdict::Fine;
        };
        self.over += 1;
        if self.over < OVER_FOR {
            return Verdict::Fine;
        }
        self.over = 0;
        if at_minimum {
            Verdict::Stop(why)
        } else {
            self.slowed = true;
            Verdict::SlowDown(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(cpu_ms: u64, gpu_ms: Option<u64>, software: bool) -> Drawn {
        Drawn {
            presented: true,
            cpu: Duration::from_millis(cpu_ms),
            gpu: gpu_ms.map(Duration::from_millis),
            software,
            video_memory: 0,
        }
    }

    /// Feeds `fps` frames per second for `secs` seconds; returns the
    /// windows that finished.
    fn feed(meter: &mut Meter, start: Instant, secs: u32, fps: u32, d: Drawn) -> Vec<Window> {
        let mut out = Vec::new();
        for i in 0..secs * fps {
            let now = start + Duration::from_secs_f64(f64::from(i + 1) / f64::from(fps));
            out.extend(meter.record(&d, now));
        }
        out
    }

    #[test]
    fn opening_the_adapter_does_not_count_against_the_wallpaper() {
        let mut m = Meter::default();
        for _ in 0..2 {
            let start = Instant::now();
            assert!(m.starting());
            assert!(m.record(&drawn(250, None, true), start).is_none());
            assert!(!m.starting());
            let windows = feed(&mut m, start, 1, 30, drawn(1, None, true));
            assert_eq!(windows.len(), 1);
            assert_eq!(windows[0].frames, 30);
            assert_eq!(windows[0].cpu, Duration::from_millis(30));
            assert_eq!(m.guard(&windows[0], 30_000, false), Verdict::Fine);
            m.reset();
        }
    }

    #[test]
    fn light_screens_are_not_heavy() {
        let mut m = Meter::default();
        feed(&mut m, Instant::now(), 12, 30, drawn(0, None, false));
        assert_eq!(m.heavy(RendererMode::Auto), None);
        let (fps, _, gpu) = m.averages();
        assert!((fps - 30.0).abs() < 1.0, "{fps}");
        assert_eq!(gpu, None);
    }

    #[test]
    fn busy_after_ten_seconds() {
        let mut m = Meter::default();
        let start = Instant::now();
        // 3 ms per frame at 30 fps: 9% of a core.
        feed(&mut m, start, 5, 30, drawn(3, None, false));
        assert_eq!(m.heavy(RendererMode::Auto), None, "too early to tell");
        feed(
            &mut m,
            start + Duration::from_secs(5),
            7,
            30,
            drawn(3, None, false),
        );
        let h = m.heavy(RendererMode::Auto).unwrap();
        assert_eq!(h.reason, HeavyReason::Busy);
        assert!(h.detail.starts_with('9'), "{}", h.detail);
    }

    #[test]
    fn software_without_gpu_is_heavy_at_once() {
        let mut m = Meter::default();
        feed(&mut m, Instant::now(), 2, 30, drawn(0, None, true));
        let h = m.heavy(RendererMode::Auto).unwrap();
        assert_eq!(h.reason, HeavyReason::SoftwareNoGpu);
        assert_eq!(m.heavy(RendererMode::Cpu), None, "chosen and cheap");
    }

    #[test]
    fn guard_slows_then_stops() {
        let mut m = Meter::default();
        let w = Window {
            span: WINDOW,
            frames: 30,
            gpu: Duration::from_millis(90),
            gpu_frames: 30,
            ..Window::default()
        };
        assert_eq!(m.guard(&w, 30_000, false), Verdict::Fine);
        assert_eq!(m.guard(&w, 30_000, false), Verdict::Fine);
        assert!(matches!(m.guard(&w, 30_000, false), Verdict::SlowDown(_)));
        assert!(m.slowed);
        // A screen with twice the cells has twice the budget: 3 ms fits.
        assert_eq!(m.guard(&w, 60_000, false), Verdict::Fine);
        for _ in 0..2 {
            assert_eq!(m.guard(&w, 30_000, true), Verdict::Fine);
        }
        let Verdict::Stop(why) = m.guard(&w, 30_000, true) else {
            panic!("expected a stop")
        };
        assert!(why.contains("3.00 ms of GPU time"), "{why}");
        // Software: share of a core.
        let soft = Window {
            span: WINDOW,
            frames: 30,
            cpu: Duration::from_millis(40),
            software: true,
            ..Window::default()
        };
        for _ in 0..5 {
            assert_eq!(m.guard(&soft, 30_000, false), Verdict::Fine);
        }
    }

    #[test]
    fn pauses_and_unmeasured_windows_do_not_count() {
        let mut m = Meter::default();
        let w = Window {
            span: WINDOW,
            frames: 30,
            gpu: Duration::from_millis(90),
            gpu_frames: 30,
            ..Window::default()
        };
        let unmeasured = Window {
            gpu_frames: 0,
            gpu: Duration::ZERO,
            ..w
        };
        assert_eq!(m.guard(&w, 30_000, false), Verdict::Fine);
        assert_eq!(m.guard(&w, 30_000, false), Verdict::Fine);
        // No sample neither breaks nor extends the streak...
        assert_eq!(m.guard(&unmeasured, 30_000, false), Verdict::Fine);
        // ...but a pause starts it over.
        m.interrupt();
        assert_eq!(m.guard(&w, 30_000, false), Verdict::Fine);
        assert_eq!(m.guard(&w, 30_000, false), Verdict::Fine);
        assert!(matches!(m.guard(&w, 30_000, false), Verdict::SlowDown(_)));
        m.interrupt();
        assert!(m.slowed, "a slowdown outlasts a pause");
        assert!(m.starting());
    }
}
