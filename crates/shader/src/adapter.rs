//! Finding hardware GPUs or the software adapter, and what to tell the
//! user when there is none.

use std::fmt;

use asciimural_core::config::GpuPreference;

use crate::gpus::{GpuRequest, Kinds, Offer};

/// Which adapter a shader should run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterChoice {
    /// A hardware GPU.
    Hardware,
    /// The software adapter: lavapipe on Linux, WARP on Windows.
    Software,
    /// A hardware GPU if there is one, else the software adapter.
    Any,
}

/// Why no device could be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// No adapter of the requested kind.
    NoHardware,
    /// There are hardware GPUs (`found`), but not the one the preference
    /// asks for.
    NotFound {
        wanted: GpuPreference,
        found: Vec<String>,
    },
    /// The GPUs the preference allows (named here) can't present to this
    /// screen.
    NoPresent(String),
    /// No software adapter; the message says what to install.
    NoSoftware(String),
    /// Adapters of the requested kind exist (named here), but none can run
    /// compute shaders.
    NoCompute(String),
    /// The adapter refused to open a device.
    Device(String),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NoHardware => f.write_str("no hardware GPU found"),
            OpenError::NotFound { wanted, found } => {
                match wanted {
                    GpuPreference::Named(name) => write!(f, "the GPU \"{name}\" was not found")?,
                    wanted => write!(f, "no GPU found for {wanted}")?,
                }
                if found.is_empty() {
                    return f.write_str(", nor any other hardware GPU");
                }
                write!(f, " (found: {})", found.join(", "))
            }
            OpenError::NoPresent(names) => write!(f, "{names} can't present on this screen"),
            OpenError::NoSoftware(hint) => {
                write!(f, "no software GPU adapter for shaders on the CPU: {hint}")
            }
            OpenError::NoCompute(names) => {
                write!(f, "{names} can't run compute shaders, which shaders need")
            }
            OpenError::Device(e) => write!(f, "can't open the GPU device: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// Every adapter of the class `choice` asks for that can run shaders, best
/// first, within the backends `WGPU_BACKEND` allows. `gpu` picks among
/// hardware GPUs only.
pub(crate) fn candidates(
    choice: AdapterChoice,
    gpu: &GpuPreference,
) -> Result<Vec<wgpu::Adapter>, OpenError> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
    let adapters = pollster::block_on(instance.enumerate_adapters(backends));
    let found: Vec<_> = adapters
        .iter()
        .map(|a| (a.get_info(), has_compute(a)))
        .collect();
    let order = select(&found, choice, gpu)?;
    Ok(order.into_iter().map(|i| adapters[i].clone()).collect())
}

pub fn has_compute(adapter: &wgpu::Adapter) -> bool {
    let flags = adapter.get_downlevel_capabilities().flags;
    flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
}

/// Which of `found` (and whether each has compute) to try, in order. Never
/// an adapter of another class than `choice` asks for.
pub(crate) fn select(
    found: &[(wgpu::AdapterInfo, bool)],
    choice: AdapterChoice,
    gpu: &GpuPreference,
) -> Result<Vec<usize>, OpenError> {
    let hardware = || {
        let offers: Vec<_> = found
            .iter()
            .map(|(info, compute)| Offer {
                info: info.clone(),
                compute: *compute,
                presents: true,
            })
            .collect();
        let request = GpuRequest {
            preference: gpu.clone(),
            compute: true,
        };
        Kinds::default().choose(&offers, &request)
    };
    match choice {
        AdapterChoice::Hardware => hardware(),
        AdapterChoice::Software => software(found),
        AdapterChoice::Any => match (hardware(), software(found)) {
            (Ok(hardware), software) => Ok([hardware, software.unwrap_or_default()].concat()),
            (Err(_), software) => software,
        },
    }
}

fn software(found: &[(wgpu::AdapterInfo, bool)]) -> Result<Vec<usize>, OpenError> {
    let (mut usable, without): (Vec<_>, Vec<_>) = (0..found.len())
        .filter(|&i| found[i].0.device_type == wgpu::DeviceType::Cpu)
        .partition(|&i| found[i].1);
    // WARP before a software Vulkan driver.
    usable.sort_by_key(|&i| found[i].0.backend != wgpu::Backend::Dx12);
    if !usable.is_empty() {
        return Ok(usable);
    }
    if !without.is_empty() {
        let names: Vec<_> = without.iter().map(|&i| describe(&found[i].0)).collect();
        return Err(OpenError::NoCompute(names.join(", ")));
    }
    Err(OpenError::NoSoftware(install_hint()))
}

/// The adapter that really runs something, for logs and reports. Displays as
/// "Name (Backend, class)".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterId {
    pub name: String,
    pub backend: wgpu::Backend,
    pub class: wgpu::DeviceType,
}

impl AdapterId {
    /// A stable name of the class, for machines.
    pub fn kind(&self) -> &'static str {
        match self.class {
            wgpu::DeviceType::IntegratedGpu => "integrated",
            wgpu::DeviceType::DiscreteGpu => "discrete",
            wgpu::DeviceType::VirtualGpu => "virtual",
            wgpu::DeviceType::Cpu => "software",
            wgpu::DeviceType::Other => "other",
        }
    }
}

impl From<&wgpu::AdapterInfo> for AdapterId {
    fn from(info: &wgpu::AdapterInfo) -> AdapterId {
        AdapterId {
            name: info.name.clone(),
            backend: info.backend,
            class: info.device_type,
        }
    }
}

impl fmt::Display for AdapterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.class {
            wgpu::DeviceType::Cpu => write!(f, "{} ({:?}, software)", self.name, self.backend),
            class => write!(f, "{} ({:?}, {class:?})", self.name, self.backend),
        }
    }
}

pub(crate) fn describe(info: &wgpu::AdapterInfo) -> String {
    AdapterId::from(info).to_string()
}

/// What to install for a software adapter on this system.
pub fn install_hint() -> String {
    if cfg!(target_os = "macos") {
        return "macOS has no software adapter; shader wallpapers need the GPU there \
                (set renderer = \"gpu\" or \"auto\")"
            .into();
    }
    if cfg!(windows) {
        return windows_hint(wgpu::Backends::from_env()).into();
    }
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    linux_hint(&os)
}

/// Why there is no WARP, given the `WGPU_BACKEND` filter.
pub(crate) fn windows_hint(filter: Option<wgpu::Backends>) -> &'static str {
    if filter.is_some_and(|b| !b.contains(wgpu::Backends::DX12)) {
        return "WGPU_BACKEND excludes DirectX 12, which WARP, Windows' software adapter, needs; \
                add dx12 to it or unset it";
    }
    "WARP, Windows' software adapter, did not start; update Windows or use the GPU \
     (renderer = \"gpu\")"
}

/// The install command for Mesa's lavapipe, from `/etc/os-release`.
pub(crate) fn linux_hint(os_release: &str) -> String {
    let field = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim_matches('"').to_lowercase())
            .unwrap_or_default()
    };
    let ids = format!("{} {}", field("ID"), field("ID_LIKE"));
    let has = |id: &str| ids.split_whitespace().any(|w| w == id);
    let command = if has("arch") || has("cachyos") || has("manjaro") || has("endeavouros") {
        Some("sudo pacman -S vulkan-swrast")
    } else if has("debian") || has("ubuntu") {
        Some("sudo apt install mesa-vulkan-drivers")
    } else if has("fedora") || has("rhel") || has("centos") {
        Some("sudo dnf install mesa-vulkan-drivers")
    } else if has("opensuse") || has("suse") || has("opensuse-tumbleweed") {
        Some("sudo zypper install libvulkan_lvp")
    } else if has("alpine") {
        Some("sudo apk add mesa-vulkan-swrast")
    } else if has("void") {
        Some("sudo xbps-install mesa-vulkan-lavapipe")
    } else {
        None
    };
    match command {
        Some(c) => format!("install Mesa's lavapipe (`{c}`), or use the GPU (renderer = \"gpu\")"),
        None => "install Mesa's lavapipe (the software Vulkan driver, often called \
                 vulkan-swrast or mesa-vulkan-drivers), or use the GPU (renderer = \"gpu\")"
            .into(),
    }
}
