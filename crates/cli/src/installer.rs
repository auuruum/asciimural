//! Private interface to dist/windows/asciimural.iss. Only the verified
//! incoming stop helper can address a different, registered executable.

use std::{fs, io, path::Path};

#[cfg(windows)]
#[derive(Debug, clap::Subcommand)]
pub enum Action {
    Stop,
    StopForUpgrade {
        destination: std::path::PathBuf,
    },
    SetupPath {
        #[arg(long)]
        enable: bool,
    },
    SetupLogin {
        #[arg(long)]
        enable: bool,
    },
    RemovePath,
    RemoveLogin,
    DeleteInstalledData,
}

#[cfg(windows)]
pub(crate) fn run(action: Action) -> std::process::ExitCode {
    use std::process::ExitCode;
    match perform(action) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("asciimural: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn perform(action: Action) -> Result<u8, crate::BoxError> {
    use asciimural_platform::{cli_path, installer, login};

    // As in the tray and Settings, use the normal Win32 spelling for
    // registry commands, and the canonical profile path for identity.
    let exe = std::env::current_exe()?;
    let profile = asciimural_ipc::Profile::for_executable(&exe, None)?;
    if profile.portable() {
        return Err("setup cannot manage a portable profile".into());
    }
    let path = cli_path::System::new(&exe, false, None);
    let login = login::WindowsStartup::new(exe.to_str().ok_or("invalid executable path")?, false);
    // Inno keeps a receipt only for integrations not already in place.
    const PREEXISTING: u8 = 10;
    match action {
        Action::Stop => installer::request_stop(profile.executable())?,
        Action::StopForUpgrade { destination } => {
            if let Some(target) = upgrade_target(&installer::installed_directory()?, &destination)?
            {
                installer::request_stop(&target)?;
            }
        }
        Action::SetupPath { enable } => {
            if matches!(
                path.state()?,
                cli_path::State::On(_) | cli_path::State::Present
            ) {
                return Ok(PREEXISTING);
            }
            if enable {
                path.set(true)?;
            }
        }
        Action::SetupLogin { enable } => {
            if matches!(
                login.system_state()?,
                login::State::On | login::State::Blocked
            ) {
                return Ok(PREEXISTING);
            }
            if enable {
                login.set_system(true)?;
            }
        }
        Action::RemovePath => path.remove_current()?,
        Action::RemoveLogin => {
            if matches!(
                login.system_state()?,
                login::State::On | login::State::Blocked
            ) {
                login.set_system(false)?;
            }
        }
        Action::DeleteInstalledData => remove_data(profile.config(), profile.library())?,
    }
    Ok(0)
}

fn redirected(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points, not only symlinks.
        info.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    info.is_symlink()
}

/// Check ancestors from the outside in, including the profile root. A
/// portable copy placed at that root would share data/wallpapers.
fn ordinary_directory(dir: &Path) -> io::Result<bool> {
    let ancestors: Vec<_> = dir.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        let info = match ancestor.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            other => other?,
        };
        if !info.is_dir() || redirected(&info) {
            return Err(io::Error::other("refusing redirected profile data"));
        }
        match ancestor.join("portable.flag").symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(_) => return Err(io::Error::other("refusing portable profile data")),
        }
    }
    Ok(true)
}

// Never run a possibly damaged old executable. Missing files are repairable.
fn upgrade_target(registered: &Path, destination: &Path) -> io::Result<Option<std::path::PathBuf>> {
    if !registered.is_absolute() || registered != destination || !ordinary_directory(registered)? {
        return Err(io::Error::other("invalid upgrade destination"));
    }
    let exe = registered.join("asciimural.exe");
    match exe.symlink_metadata() {
        Ok(info) if info.is_file() && !redirected(&info) => exe.canonicalize().map(Some),
        Ok(_) => Err(io::Error::other("refusing redirected executable")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn remove_data(config: &Path, library: &Path) -> io::Result<()> {
    let has_config = ordinary_directory(config.parent().expect("profile config directory"))?;
    let has_library = ordinary_directory(library)?;
    if has_library {
        // Only the flat library as recognized by the app. No recursive
        // removal, config references, project directories or broken imports.
        for entry in fs::read_dir(library)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("asc"))
            {
                let info = path.symlink_metadata()?;
                if info.is_file()
                    && !redirected(&info)
                    && path
                        .to_str()
                        .is_some_and(|p| asciimural_daemon::load_wallpaper(p).is_ok())
                {
                    fs::remove_file(path)?;
                }
            }
        }
    }
    if has_config {
        match config.symlink_metadata() {
            Ok(info) if info.is_file() && !redirected(&info) => fs::remove_file(config)?,
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const MOON: &str = include_str!("../../../examples/moon.asc");

    #[test]
    fn upgrade_stops_only_the_registered_nonportable_copy_and_allows_repair() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let exe = dir.join("asciimural.exe");
        assert_eq!(upgrade_target(&dir, &dir).unwrap(), None);
        fs::write(&exe, "damaged").unwrap();
        assert_eq!(
            upgrade_target(&dir, &dir).unwrap(),
            Some(exe.canonicalize().unwrap())
        );
        assert!(upgrade_target(&dir, &dir.join("other")).is_err());
        fs::write(dir.join("portable.flag"), "").unwrap();
        assert!(upgrade_target(&dir, &dir).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_does_not_follow_links_to_another_build() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let other = dir.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("asciimural.exe"), "other").unwrap();
        let linked = dir.join("alias");
        std::os::unix::fs::symlink(&other, &linked).unwrap();
        assert!(upgrade_target(&linked, &linked).is_err());
        std::os::unix::fs::symlink(other.join("asciimural.exe"), dir.join("asciimural.exe"))
            .unwrap();
        assert!(upgrade_target(&dir, &dir).is_err());
    }

    #[test]
    fn only_installed_settings_and_flat_library_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("Zoë App");
        let config = root.join("config/config.toml");
        let library = root.join("data/wallpapers");
        let project = library.join("project/source.asc");
        let original = root.join("original.asc");
        let imported = library.join("月.ASC");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::create_dir_all(project.parent().unwrap()).unwrap();
        fs::write(&config, format!("wallpaper = {:?}", original)).unwrap();
        for path in [&original, &project, &imported] {
            fs::write(path, MOON).unwrap();
        }
        let notes = library.join("notes.asc");
        fs::write(&notes, "not a wallpaper").unwrap();
        let marker = root.join("portable.flag");
        fs::write(&marker, "").unwrap();
        assert!(remove_data(&config, &library).is_err());
        assert!(config.exists() && imported.exists());
        fs::remove_file(marker).unwrap();
        remove_data(&config, &library).unwrap();
        assert!(!config.exists() && !imported.exists());
        assert!(project.exists() && original.exists() && notes.exists());
        remove_data(&config, &library).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn redirected_parent_never_reaches_an_external_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("external/wallpapers");
        fs::create_dir_all(&project).unwrap();
        let source = project.join("source.asc");
        fs::write(&source, MOON).unwrap();
        std::os::unix::fs::symlink(root.join("external"), root.join("data")).unwrap();
        assert!(remove_data(&root.join("config.toml"), &root.join("data/wallpapers")).is_err());
        assert!(source.exists());
    }
}
