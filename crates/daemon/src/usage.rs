//! Rolling process CPU share for the daemon, the app and `resources`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use asciimural_ipc::{AdapterMemory, MemorySegment, ProcessUsage, VideoMemory, VideoState};
use asciimural_platform::process::{self, Process};
use asciimural_platform::video_memory::{self, VideoMemory as Measured};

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
        usage(
            p.pid,
            self.percent(now, p.cpu),
            Some(p.memory),
            video_memory::of(p.pid),
        )
    }

    /// Sample this process. Where the OS has no way to read resident memory
    /// yet, the other measurements still count.
    pub fn sample_own(&mut self) -> ProcessUsage {
        let pid = process::own_pid();
        if let Some(p) = process::process(pid) {
            return self.sample(&p);
        }
        let now = Instant::now();
        let cpu = process::cpu_time();
        if let Some(cpu) = cpu {
            self.record(now, cpu);
        }
        let percent = cpu.and_then(|cpu| self.percent(now, cpu));
        usage(pid, percent, None, video_memory::own())
    }
}

pub(crate) fn usage(
    pid: u32,
    cpu_percent: Option<f64>,
    memory_bytes: Option<u64>,
    video: Measured,
) -> ProcessUsage {
    let video = report(video);
    ProcessUsage {
        pid,
        cpu_percent,
        memory_bytes,
        video_driver_bytes: video.local(),
        video: Some(video),
    }
}

fn report(video: Measured) -> VideoMemory {
    let failed = |state, detail| VideoMemory {
        state,
        detail: Some(detail),
        adapters: Vec::new(),
    };
    let segment = |s: video_memory::Segment| MemorySegment {
        used_bytes: s.used,
        budget_bytes: s.budget,
    };
    match video {
        Measured::Unsupported(why) => failed(VideoState::Unsupported, why),
        Measured::Unavailable(why) => failed(VideoState::Unavailable, why),
        Measured::Measured(adapters) => VideoMemory {
            state: VideoState::Measured,
            detail: None,
            adapters: adapters
                .into_iter()
                .map(|a| AdapterMemory {
                    id: a.id,
                    name: a.name,
                    source: a.source.into(),
                    local: a.local.map(segment),
                    non_local: a.non_local.map(segment),
                })
                .collect(),
        },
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
