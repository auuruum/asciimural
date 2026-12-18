//! Read-only native observations. Only allowlisted facts cross the probe
//! process boundary: no paths, display identities, adapter names or errors.

use serde::{Deserialize, Serialize};

#[cfg(all(unix, not(target_os = "macos")))]
mod linux_login;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub enum Session {
    #[default]
    Missing,
    Wayland,
    X11,
    Windows,
    MacOs,
    InactiveWindows,
    WindowsFailed,
    WindowsUnverified,
    MacOsUnverified,
    NonLocalX11,
    InheritedWayland,
    WaylandFailed,
    X11Failed,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub enum Compositor {
    #[default]
    Unknown,
    Hyprland,
    Sway,
    Niri,
    Plasma,
    Cosmic,
    Gnome,
    Explorer,
    WindowServer,
    X11WindowManager,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub enum Host {
    #[default]
    Unknown,
    LayerShell,
    NoLayerShell,
    WaylandGlobalsMissing,
    X11NotImplemented,
    MacOsNotImplemented,
    NoExplorer,
    ExplorerClassic,
    ExplorerRaised,
    ExplorerSlotUnknown,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub enum Evidence {
    #[default]
    Unknown,
    Missing,
    Present,
    Failed,
    Denied,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Desktop {
    pub session: Session,
    pub compositor: Compositor,
    pub host: Host,
    pub displays: Evidence,
    pub access: Evidence,
}

#[cfg(windows)]
pub fn desktop() -> Desktop {
    crate::windows::diagnose_desktop()
}

#[cfg(target_os = "macos")]
pub fn desktop() -> Desktop {
    macos::probe()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn desktop() -> Desktop {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(display) = std::env::var_os("WAYLAND_DISPLAY") {
        return wayland::probe(std::path::Path::new(&display));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(display) = std::env::var_os("DISPLAY") {
        return x11::probe(display.to_str().unwrap_or(""));
    }
    Desktop::default()
}

#[derive(Deserialize, Serialize)]
pub enum Login {
    Unsupported,
    Off,
    On,
    Foreign,
    Blocked,
    ManualHyprland,
    Systemd,
    Xdg,
    Failed,
    Denied,
}

pub fn login() -> Login {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux_login::probe()
    }
    #[cfg(windows)]
    {
        windows_login()
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    {
        Login::Unsupported
    }
}

#[cfg(windows)]
fn windows_login() -> Login {
    use crate::login::{State, WindowsStartup};

    let Ok(exe) = std::env::current_exe() else {
        return Login::Failed;
    };
    let Some(exe) = exe.to_str() else {
        return Login::Failed;
    };
    match WindowsStartup::new(exe, false).system_state() {
        Ok(State::On) => Login::On,
        Ok(State::Off) => Login::Off,
        Ok(State::Foreign) => Login::Foreign,
        Ok(State::Blocked) => Login::Blocked,
        Ok(State::Portable) => Login::Unsupported,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Login::Denied,
        Err(_) => Login::Failed,
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub enum Api {
    Vulkan,
    Gl,
    Dx12,
    Metal,
}

impl Api {
    fn flag(self) -> wgpu::Backends {
        match self {
            Self::Vulkan => wgpu::Backends::VULKAN,
            Self::Gl => wgpu::Backends::GL,
            Self::Dx12 => wgpu::Backends::DX12,
            Self::Metal => wgpu::Backends::METAL,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct Adapters {
    pub api: Api,
    pub enabled: bool,
    pub hardware: bool,
    pub software: bool,
    pub compute: bool,
    pub preferred: bool,
}

pub fn graphics(preferred: Option<&str>) -> Vec<Adapters> {
    let apis: &[Api] = if cfg!(windows) {
        &[Api::Dx12, Api::Vulkan]
    } else if cfg!(target_os = "macos") {
        &[Api::Metal]
    } else {
        &[Api::Vulkan, Api::Gl]
    };
    let enabled = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
    apis.iter()
        .map(|&api| {
            let flag = api.flag();
            let mut found = Adapters {
                api,
                enabled: enabled.contains(flag),
                hardware: false,
                software: false,
                compute: false,
                preferred: false,
            };
            if found.enabled {
                let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                    backends: flag,
                    ..wgpu::InstanceDescriptor::new_without_display_handle()
                });
                let mut names = Vec::new();
                for adapter in pollster::block_on(instance.enumerate_adapters(flag)) {
                    let info = adapter.get_info();
                    if info.device_type == wgpu::DeviceType::Cpu {
                        found.software = true;
                    } else {
                        found.hardware = true;
                        if preferred.is_some() {
                            names.push(info.name);
                        }
                    }
                    found.compute |= asciimural_shader::has_compute(&adapter);
                }
                found.preferred = preferred
                    .is_some_and(|name| asciimural_shader::find_gpu(&names, name).is_some());
            }
            found
        })
        .collect()
}
