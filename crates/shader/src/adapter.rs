//! Finding a hardware GPU or the software adapter, and what to tell the
//! user when there is none.

use std::fmt;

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
    /// No software adapter; the message says what to install.
    NoSoftware(String),
    /// The adapter refused to open a device.
    Device(String),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NoHardware => f.write_str("no hardware GPU found"),
            OpenError::NoSoftware(hint) => {
                write!(f, "no software GPU adapter for shaders on the CPU: {hint}")
            }
            OpenError::Device(e) => write!(f, "can't open the GPU device: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

pub(crate) fn pick(choice: AdapterChoice) -> Result<wgpu::Adapter, OpenError> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
    let adapters = pollster::block_on(instance.enumerate_adapters(backends));
    let usable = |a: &wgpu::Adapter| {
        let d = a.get_downlevel_capabilities();
        d.flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
    };
    let software = |a: &wgpu::Adapter| a.get_info().device_type == wgpu::DeviceType::Cpu;
    let rank = |a: &wgpu::Adapter| match a.get_info().device_type {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu => 2,
        wgpu::DeviceType::Other => 3,
        wgpu::DeviceType::Cpu => 4,
    };
    let backend_rank = |a: &wgpu::Adapter| match a.get_info().backend {
        wgpu::Backend::Vulkan | wgpu::Backend::Metal | wgpu::Backend::Dx12 => 0,
        _ => 1,
    };
    let mut hardware: Vec<_> = adapters
        .iter()
        .filter(|a| usable(a) && !software(a))
        .collect();
    hardware.sort_by_key(|a| (rank(a), backend_rank(a)));
    let mut soft: Vec<_> = adapters
        .iter()
        .filter(|a| usable(a) && software(a))
        .collect();
    soft.sort_by_key(|a| backend_rank(a));
    let found = match choice {
        AdapterChoice::Hardware => hardware.first(),
        AdapterChoice::Software => soft.first(),
        AdapterChoice::Any => hardware.first().or(soft.first()),
    };
    match (found, choice) {
        (Some(a), _) => Ok((*a).clone()),
        (None, AdapterChoice::Hardware) => Err(OpenError::NoHardware),
        (None, _) => Err(OpenError::NoSoftware(install_hint())),
    }
}

/// What to install for a software adapter on this system.
pub fn install_hint() -> String {
    if cfg!(target_os = "macos") {
        return "macOS has no software adapter; shader wallpapers need the GPU there \
                (set renderer = \"gpu\" or \"auto\")"
            .into();
    }
    if cfg!(windows) {
        return "WARP, Windows' software adapter, did not start; update Windows or use the GPU \
                (renderer = \"gpu\")"
            .into();
    }
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    linux_hint(&os)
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
