use asciimural_platform::process::{self, Lookup};

#[test]
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn current_process_reports_cpu_resident_memory_and_start() {
    let p = process::process(process::own_pid()).expect("own process should be measurable");
    assert!(p.memory > 0);
    assert!(process::cpu_time().is_some());
    assert!(p.started > 0);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn a_reused_pid_is_reported_as_exited() {
    let p = process::process(process::own_pid()).unwrap();
    assert!(matches!(
        process::lookup(p.pid, Some(p.started)),
        Lookup::Found(_)
    ));
    assert_eq!(process::lookup(p.pid, Some(p.started + 1)), Lookup::Exited);
}

#[test]
#[cfg(target_os = "macos")]
fn live_process_without_a_backend_is_unavailable_not_exited() {
    assert_eq!(
        process::lookup(process::own_pid(), None),
        Lookup::Unavailable
    );
}

#[test]
fn nonexistent_process_has_exited() {
    assert!(process::process(u32::MAX).is_none());
    assert_eq!(process::lookup(u32::MAX, None), Lookup::Exited);
}
