//! What asciimural's own processes cost: CPU time, memory and video
//! memory, as the OS reports them (`asciimural resources`).
//!
//! Linux reads `/proc`, DRM fdinfo and, for NVIDIA's driver, NVML. Other
//! systems return `None` until their backends exist.

use std::time::Duration;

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
    #[cfg(not(unix))]
    {
        None
    }
}

/// One process as the OS sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: u32,
    /// Its command line, arguments split.
    pub args: Vec<String>,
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
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// The running processes whose executable is named `name`, oldest first.
pub fn find(name: &str) -> Vec<Process> {
    #[cfg(target_os = "linux")]
    {
        linux::find(name)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = name;
        Vec::new()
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
        let hz = ticks_per_second();
        let statm = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let resident: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        let args = fs::read(format!("/proc/{pid}/cmdline"))
            .ok()?
            .split(|&b| b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        Some(Process {
            pid,
            args,
            cpu: Duration::from_nanos(ticks * 1_000_000_000 / hz),
            memory: resident * page_size(),
        })
    }

    pub fn find(name: &str) -> Vec<Process> {
        let Ok(dir) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut found: Vec<Process> = dir
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| {
                fs::read_to_string(format!("/proc/{pid}/comm"))
                    .is_ok_and(|comm| comm.trim_end() == name)
            })
            .filter_map(process)
            .collect();
        found.sort_by_key(|p| p.pid);
        found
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
            assert!(!p.args.is_empty());
            assert_eq!(super::parse_size("12 KiB"), Some(12 << 10));
        }
    }
}
