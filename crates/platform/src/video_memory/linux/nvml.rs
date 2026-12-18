//! NVIDIA's management library, loaded when a process uses that driver. No
//! link-time dependency.

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::fs;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::Nvidia;

/// `nvmlProcessInfo_t` (v2 and v3 have this layout).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Process {
    pid: c_uint,
    used: u64,
    gpu_instance: c_uint,
    compute_instance: c_uint,
}

/// `nvmlPciInfo_t`.
#[repr(C)]
struct Pci {
    bus_id_legacy: [c_char; 16],
    domain: c_uint,
    bus: c_uint,
    device: c_uint,
    pci_device_id: c_uint,
    pci_subsystem_id: c_uint,
    bus_id: [c_char; 32],
}

type Device = *mut c_void;
type Plain = unsafe extern "C" fn() -> c_int;
type Count = unsafe extern "C" fn(*mut c_uint) -> c_int;
type Handle = unsafe extern "C" fn(c_uint, *mut Device) -> c_int;
type Name = unsafe extern "C" fn(Device, *mut c_char, c_uint) -> c_int;
type PciInfo = unsafe extern "C" fn(Device, *mut Pci) -> c_int;
type Processes = unsafe extern "C" fn(Device, *mut c_uint, *mut Process) -> c_int;

const INSUFFICIENT_SIZE: c_int = 7;

struct Library {
    init: Plain,
    shutdown: Plain,
    count: Count,
    handle: Handle,
    name: Name,
    pci: PciInfo,
    graphics: Processes,
    compute: Processes,
}

fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            // SAFETY: a library name and flags; the result is checked.
            let lib = unsafe {
                libc::dlopen(
                    c"libnvidia-ml.so.1".as_ptr(),
                    libc::RTLD_NOW | libc::RTLD_LOCAL,
                )
            };
            if lib.is_null() {
                return None;
            }
            let symbol = |name: &CStr| {
                // SAFETY: `lib` is a handle from dlopen; `name` is a C string.
                let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
                (!p.is_null()).then_some(p)
            };
            // SAFETY: the symbols have these C signatures in NVML's API.
            unsafe {
                use std::mem::transmute as function;
                Some(Library {
                    init: function::<*mut c_void, Plain>(symbol(c"nvmlInit_v2")?),
                    shutdown: function::<*mut c_void, Plain>(symbol(c"nvmlShutdown")?),
                    count: function::<*mut c_void, Count>(symbol(c"nvmlDeviceGetCount_v2")?),
                    handle: function::<*mut c_void, Handle>(symbol(
                        c"nvmlDeviceGetHandleByIndex_v2",
                    )?),
                    name: function::<*mut c_void, Name>(symbol(c"nvmlDeviceGetName")?),
                    pci: function::<*mut c_void, PciInfo>(symbol(c"nvmlDeviceGetPciInfo_v3")?),
                    graphics: function::<*mut c_void, Processes>(symbol(
                        c"nvmlDeviceGetGraphicsRunningProcesses_v3",
                    )?),
                    compute: function::<*mut c_void, Processes>(symbol(
                        c"nvmlDeviceGetComputeRunningProcesses_v3",
                    )?),
                })
            }
        })
        .as_ref()
}

/// NVML started. It keeps the driver's device files open, which can keep a
/// laptop's GPU awake and looks as if this process used it.
struct Nvml(&'static Library);

impl Drop for Nvml {
    fn drop(&mut self) {
        // SAFETY: started in `devices`, and nothing else uses it.
        unsafe { (self.0.shutdown)() };
    }
}

/// What `pid` holds on every NVIDIA GPU; zero where the driver doesn't list
/// it.
pub fn devices(pid: u32) -> Result<Vec<Nvidia>, String> {
    static NVML: Mutex<Option<Nvml>> = Mutex::new(None);
    let mut nvml = NVML.lock().unwrap_or_else(PoisonError::into_inner);
    if nvml.is_none() {
        let library = library().ok_or("libnvidia-ml.so.1 is missing or too old")?;
        // SAFETY: no arguments; the result is checked.
        let error = unsafe { (library.init)() };
        if error != 0 {
            return Err(format!("can't start (error {error})"));
        }
        *nvml = Some(Nvml(library));
    }
    let found = nvml.as_ref().expect("just started").devices(pid);
    if !matches!(&found, Ok(gpus) if gpus.iter().any(|g| g.used.is_some_and(|n| n > 0))) {
        *nvml = None;
    }
    found
}

impl Nvml {
    fn devices(&self, pid: u32) -> Result<Vec<Nvidia>, String> {
        let mut count = 0;
        // SAFETY: NVML is started; the pointer is to a valid local.
        let error = unsafe { (self.0.count)(&mut count) };
        if error != 0 {
            return Err(format!("can't count GPUs (error {error})"));
        }
        Ok((0..count).map(|i| self.device(i, pid)).collect())
    }

    fn device(&self, index: c_uint, pid: u32) -> Nvidia {
        let mut gpu = Nvidia {
            id: format!("nvidia{index}"),
            name: "NVIDIA GPU".into(),
            used: None,
        };
        let mut device = std::ptr::null_mut();
        // SAFETY: as above.
        if unsafe { (self.0.handle)(index, &mut device) } != 0 {
            return gpu;
        }
        let mut name = [0; 96];
        // SAFETY: `device` is a handle from NVML; the length is the buffer's.
        if unsafe { (self.0.name)(device, name.as_mut_ptr(), name.len() as c_uint) } == 0 {
            gpu.name = text(&name);
        }
        // SAFETY: integers and characters may all be zero.
        let mut pci: Pci = unsafe { std::mem::zeroed() };
        // SAFETY: `pci` has the layout NVML writes.
        if unsafe { (self.0.pci)(device, &mut pci) } == 0 {
            // NVML pads the domain to eight digits; DRM uses four.
            let address = text(&pci.bus_id).to_lowercase();
            let short = address.strip_prefix("0000").filter(|a| a.len() == 12);
            gpu.id = short.unwrap_or(&address).into();
        }
        let lists = [self.0.graphics, self.0.compute].map(|of| processes(of, device));
        if let [Some(graphics), Some(compute)] = &lists {
            gpu.used = used(pid, &[graphics, compute]);
        }
        gpu
    }
}

fn text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .map(|&c| c as u8)
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn processes(of: Processes, device: Device) -> Option<Vec<Process>> {
    let mut list = vec![Process::default(); 64];
    for _ in 0..3 {
        let mut n = list.len() as c_uint;
        // SAFETY: `list` holds `n` entries.
        match unsafe { of(device, &mut n, list.as_mut_ptr()) } {
            0 => {
                list.truncate(n as usize);
                return Some(list);
            }
            INSUFFICIENT_SIZE => list.resize(n as usize + 16, Process::default()),
            _ => return None,
        }
    }
    None
}

/// A process that draws and computes is in both lists with the same total.
fn used(pid: u32, lists: &[&[Process]]) -> Option<u64> {
    let mut most = None;
    for list in lists {
        let mut mine = list.iter().filter(|p| p.pid == pid).peekable();
        if mine.peek().is_some() {
            // u64::MAX: the driver doesn't know (some setups).
            let sum = mine.try_fold(0, |sum, p| (p.used != u64::MAX).then(|| sum + p.used))?;
            most = most.max(Some(sum));
        }
    }
    // The driver lists PIDs of the initial namespace only: in a container,
    // not finding ours says nothing.
    most.or_else(|| initial_pid_namespace().then_some(0))
}

fn initial_pid_namespace() -> bool {
    // PROC_PID_INIT_INO, fixed in the kernel's ABI.
    fs::read_link("/proc/self/ns/pid").is_ok_and(|ns| ns.as_os_str() == "pid:[4026531836]")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, used: u64) -> Process {
        Process {
            pid,
            used,
            ..Process::default()
        }
    }

    #[test]
    fn a_process_in_both_lists_counts_once_and_others_never() {
        let graphics = [process(1, 100), process(2, 7)];
        let compute = [process(1, 100), process(3, 50)];
        let lists: [&[Process]; 2] = [&graphics, &compute];
        assert_eq!(used(1, &lists), Some(100));
        assert_eq!(used(2, &lists), Some(7));
        assert_eq!(used(3, &lists), Some(50), "compute only, like a shader");
        assert_eq!(used(1, &[&[process(1, u64::MAX)], &[]]), None);
        if initial_pid_namespace() {
            assert_eq!(used(9, &lists), Some(0));
        }
    }
}
