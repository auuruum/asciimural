use std::fs::{File, metadata, symlink_metadata};
use std::io::{self, Read};
use std::path::Path;

use super::{Compositor, Login, wayland};

pub(super) fn probe() -> Login {
    match directories::BaseDirs::new().map(|dirs| inspect(dirs.config_dir())) {
        Some(Ok(login)) => login,
        Some(Err(err)) if err.kind() == io::ErrorKind::PermissionDenied => Login::Denied,
        _ => Login::Failed,
    }
}

fn inspect(config: &Path) -> io::Result<Login> {
    let unit = config.join("systemd/user/graphical-session.target.wants/asciimural.service");
    let mut stale_unit = false;
    if optional(symlink_metadata(&unit))?.is_some() {
        if optional(metadata(&unit))?.is_some_and(|meta| meta.is_file()) {
            return Ok(Login::Systemd);
        }
        stale_unit = true;
    }

    let entry = config.join("autostart/asciimural.desktop");
    if let Some(meta) = optional(metadata(&entry))? {
        const MAX_ENTRY: u64 = 16 * 1024;
        if !meta.is_file() || meta.len() > MAX_ENTRY {
            return Ok(Login::Foreign);
        }
        let mut bytes = Vec::new();
        File::open(entry)?
            .take(MAX_ENTRY + 1)
            .read_to_end(&mut bytes)?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Ok(Login::Foreign);
        };
        if bytes.len() as u64 > MAX_ENTRY {
            return Ok(Login::Foreign);
        }
        let mut in_entry = false;
        let (mut application, mut exec, mut hidden) = (false, false, false);
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
            } else if let Some((key, value)) = line.split_once('=').filter(|_| in_entry) {
                match key.trim() {
                    "Type" => application = value.trim() == "Application",
                    "Exec" => exec = !value.trim().is_empty(),
                    "Hidden" => hidden = value.trim() == "true",
                    _ => (),
                }
            }
        }
        if !hidden {
            return Ok(if application && exec {
                Login::Xdg
            } else {
                Login::Foreign
            });
        }
    }
    if stale_unit {
        Ok(Login::Foreign)
    } else if matches!(wayland::compositor_hint(), Compositor::Hyprland)
        || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
    {
        Ok(Login::ManualHyprland)
    } else {
        Ok(Login::Off)
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}
