//! Paths shared by the app, CLI and daemon. Discovery does not write files.

use std::io;
use std::path::{Path, PathBuf};

use crate::{Endpoint, endpoint};

#[derive(Clone, Debug)]
pub struct Profile {
    executable: PathBuf,
    config: PathBuf,
    library: PathBuf,
    portable_data: Option<PathBuf>,
    endpoint: Endpoint,
    cli_path_record: Option<PathBuf>,
}

impl Profile {
    /// A marker next to the executable selects portable mode, even when
    /// launched from a terminal in another directory.
    pub fn current() -> io::Result<Self> {
        let override_dir = std::env::var_os("ASCIIMURAL_RUNTIME_DIR").map(PathBuf::from);
        Self::for_executable(&std::env::current_exe()?, override_dir)
    }

    /// Inspect a particular copy without starting it or touching its data.
    pub fn for_executable(exe: &Path, override_dir: Option<PathBuf>) -> io::Result<Self> {
        let exe = exe.canonicalize()?;
        let dir = exe
            .parent()
            .ok_or_else(|| io::Error::other("no executable directory"))?;
        let marker = dir.join("portable.flag");
        match marker.symlink_metadata() {
            Ok(info) if info.is_file() => {
                let data = dir.join("data");
                Ok(Self {
                    config: data.join("config.toml"),
                    library: data.join("wallpapers"),
                    endpoint: endpoint::for_profile(Some(&data), override_dir)?,
                    portable_data: Some(data),
                    executable: exe,
                    cli_path_record: None,
                })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let dirs =
                    directories::ProjectDirs::from("", "", "asciimural").ok_or_else(|| {
                        io::Error::other("can't find the user config and data directories")
                    })?;
                Ok(Self {
                    config: dirs.config_dir().join("config.toml"),
                    library: dirs.data_dir().join("wallpapers"),
                    portable_data: None,
                    executable: exe,
                    endpoint: endpoint::for_profile(None, override_dir)?,
                    cli_path_record: Some(dirs.data_dir().join("cli-path.json")),
                })
            }
            Err(e) => Err(io::Error::new(
                e.kind(),
                format!("can't read {}: {e}", marker.display()),
            )),
            Ok(_) => Err(io::Error::other(format!(
                "{} must be a file",
                marker.display()
            ))),
        }
    }

    /// Prepare a profile for writing, leaving read-only commands free to
    /// discover and read it. Actually create a file to test ACLs/read-only mounts.
    pub fn prepare(&self) -> io::Result<()> {
        let Some(data) = &self.portable_data else {
            return Ok(());
        };
        let write_probe = || -> io::Result<()> {
            std::fs::create_dir_all(data)?;
            tempfile::NamedTempFile::new_in(data)?.close()
        };
        write_probe().map_err(|e| io::Error::new(e.kind(), format!(
            "portable data directory {} is not writable: {e}. Move the portable copy to a writable folder.",
            data.display()
        )))
    }

    /// The executable belonging to this copy.
    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn config(&self) -> &Path {
        &self.config
    }

    pub fn library(&self) -> &Path {
        &self.library
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Where the installed profile records the terminal command it set up
    /// on Linux and macOS. Portable copies never set one up.
    pub fn cli_path_record(&self) -> Option<&Path> {
        self.cli_path_record.as_deref()
    }

    pub fn portable(&self) -> bool {
        self.portable_data.is_some()
    }
}
