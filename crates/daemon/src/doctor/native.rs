use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use asciimural_ipc::Profile;
use asciimural_platform::diagnostics::{
    self, Adapters, Api, Compositor, Desktop, Evidence, Host, Login, Session,
};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Check, Severity, State, check, not_checked};

const BUDGET: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 4096;

/// Private helper mode of the same executable. No daemon, window, writer or
/// logger is initialized. The parent discards even driver/library stderr.
#[doc(hidden)]
pub fn run_native_probe(probe: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match probe {
        "desktop" => serde_json::to_writer(&mut out, &diagnostics::desktop())?,
        "graphics" => {
            // A saved name may contain arbitrary user text. Receive it on a
            // private pipe, never in the command line or the probe reply.
            let mut preferred = String::new();
            io::stdin()
                .lock()
                .take(crate::settings::MAX_SETTINGS as u64 + 1)
                .read_to_string(&mut preferred)?;
            if preferred.len() > crate::settings::MAX_SETTINGS {
                return Err(io::ErrorKind::InvalidData.into());
            }
            serde_json::to_writer(
                &mut out,
                &diagnostics::graphics((!preferred.is_empty()).then_some(preferred.as_str())),
            )?;
        }
        "login" => serde_json::to_writer(&mut out, &diagnostics::login())?,
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    out.flush()
}

async fn probe<T: DeserializeOwned>(
    exe: Option<&Path>,
    kind: &str,
    input: Option<&str>,
) -> Result<T, State> {
    let exe = exe.ok_or(State::Unavailable)?;
    let mut cmd = Command::new(exe);
    cmd.args(["native-doctor", kind])
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if kind == "graphics" {
        // Enumerate headlessly: never let the graphics libraries connect to
        // a remotely forwarded DISPLAY. No devices or surfaces are opened.
        cmd.env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env("MESA_SHADER_CACHE_DISABLE", "true")
            .env("__GL_SHADER_DISK_CACHE", "0");
    }
    asciimural_platform::process::without_console(&mut cmd);
    let mut cmd = tokio::process::Command::from(cmd);
    let result = tokio::time::timeout(BUDGET, async {
        let mut child = cmd.kill_on_drop(true).spawn()?;
        if let Some(input) = input {
            child
                .stdin
                .take()
                .ok_or(io::ErrorKind::BrokenPipe)?
                .write_all(input.as_bytes())
                .await?;
        }
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .take(MAX_REPLY + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 > MAX_REPLY || !child.wait().await?.success() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok::<T, io::Error>(serde_json::from_slice(&bytes)?)
    })
    .await;
    match result {
        Ok(Ok(reply)) => Ok(reply),
        Ok(Err(err)) if err.kind() == io::ErrorKind::PermissionDenied => Err(State::Denied),
        Ok(Err(_)) => Err(State::Failed),
        Err(_) => Err(State::TimedOut),
    }
}

/// The path to run probes with. A probe compares its own path with the
/// Run command, which Settings, the tray and Setup write with this
/// process's ordinary path (`C:\...`), not the profile's canonical one
/// (`\\?\C:\...`). So use this process's path while it still is the
/// profile's executable, and the canonical path otherwise.
fn probe_executable(profile: Option<&Path>, current: Option<PathBuf>) -> Option<PathBuf> {
    match (profile, current) {
        (Some(profile), Some(current))
            if current.canonicalize().is_ok_and(|real| real == profile) =>
        {
            Some(current)
        }
        (Some(profile), _) => Some(profile.to_path_buf()),
        (None, current) => current,
    }
}

pub(super) async fn collect(profile: Option<&Profile>, preferred: Option<&str>) -> Vec<Check> {
    let exe = probe_executable(
        profile.map(Profile::executable),
        std::env::current_exe().ok(),
    );
    let exe = exe.as_deref();
    let login = async {
        match profile {
            Some(p) if p.portable() => info(
                "login",
                State::Unsupported,
                "Portable copies do not register or inspect start at login.",
            ),
            Some(_) => login_check(probe(exe, "login", None).await),
            None => not_checked("login"),
        }
    };
    let (desktop, graphics, login) = tokio::join!(
        probe(exe, "desktop", None),
        probe(exe, "graphics", preferred),
        login
    );
    let mut checks = desktop_checks(desktop);
    checks.extend(graphics_checks(graphics, preferred.is_some()));
    checks.push(login);
    checks
}

fn info(id: &'static str, state: State, message: &'static str) -> Check {
    check(id, state, Severity::Info, message, None)
}

fn warn(id: &'static str, state: State, message: &'static str, remedy: &'static str) -> Check {
    check(id, state, Severity::Warning, message, Some(remedy))
}

fn probe_problem(id: &'static str, state: State, remedy: &'static str) -> Check {
    let message = match state {
        State::TimedOut => "The native probe timed out.",
        State::Denied => "Permission to run the native probe was denied.",
        State::Failed => "The native probe failed.",
        _ => "No executable was available to run the native probe.",
    };
    warn(id, state, message, remedy)
}

const SESSION_HELP: &str = if cfg!(windows) {
    "Run doctor as the signed-in user from an unlocked Windows desktop, not from a service."
} else if cfg!(target_os = "macos") {
    "Run doctor from Terminal in the signed-in macOS desktop session."
} else {
    "Run doctor in a terminal in your own graphical session. For live wallpaper, choose a Wayland compositor with wlr-layer-shell."
};

fn desktop_checks(result: Result<Desktop, State>) -> Vec<Check> {
    let facts = match result {
        Ok(facts) => facts,
        Err(state) => {
            return [
                "session",
                "compositor",
                "desktop_host",
                "displays",
                "desktop_access",
            ]
            .into_iter()
            .map(|id| probe_problem(id, state, SESSION_HELP))
            .collect();
        }
    };
    let session = match facts.session {
        Session::Missing => warn(
            "session",
            State::Missing,
            "No graphical session was found.",
            SESSION_HELP,
        ),
        Session::Wayland => info("session", State::Ok, "Native Wayland session answered."),
        Session::X11 => info(
            "session",
            State::Ok,
            "Local X11 server answered (not a native Wayland connection).",
        ),
        Session::Windows => info("session", State::Ok, "Interactive Windows session."),
        Session::MacOs => info("session", State::Ok, "macOS WindowServer session found."),
        Session::WindowsFailed => warn(
            "session",
            State::Failed,
            "The Windows window station could not be queried.",
            SESSION_HELP,
        ),
        Session::WindowsUnverified => warn(
            "session",
            State::Unavailable,
            "The Windows window station is visible, but lock or connection state could not be verified.",
            SESSION_HELP,
        ),
        Session::MacOsUnverified => warn(
            "session",
            State::Unavailable,
            "No WindowServer session was visible to this process.",
            SESSION_HELP,
        ),
        Session::InactiveWindows => warn(
            "session",
            State::Unavailable,
            "The Windows session is locked or disconnected.",
            SESSION_HELP,
        ),
        Session::NonLocalX11 => warn(
            "session",
            State::Unavailable,
            "DISPLAY does not identify a local Unix X11 socket; no network connection was attempted.",
            SESSION_HELP,
        ),
        Session::InheritedWayland => warn(
            "session",
            State::Unavailable,
            "The session uses an inherited Wayland connection. Doctor did not reuse it.",
            "Run doctor from a terminal in the session with WAYLAND_DISPLAY and XDG_RUNTIME_DIR set.",
        ),
        Session::WaylandFailed => warn(
            "session",
            State::Failed,
            "The Wayland connection or registry query failed.",
            "Check WAYLAND_DISPLAY, XDG_RUNTIME_DIR, and socket access as the desktop user.",
        ),
        Session::X11Failed => warn(
            "session",
            State::Failed,
            "The local X11 connection failed.",
            "Check DISPLAY, XAUTHORITY and X server access as the desktop user.",
        ),
    };
    let compositor = match facts.compositor {
        Compositor::Unknown => warn(
            "compositor",
            State::Unavailable,
            "No recognized compositor or shell was identified.",
            SESSION_HELP,
        ),
        name => info(
            "compositor",
            State::Ok,
            match name {
                Compositor::Hyprland => "Session identifies itself as Hyprland.",
                Compositor::Sway => "Session identifies itself as sway.",
                Compositor::Niri => "Session identifies itself as niri.",
                Compositor::Plasma => "Session identifies itself as KDE Plasma.",
                Compositor::Cosmic => "Session identifies itself as COSMIC.",
                Compositor::Gnome => "Session identifies itself as GNOME.",
                Compositor::Explorer => "Windows Explorer desktop shell found.",
                Compositor::WindowServer => "macOS WindowServer found.",
                Compositor::X11WindowManager => {
                    "An EWMH X11 window manager answered; compositing was not verified."
                }
                Compositor::Unknown => unreachable!(),
            },
        ),
    };
    let host = match facts.host {
        Host::Unknown => warn(
            "desktop_host",
            State::Unavailable,
            "Desktop host capability could not be established.",
            SESSION_HELP,
        ),
        Host::LayerShell => info(
            "desktop_host",
            State::Ok,
            "Wayland advertises wlr-layer-shell, wl_compositor and wl_shm; no wallpaper surface was tested.",
        ),
        Host::NoLayerShell => warn(
            "desktop_host",
            State::Unsupported,
            "This Wayland compositor does not advertise wlr-layer-shell. The GNOME image fallback is not implemented.",
            "Use a session with wlr-layer-shell for live wallpaper, or use offline render.",
        ),
        Host::WaylandGlobalsMissing => warn(
            "desktop_host",
            State::Unsupported,
            "Wayland does not advertise the required compositor or shared-memory protocol.",
            SESSION_HELP,
        ),
        Host::X11NotImplemented => warn(
            "desktop_host",
            State::Unsupported,
            "The X11 wallpaper backend is not implemented.",
            "Sign in to a Wayland session with wlr-layer-shell, or use offline render.",
        ),
        Host::MacOsNotImplemented => warn(
            "desktop_host",
            State::Unsupported,
            "The macOS wallpaper backend is not implemented.",
            "Use the manager for offline editing or render a PNG and set it with macOS wallpaper settings.",
        ),
        Host::NoExplorer => warn(
            "desktop_host",
            State::Missing,
            "No standard Explorer desktop shell was found.",
            "Sign in to the standard Windows Explorer desktop rather than a service or replacement shell.",
        ),
        Host::ExplorerClassic => info(
            "desktop_host",
            State::Ok,
            "A classic Explorer WorkerW wallpaper slot is visible; attachment was not tested.",
        ),
        Host::ExplorerRaised => info(
            "desktop_host",
            State::Ok,
            "A raised Explorer wallpaper slot is visible; attachment was not tested.",
        ),
        Host::ExplorerSlotUnknown => warn(
            "desktop_host",
            State::Unavailable,
            "Explorer exists, but no safe wallpaper slot is visible yet. Doctor does not ask Explorer to create one.",
            "Check that Explorer and the desktop icons are available in the signed-in session.",
        ),
    };
    let displays = evidence(
        "displays",
        facts.displays,
        "The session reports an active display.",
        "The session reports no active displays.",
        "Check that a display is connected and enabled in the desktop display settings.",
    );
    let access = evidence(
        "desktop_access",
        facts.access,
        "Read-only access to the desktop session succeeded; attaching wallpaper and acquiring input were not tested.",
        "No accessible interactive desktop was found.",
        SESSION_HELP,
    );
    vec![session, compositor, host, displays, access]
}

fn evidence(
    id: &'static str,
    value: Evidence,
    present: &'static str,
    missing: &'static str,
    remedy: &'static str,
) -> Check {
    match value {
        Evidence::Present => info(id, State::Ok, present),
        Evidence::Missing => warn(id, State::Missing, missing, remedy),
        Evidence::Unknown => warn(
            id,
            State::Unavailable,
            "There is not enough evidence to check this.",
            remedy,
        ),
        Evidence::Failed => warn(
            id,
            State::Failed,
            "The native query did not succeed.",
            remedy,
        ),
        Evidence::Denied => warn(
            id,
            State::Denied,
            "The desktop server or OS denied access.",
            remedy,
        ),
    }
}

const GRAPHICS_HELP: &str = if cfg!(windows) {
    "Check the DirectX 12 or Vulkan display driver and WGPU_BACKEND. Use CPU for non-shader wallpapers if needed."
} else if cfg!(target_os = "macos") {
    "Check Metal support and WGPU_BACKEND. CPU offline rendering does not require Metal."
} else {
    "Check Vulkan or OpenGL drivers, render-node access and WGPU_BACKEND. Use CPU for non-shader wallpapers if needed."
};

fn graphics_checks(result: Result<Vec<Adapters>, State>, named: bool) -> Vec<Check> {
    let mut checks = vec![info(
        "renderer_cpu",
        State::Ok,
        "The built-in CPU grid renderer is available offline; it does not run WGSL shaders or prove desktop presentation.",
    )];
    let adapters = match result {
        Ok(adapters) => adapters,
        Err(state) => {
            checks.extend(
                [
                    "adapter_hardware",
                    "adapter_software",
                    "renderer_gpu",
                    "renderer_shader",
                ]
                .map(|id| probe_problem(id, state, GRAPHICS_HELP)),
            );
            if named {
                checks.push(probe_problem("adapter_preferred", state, GRAPHICS_HELP));
            }
            return checks;
        }
    };
    if named {
        checks.push(if adapters.iter().any(|a| a.preferred) {
            info("adapter_preferred", State::Ok, "A hardware adapter matches the saved GPU choice; compatibility was not tested.")
        } else {
            warn("adapter_preferred", State::Missing, "No enumerated hardware adapter matches the saved GPU choice.", "Check that the GPU and driver are available, or select an available GPU or Automatic in Settings.")
        });
    }
    let hardware = adapters.iter().any(|a| a.hardware);
    let software = adapters.iter().any(|a| a.software);
    let compute = adapters.iter().any(|a| a.compute);
    for (id, found, yes, no) in [
        (
            "adapter_hardware",
            hardware,
            "A hardware adapter was enumerated.",
            "No hardware adapter was enumerated.",
        ),
        (
            "adapter_software",
            software,
            "A software adapter was enumerated.",
            "No software adapter was enumerated.",
        ),
        (
            "renderer_shader",
            compute,
            "An adapter advertises compute shaders; no shader was run.",
            "No enumerated adapter advertises compute shaders.",
        ),
    ] {
        checks.push(if found {
            info(id, State::Ok, yes)
        } else {
            warn(id, State::Missing, no, GRAPHICS_HELP)
        });
    }
    checks.push(if hardware {
        info("renderer_gpu", State::Unavailable, "Adapters were enumerated without a window. Device creation and per-display GPU presentation were not verified.")
    } else {
        warn("renderer_gpu", State::Missing, "No hardware adapter was available to try GPU presentation. Software compute is reported separately.", GRAPHICS_HELP)
    });
    for a in adapters {
        let id = match a.api {
            Api::Vulkan => "adapter_vulkan",
            Api::Gl => "adapter_gl",
            Api::Dx12 => "adapter_dx12",
            Api::Metal => "adapter_metal",
        };
        checks.push(if !a.enabled {
            warn(
                id,
                State::Unavailable,
                "This backend was not enabled by WGPU_BACKEND.",
                GRAPHICS_HELP,
            )
        } else if a.hardware || a.software {
            info(
                id,
                State::Ok,
                match (a.hardware, a.software) {
                    (true, true) => "Hardware and software adapters found.",
                    (true, false) => "Hardware adapters found.",
                    _ => "Software adapters found.",
                },
            )
        } else {
            warn(
                id,
                State::Missing,
                "No adapter was enumerated on this backend.",
                GRAPHICS_HELP,
            )
        });
    }
    checks
}

fn login_check(result: Result<Login, State>) -> Check {
    const HELP: &str = if cfg!(windows) {
        "Check Settings → Apps → Startup and use the owning copy to manage its login entry."
    } else {
        "Check the user systemd unit or XDG autostart entry; see docs/autostart.md for session-specific setup."
    };
    match result {
        Ok(Login::Unsupported) => info(
            "login",
            State::Unsupported,
            "Start at login is not implemented on this platform.",
        ),
        Ok(Login::Off) => info(
            "login",
            State::Missing,
            "No enabled asciimural start-at-login entry was found.",
        ),
        Ok(Login::Systemd) => info(
            "login",
            State::Ok,
            "A user systemd start-at-login entry was found. Doctor did not check whether the graphical session starts that target.",
        ),
        Ok(Login::Xdg) => info(
            "login",
            State::Ok,
            "An XDG autostart entry was found. Doctor did not check whether this session honors it or whether its command runs.",
        ),
        Ok(Login::On) => info(
            "login",
            State::Ok,
            "A start-at-login entry exists; execution at login was not tested.",
        ),
        Ok(Login::Foreign) => warn(
            "login",
            State::Unavailable,
            "The start-at-login entry is foreign, stale or not recognized.",
            HELP,
        ),
        Ok(Login::Blocked) => warn(
            "login",
            State::Denied,
            "Windows Startup approval is disabled or could not be verified.",
            HELP,
        ),
        Ok(Login::ManualHyprland) => warn(
            "login",
            State::Unavailable,
            "No managed start-at-login entry found; manual Hyprland startup was not inspected.",
            "Check the hyprland.start hook or use a systemd user unit with uwsm; see docs/autostart.md.",
        ),
        Ok(Login::Failed) => warn(
            "login",
            State::Failed,
            "The start-at-login entry could not be read.",
            HELP,
        ),
        Ok(Login::Denied) => warn(
            "login",
            State::Denied,
            "Access to the start-at-login entry was denied.",
            HELP,
        ),
        Err(state) => probe_problem("login", state, HELP),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe runs as this process's own spelling of the profile's
    /// executable, never as another file.
    #[test]
    fn probes_run_as_the_ordinary_path_of_the_profiles_executable() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("installed");
        std::fs::create_dir(&folder).unwrap();
        let exe = folder.join("asciimural.exe");
        std::fs::write(&exe, "").unwrap();
        // Unix: through a linked folder. Windows: `C:\` for `\\?\C:\`.
        #[cfg(unix)]
        let ordinary = {
            std::os::unix::fs::symlink(&folder, dir.path().join("link")).unwrap();
            dir.path().join("link/asciimural.exe")
        };
        #[cfg(windows)]
        let ordinary = exe.clone();
        let canonical = exe.canonicalize().unwrap();
        assert_ne!(ordinary, canonical);
        let chosen = |current: &Path| probe_executable(Some(&canonical), Some(current.into()));
        assert_eq!(chosen(&ordinary), Some(ordinary.clone()));
        let other = folder.join("other.exe");
        std::fs::write(&other, "").unwrap();
        assert_eq!(chosen(&other), Some(canonical.clone()), "another file");
        assert_eq!(chosen(&folder.join("gone.exe")), Some(canonical.clone()));
        assert_eq!(
            probe_executable(None, Some(ordinary.clone())),
            Some(ordinary)
        );
        assert_eq!(probe_executable(Some(&canonical), None), Some(canonical));
    }
}
