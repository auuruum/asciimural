//! Rolling process CPU share for the daemon, the app and `resources`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use asciimural_ipc::ProcessUsage;
use asciimural_platform::process::{self, Process};

#[derive(Default)]
pub struct ProcessMeter {
    samples: VecDeque<(Instant, Duration)>,
}

impl ProcessMeter {
    pub(crate) fn clear(&mut self) {
        self.samples.clear();
    }

    pub(crate) fn record(&mut self, now: Instant, cpu: Duration) {
        self.samples.push_back((now, cpu));
        while self.samples.len() > 2
            && now.duration_since(self.samples[1].0) >= Duration::from_secs(10)
        {
            self.samples.pop_front();
        }
    }

    pub(crate) fn percent(&self, now: Instant, cpu: Duration) -> Option<f64> {
        let &(start, before) = self.samples.front()?;
        let secs = now.saturating_duration_since(start).as_secs_f64();
        if secs == 0.0 || cpu < before {
            return None;
        }
        Some((cpu - before).as_secs_f64() / secs * 100.0)
    }

    /// First sample establishes a baseline. Each meter follows one PID.
    pub fn sample(&mut self, p: &Process) -> ProcessUsage {
        self.sample_at(p, Instant::now())
    }

    /// Sample at a supplied monotonic time.
    pub fn sample_at(&mut self, p: &Process, now: Instant) -> ProcessUsage {
        self.record(now, p.cpu);
        ProcessUsage {
            pid: p.pid,
            cpu_percent: self.percent(now, p.cpu),
            memory_bytes: Some(p.memory),
            video_driver_bytes: process::video_memory(p.pid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_work_leaves_the_ten_second_window() {
        let mut meter = ProcessMeter::default();
        let start = Instant::now();
        meter.record(start, Duration::ZERO);
        for i in 1..=11 {
            meter.record(
                start + Duration::from_secs(i),
                Duration::from_millis(500 + i * 10),
            );
        }
        assert_eq!(
            meter.percent(start + Duration::from_secs(11), Duration::from_millis(610)),
            Some(1.0)
        );
    }
}
