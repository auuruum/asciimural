//! "Start at login" and starting the daemon now (`docs/autostart.md`).
//!
//! Linux: the systemd user unit when the session runs
//! `graphical-session.target` (KDE Plasma, COSMIC, uwsm), otherwise an XDG
//! autostart entry. Windows uses the shared owned HKCU Run integration.
//! macOS remains explicitly unsupported.

use std::io;
use std::process::{Command, ExitStatus, Stdio};

/// Where the daemon would start from at login, if anywhere.
pub fn enabled() -> bool {
    imp::enabled()
}

/// Turns starting at login on or off. Turning it off doesn't stop a
/// running daemon.
pub fn set(on: bool) -> Result<(), String> {
    let profile = asciimural_ipc::Profile::current().map_err(|e| e.to_string())?;
    if profile.portable() {
        return Err("Start at login isn't available in portable mode.".into());
    }
    imp::set(on)
}

#[cfg(windows)]
pub fn state(portable: bool) -> Result<asciimural_platform::login::State, String> {
    imp::state(portable)
}

/// A hint for the Settings row, when the desktop needs something more.
pub fn hint() -> Option<&'static str> {
    imp::hint()
}

/// Whether this platform can do it yet.
pub fn supported() -> bool {
    imp::SUPPORTED
}

/// Starts this copy's daemon now, detached from the app. Notifies the caller
/// when the child exits, including when it refuses desktop ownership.
pub fn start_daemon(
    exited: impl FnOnce(io::Result<ExitStatus>) + Send + 'static,
) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["daemon", "--from-manager"])
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Closing the app's terminal must not stop the daemon.
        command.process_group(0);
    }
    let mut child = asciimural_platform::process::without_console(&mut command).spawn()?;
    std::thread::spawn(move || exited(child.wait()));
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    pub const SUPPORTED: bool = true;

    const UNIT: &str = include_str!("../../../dist/linux/asciimural.service");
    const DESKTOP: &str = include_str!("../../../dist/linux/asciimural.desktop");
    const UNIT_NAME: &str = "asciimural.service";

    fn config_home() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|d| d.config_dir().to_path_buf())
    }

    fn unit_path() -> Option<PathBuf> {
        Some(config_home()?.join("systemd/user").join(UNIT_NAME))
    }

    fn wants_path() -> Option<PathBuf> {
        Some(
            config_home()?
                .join("systemd/user/graphical-session.target.wants")
                .join(UNIT_NAME),
        )
    }

    fn desktop_path() -> Option<PathBuf> {
        Some(config_home()?.join("autostart/asciimural.desktop"))
    }

    pub fn enabled() -> bool {
        let wanted = wants_path().is_some_and(|p| p.exists());
        let entry = desktop_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .is_some_and(|text| !text.lines().any(|l| l.trim() == "Hidden=true"));
        wanted || entry
    }

    fn systemctl(args: &[&str]) -> Result<(), String> {
        let status = Command::new("systemctl")
            .arg("--user")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("systemctl: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`systemctl --user {}` failed", args.join(" ")))
        }
    }

    /// Whether this session starts `graphical-session.target`.
    fn systemd_session() -> bool {
        systemctl(&["is-active", "--quiet", "graphical-session.target"]).is_ok()
    }

    fn exe() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| format!("can't find asciimural: {e}"))?;
        Ok(quoted(&exe))
    }

    pub fn set(on: bool) -> Result<(), String> {
        let unit = unit_path().ok_or("can't find the config folder")?;
        let desktop = desktop_path().ok_or("can't find the config folder")?;
        if !on {
            if unit.exists() {
                systemctl(&["disable", UNIT_NAME])?;
            }
            if desktop.exists() {
                fs::remove_file(&desktop).map_err(|e| format!("{}: {e}", desktop.display()))?;
            }
            return Ok(());
        }
        let exe = exe()?;
        if systemd_session() {
            if !unit.exists() {
                let text = UNIT
                    .lines()
                    .map(|l| {
                        if l.starts_with("ExecStart=") {
                            format!("ExecStart={exe} daemon")
                        } else if l.starts_with("# `cargo install`") {
                            "# Written by the asciimural app.".into()
                        } else {
                            l.into()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                write(&unit, &(text + "\n"))?;
                systemctl(&["daemon-reload"])?;
            }
            systemctl(&["enable", UNIT_NAME])
        } else {
            let text = DESKTOP
                .lines()
                .map(|l| {
                    if l.starts_with("Exec=") {
                        format!("Exec={exe} daemon")
                    } else {
                        l.into()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            write(&desktop, &(text + "\n"))
        }
    }

    fn write(path: &std::path::Path, text: &str) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Quotes a path for `Exec=` and `ExecStart=` when it needs it.
    pub(super) fn quoted(path: &std::path::Path) -> String {
        let s = path.to_string_lossy();
        if s.contains([' ', '"', '\\']) {
            format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            s.into_owned()
        }
    }

    pub fn hint() -> Option<&'static str> {
        let hyprland = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
        (hyprland && !wants_path().is_some_and(|p| p.exists()) && !systemd_session()).then_some(
            "Hyprland doesn't read autostart entries: add asciimural to hyprland.lua (see docs/autostart.md)",
        )
    }
}

#[cfg(windows)]
mod imp {
    use asciimural_platform::login::{State, WindowsStartup};

    pub const SUPPORTED: bool = true;

    fn startup(portable: bool) -> Result<WindowsStartup, String> {
        if portable {
            return Ok(WindowsStartup::new("", true));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe
            .to_str()
            .ok_or("The executable path isn't valid Unicode.")?;
        Ok(WindowsStartup::new(exe, false))
    }

    pub fn state(portable: bool) -> Result<State, String> {
        startup(portable)?
            .system_state()
            .map_err(|e| format!("Can't read Start at login: {e}"))
    }

    pub fn enabled() -> bool {
        matches!(state(false), Ok(State::On | State::Blocked))
    }

    pub fn set(on: bool) -> Result<(), String> {
        startup(false)?
            .set_system(on)
            .map_err(|e| format!("Can't change Start at login: {e}"))
    }

    pub fn hint() -> Option<&'static str> {
        None
    }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
mod imp {
    pub const SUPPORTED: bool = false;

    pub fn enabled() -> bool {
        false
    }

    pub fn set(_: bool) -> Result<(), String> {
        Err("starting at login is not supported yet on this platform \
             (planned with the macOS backend)"
            .into())
    }

    pub fn hint() -> Option<&'static str> {
        None
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::imp::quoted;
    use std::path::Path;

    #[test]
    fn paths_with_spaces_are_quoted() {
        assert_eq!(
            quoted(Path::new("/usr/bin/asciimural")),
            "/usr/bin/asciimural"
        );
        assert_eq!(
            quoted(Path::new("/home/a b/asciimural")),
            "\"/home/a b/asciimural\""
        );
    }
}
