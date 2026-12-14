//! Documented Win32 process APIs only: `OpenProcess` with
//! `PROCESS_QUERY_LIMITED_INFORMATION`, `GetProcessTimes` and
//! `GetProcessMemoryInfo` (working set). No process enumeration, no
//! command lines and no WMI.

use std::mem::{size_of, zeroed};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE, STILL_ACTIVE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

use super::{Lookup, Process};

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns a valid handle.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn ticks(v: FILETIME) -> u64 {
    (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime)
}

/// Kernel + user time of all threads, and the creation time.
fn times(handle: HANDLE) -> Option<(Duration, u64)> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all output pointers are valid and handle is a process handle.
    if unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return None;
    }
    // FILETIME counts 100 ns intervals.
    let cpu = ticks(kernel).checked_add(ticks(user))?.checked_mul(100)?;
    Some((Duration::from_nanos(cpu), ticks(created)))
}

pub fn cpu_time() -> Option<Duration> {
    // SAFETY: GetCurrentProcess returns a process pseudo-handle.
    times(unsafe { GetCurrentProcess() }).map(|t| t.0)
}

fn read(handle: HANDLE, pid: u32) -> Option<Process> {
    let (cpu, started) = times(handle)?;
    // SAFETY: zero is a valid initial state for this Windows structure.
    let mut memory: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
    memory.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: memory points to a correctly sized writable structure.
    if unsafe { K32GetProcessMemoryInfo(handle, &mut memory, memory.cb) } == 0 {
        return None;
    }
    Some(Process {
        pid,
        started,
        cpu,
        memory: memory.WorkingSetSize as u64,
    })
}

enum Open {
    Handle(OwnedHandle, bool),
    Exited,
    Unavailable,
}

fn open(pid: u32) -> Open {
    for (access, synchronize) in [
        (
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            true,
        ),
        (PROCESS_QUERY_LIMITED_INFORMATION, false),
    ] {
        // SAFETY: OpenProcess has no pointer arguments.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if !handle.is_null() {
            return Open::Handle(OwnedHandle(handle), synchronize);
        }
        // SAFETY: reads this thread's last error.
        if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            // What OpenProcess reports for a PID no process has.
            return Open::Exited;
        }
    }
    Open::Unavailable
}

/// A handle can outlive its process (until every handle closes).
fn has_exited(handle: HANDLE, synchronize: bool) -> bool {
    if synchronize {
        // SAFETY: the handle has SYNCHRONIZE access; a zero timeout polls.
        return unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
    }
    let mut code = 0;
    // SAFETY: code is writable. A process that exits with 259 (STILL_ACTIVE)
    // looks alive here; the start-time check still guards against reuse.
    unsafe { GetExitCodeProcess(handle, &mut code) != 0 && code != STILL_ACTIVE as u32 }
}

pub fn process(pid: u32) -> Option<Process> {
    match lookup(pid, None) {
        Lookup::Found(p) => Some(p),
        _ => None,
    }
}

pub fn lookup(pid: u32, started: Option<u64>) -> Lookup {
    match open(pid) {
        Open::Handle(handle, synchronize) => {
            if has_exited(handle.0, synchronize) {
                Lookup::Exited
            } else {
                Lookup::from_read(read(handle.0, pid), started)
            }
        }
        Open::Exited => Lookup::Exited,
        Open::Unavailable => Lookup::Unavailable,
    }
}
