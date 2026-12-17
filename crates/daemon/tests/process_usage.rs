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

/// A process measures itself everywhere; another one only where the OS
/// attributes GPU memory to it, and never with this process's numbers.
#[test]
fn gpu_memory_belongs_to_the_process_that_was_asked_about() {
    use asciimural_ipc::VideoState;
    let own = ProcessMeter::default().sample_own();
    assert_eq!(own.pid, std::process::id());
    // No GPU is open in this test process.
    if cfg!(any(target_os = "linux", windows, target_os = "macos")) {
        assert_eq!(own.video_driver_bytes, Some(0), "{:?}", own.video);
    }
    let gone = ProcessMeter::default().sample(&Process {
        pid: u32::MAX,
        started: 1,
        cpu: Duration::ZERO,
        memory: 4096,
    });
    assert_eq!(gone.video_driver_bytes, None);
    let state = if cfg!(target_os = "linux") {
        VideoState::Unavailable
    } else {
        VideoState::Unsupported
    };
    let video = gone.video.unwrap();
    assert_eq!(video.state, state);
    assert!(video.detail.is_some() && video.adapters.is_empty());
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
