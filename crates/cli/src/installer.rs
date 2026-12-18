//! Private interface to dist/windows/asciimural.iss. No installer-supplied
//! paths: act on this executable and its installed profile only.

use std::{fs, io, path::Path};

#[cfg(windows)]
#[derive(Debug, clap::Subcommand)]
pub enum Action {
    Stop,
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
