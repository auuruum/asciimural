use std::time::{Duration, Instant};

use asciimural_daemon::ProcessMeter;
use asciimural_platform::process::Process;

#[test]
fn first_sample_has_no_cpu_rate_but_has_resident_memory() {
    let mut meter = ProcessMeter::default();
    let process = Process {
        pid: 123,
        started: 1,
        cpu: Duration::from_secs(2),
        memory: 4096,
    };
    let sample = meter.sample(&process);
    assert_eq!(sample.cpu_percent, None);
    assert_eq!(sample.memory_bytes, Some(4096));
}

#[test]
fn measured_delta_is_one_core_relative_and_idle_is_zero() {
    let mut meter = ProcessMeter::default();
    let start = Instant::now();
    let mut process = Process {
        pid: 123,
        started: 1,
        cpu: Duration::from_secs(2),
        memory: 4096,
    };
    assert_eq!(meter.sample_at(&process, start).cpu_percent, None);
    process.cpu += Duration::from_secs(3);
    assert_eq!(
        meter
            .sample_at(&process, start + Duration::from_secs(2))
            .cpu_percent,
        Some(150.0)
    );
    let mut idle = ProcessMeter::default();
    idle.sample_at(&process, start);
    assert_eq!(
        idle.sample_at(&process, start + Duration::from_secs(2))
            .cpu_percent,
        Some(0.0)
    );
}
