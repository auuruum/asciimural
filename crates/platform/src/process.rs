//! What asciimural's own processes cost: CPU time, memory and video
//! memory, as the OS reports them (`asciimural resources`).
//!
//! Linux reads `/proc`, DRM fdinfo and, for NVIDIA's driver, NVML.
//! Windows uses documented process APIs (`GetProcessTimes`,
//! `GetProcessMemoryInfo`). Other systems report processes as unavailable
//! until their backends exist.

use std::time::Duration;

/// Releases only a console allocated for this manager, never a shell's
/// shared console. Older Windows allocates one before our entry point;
/// newer Windows honors the executable's detached-allocation manifest.
/// Call only for the manager or the explicit `daemon --login` entry, not for
/// synchronous CLI commands or an ordinary daemon launched in a terminal.
pub fn release_manager_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
        let mut processes = [0u32; 2];
        // SAFETY: the buffer has room for exactly the supplied count. A return
        // greater than one means other attached processes (including shells);
        // zero is a failure or no console, neither of which we detach.
        let count = unsafe { GetConsoleProcessList(processes.as_mut_ptr(), 2) };
        if count == 1 && processes[0] == std::process::id() {
            // SAFETY: detaches only this process from its own console.
            unsafe { FreeConsole() };
        }
    }
}

/// Suppresses a new console for a GUI-launched child on all Windows versions.
/// Does not redirect streams or change shell-launched CLI behavior.
pub fn without_console(command: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// CPU time (user + system) this process has used, all threads.
pub fn cpu_time() -> Option<Duration> {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid timespec to write into.
        let ok = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) } == 0;
        ok.then(|| Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
    }
    #[cfg(windows)]
    {
        windows::cpu_time()
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// One process as the OS sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: u32,
    /// When the process started, in OS-specific units (Linux: clock ticks
    /// after boot; Windows: creation FILETIME). With the PID it identifies
    /// one process across PID reuse; only compare values from one system.
    pub started: u64,
    /// CPU time used so far.
    pub cpu: Duration,
    /// Resident memory in bytes.
    pub memory: u64,
}

/// This process's id.
pub fn own_pid() -> u32 {
    std::process::id()
}

/// Reads one process.
pub fn process(pid: u32) -> Option<Process> {
    #[cfg(target_os = "linux")]
    {
        linux::process(pid)
    }
    #[cfg(windows)]
    {
        windows::process(pid)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = pid;
        None
    }
}

/// What [`lookup`] found for a recorded process.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    Found(Process),
    /// No process has that PID, or a different process reused it.
    Exited,
    /// The process exists, but the OS denied or lacks the measurement.
    Unavailable,
}

#[cfg(any(target_os = "linux", windows))]
impl Lookup {
    fn from_read(read: Option<Process>, started: Option<u64>) -> Self {
        match read {
            Some(p) if started.is_none_or(|s| s == p.started) => Self::Found(p),
            Some(_) => Self::Exited,
            None => Self::Unavailable,
        }
    }
}

/// Reads one known process, checking `started` (from an earlier
/// [`Process::started`]) so a reused PID is never mistaken for it. Never
/// enumerates or reads other processes' command lines.
pub fn lookup(pid: u32, started: Option<u64>) -> Lookup {
    #[cfg(target_os = "linux")]
    {
        linux::lookup(pid, started)
    }
    #[cfg(windows)]
    {
        windows::lookup(pid, started)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = started;
        // Signal 0 only checks existence. Values above i32::MAX would
        // become negative and name process groups.
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return Lookup::Exited;
        };
        // SAFETY: kill with signal 0 sends nothing.
        if unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        {
            Lookup::Unavailable
        } else {
            Lookup::Exited
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, started);
        Lookup::Unavailable
    }
}

/// Video memory a process holds, as the driver reports it. `None` when the
/// driver doesn't say (then only asciimural's own count is known).
pub fn video_memory(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        linux::drm_vram(pid).or_else(|| linux::nvml_memory(pid))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

#[cfg(windows)]
#[path = "process/windows.rs"]
mod windows;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
    use std::fs;
    use std::sync::OnceLock;
    use std::time::Duration;

    use super::Process;

    fn ticks_per_second() -> u64 {
        // SAFETY: sysconf has no preconditions.
        let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if t > 0 { t as u64 } else { 100 }
    }

    fn page_size() -> u64 {
        // SAFETY: sysconf has no preconditions.
        let p = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if p > 0 { p as u64 } else { 4096 }
    }

    pub fn process(pid: u32) -> Option<Process> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The command name is in parentheses and may contain spaces.
        let rest = &stat[stat.rfind(')')? + 2..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // Fields 14 and 15 (utime, stime) are at 11 and 12 after the name.
        let ticks: u64 =
            fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
        let started = fields.get(19)?.parse().ok()?;
        let hz = ticks_per_second();
        let statm = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let resident: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        Some(Process {
            pid,
            started,
            cpu: Duration::from_nanos(ticks * 1_000_000_000 / hz),
            memory: resident * page_size(),
        })
    }

    pub fn lookup(pid: u32, started: Option<u64>) -> super::Lookup {
        match fs::metadata(format!("/proc/{pid}")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => super::Lookup::Exited,
            _ => super::Lookup::from_read(process(pid), started),
        }
    }

    /// VRAM from the DRM usage stats in fdinfo (amdgpu, i915, xe, nouveau,
    /// ...). Each DRM client is counted once.
    pub fn drm_vram(pid: u32) -> Option<u64> {
        let dir = fs::read_dir(format!("/proc/{pid}/fdinfo")).ok()?;
        // A client id is only unique on its device (`drm-pdev`).
        let mut clients: HashMap<(String, String), u64> = HashMap::new();
        for entry in dir.flatten() {
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let mut client = None;
            let mut device = String::new();
            let mut bytes = None;
            for line in text.lines() {
                let Some((key, value)) = line.split_once(':') else {
                    continue;
                };
                if key == "drm-client-id" {
                    client = Some(value.trim().to_owned());
                }
                if key == "drm-pdev" {
                    value.trim().clone_into(&mut device);
                }
                let vram = key == "drm-memory-vram"
                    || key == "drm-total-vram"
                    || key == "drm-total-vram0"
                    || key == "drm-memory-local";
                if vram {
                    bytes = bytes.max(parse_size(value.trim()));
                }
            }
            if let (Some(c), Some(bytes)) = (client, bytes) {
                let e = clients.entry((device, c)).or_default();
                *e = (*e).max(bytes);
            }
        }
        if clients.is_empty() {
            None
        } else {
            Some(clients.values().sum())
        }
    }

    fn parse_size(v: &str) -> Option<u64> {
        let mut parts = v.split_whitespace();
        let n: u64 = parts.next()?.parse().ok()?;
        Some(match parts.next() {
            Some("KiB") => n << 10,
            Some("MiB") => n << 20,
            Some("GiB") => n << 30,
            _ => n,
        })
    }

    /// `nvmlProcessInfo_t` (v2 and v3 have this layout).
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlProcess {
        pid: c_uint,
        used: u64,
        gpu_instance: c_uint,
        compute_instance: c_uint,
    }

    type Init = unsafe extern "C" fn() -> c_int;
    type Count = unsafe extern "C" fn(*mut c_uint) -> c_int;
    type Handle = unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int;
    type Processes = unsafe extern "C" fn(*mut c_void, *mut c_uint, *mut NvmlProcess) -> c_int;

    struct Nvml {
        count: Count,
        handle: Handle,
        processes: Processes,
    }

    /// NVIDIA's management library, loaded on first use if the driver
    /// ships it. No link-time dependency.
    fn nvml() -> Option<&'static Nvml> {
        static NVML: OnceLock<Option<Nvml>> = OnceLock::new();
        NVML.get_or_init(|| {
            let sym = |lib: *mut c_void, name: &CStr| {
                // SAFETY: `lib` is a handle from dlopen; `name` is a C string.
                let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
                (!p.is_null()).then_some(p)
            };
            // SAFETY: a library name and flags; the result is checked.
            let lib = unsafe {
                libc::dlopen(
                    c"libnvidia-ml.so.1".as_ptr() as *const c_char,
                    libc::RTLD_NOW | libc::RTLD_LOCAL,
                )
            };
            if lib.is_null() {
                return None;
            }
            let init = sym(lib, c"nvmlInit_v2")?;
            // SAFETY: the symbols have these C signatures in NVML's API.
            unsafe {
                let init: Init = std::mem::transmute(init);
                if init() != 0 {
                    return None;
                }
                Some(Nvml {
                    count: std::mem::transmute::<*mut c_void, Count>(sym(
                        lib,
                        c"nvmlDeviceGetCount_v2",
                    )?),
                    handle: std::mem::transmute::<*mut c_void, Handle>(sym(
                        lib,
                        c"nvmlDeviceGetHandleByIndex_v2",
                    )?),
                    processes: std::mem::transmute::<*mut c_void, Processes>(sym(
                        lib,
                        c"nvmlDeviceGetGraphicsRunningProcesses_v3",
                    )?),
                })
            }
        })
        .as_ref()
    }

    pub fn nvml_memory(pid: u32) -> Option<u64> {
        let nvml = nvml()?;
        let mut devices = 0;
        // SAFETY: NVML is initialized; pointers are to valid locals.
        if unsafe { (nvml.count)(&mut devices) } != 0 {
            return None;
        }
        let mut total = None;
        for i in 0..devices {
            let mut device = std::ptr::null_mut();
            // SAFETY: as above.
            if unsafe { (nvml.handle)(i, &mut device) } != 0 {
                continue;
            }
            let mut list = [NvmlProcess::default(); 64];
            let mut n = list.len() as c_uint;
            // SAFETY: `list` holds `n` entries.
            if unsafe { (nvml.processes)(device, &mut n, list.as_mut_ptr()) } != 0 {
                continue;
            }
            for p in &list[..(n as usize).min(list.len())] {
                // u64::MAX: the driver doesn't know (some setups).
                if p.pid == pid && p.used != u64::MAX {
                    *total.get_or_insert(0) += p.used;
                }
            }
        }
        total
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn reads_this_process() {
            let p = super::process(std::process::id()).unwrap();
            assert!(p.memory > 0);
            assert_eq!(super::parse_size("12 KiB"), Some(12 << 10));
        }
    }
}
