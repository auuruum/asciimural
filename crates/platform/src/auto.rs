//! When `renderer = "auto"` moves a screen between the CPU and the GPU
//! (ADR 0021). Shared by the native desktop backends, which do the moving.

use std::time::{Duration, Instant};

/// A screen moves to the GPU once drawing it on the CPU takes more than this
/// share of one core, measured over [`COST_WINDOW`]. Below it, the GPU's
/// memory (driver, swapchain) costs more than the CPU time it would save.
const GPU_ABOVE: f64 = 0.02;
pub(crate) const COST_WINDOW: Duration = Duration::from_secs(3);
/// A screen that drew nothing on the GPU for this long goes back to the CPU;
/// the GPU device closes when no screen uses it.
pub(crate) const GPU_IDLE: Duration = Duration::from_secs(30);

/// What drawing one screen on the CPU costs.
#[derive(Default)]
pub(crate) struct Cost {
    spent: Duration,
    since: Option<Instant>,
}

impl Cost {
    /// Adds a frame that took `cost` to draw and present, finished at `now`.
    /// Returns the share of one core once a full window is above the limit.
    pub fn add(&mut self, cost: Duration, now: Instant) -> Option<f64> {
        let span = self.since.map(|since| now.saturating_duration_since(since));
        // The first frame, or the first after a pause, opens a window. It
        // draws everything, which isn't recurring work.
        let Some(span) = span.filter(|&span| span <= COST_WINDOW * 2) else {
            self.spent = Duration::ZERO;
            self.since = Some(now);
            return None;
        };
        self.spent += cost;
        if span < COST_WINDOW {
            return None;
        }
        let spent = std::mem::take(&mut self.spent);
        self.since = Some(now);
        (spent > span.mul_f64(GPU_ABOVE)).then(|| spent.as_secs_f64() / span.as_secs_f64())
    }

    pub fn reset(&mut self) {
        *self = Cost::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(50);

    /// Draws 20 frames per second for `frames` frames after `start`; returns
    /// when the limit was first exceeded.
    fn feed(meter: &mut Cost, start: Instant, frames: u32, cost: Duration) -> Option<Duration> {
        (1..=frames).find_map(|i| {
            let at = FRAME * i;
            meter.add(cost, start + at).map(|_| at)
        })
    }

    #[test]
    fn only_more_than_two_percent_of_a_core_over_three_seconds_counts() {
        let start = Instant::now();
        let ms = Duration::from_micros;
        // 1 ms every 50 ms is exactly 2%.
        assert_eq!(feed(&mut Cost::default(), start, 400, ms(1_000)), None);
        let first = feed(&mut Cost::default(), start, 400, ms(1_010));
        assert_eq!(first, Some(FRAME + COST_WINDOW));
    }

    #[test]
    fn a_slow_first_frame_and_a_pause_are_not_recurring_work() {
        let start = Instant::now();
        let mut meter = Cost::default();
        assert_eq!(meter.add(Duration::from_secs(1), start), None);
        assert_eq!(feed(&mut meter, start, 70, Duration::ZERO), None);
        // Busy for two seconds, then paused: neither half is a full window.
        let busy = Duration::from_millis(5);
        assert_eq!(feed(&mut meter, start + COST_WINDOW * 2, 40, busy), None);
        let resumed = start + COST_WINDOW * 10;
        assert_eq!(meter.add(Duration::from_secs(1), resumed), None);
        assert_eq!(feed(&mut meter, resumed, 59, busy), None);
        assert_eq!(feed(&mut meter, resumed + FRAME * 59, 1, busy), Some(FRAME));
    }
}
