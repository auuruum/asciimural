//! File import shared by the CLI and the app's drop target. No IPC or settings writes.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use asciimural_core::config::GpuPreference;

use crate::settings::{MAX_LIBRARY_ENTRIES, library_paths, read_disk, read_wallpaper};

pub struct Import {
    /// The new copy or the identical file already in the library.
    pub path: PathBuf,
    pub added: bool,
}

/// Validate the exact bytes that will be installed, then publish the whole
/// file at once. A concurrent import must never replace another wallpaper.
/// `gpu` is the setting the wallpaper will play with.
pub fn import(path: &Path, dir: &Path, gpu: &GpuPreference) -> Result<Import, String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("asc"))
    {
        return Err(format!("{} isn't an .asc wallpaper", path.display()));
    }
    let (wallpaper, text) = read_wallpaper(path)?;
    crate::budget::validate(&wallpaper, gpu).map_err(|e| format!("{}: {e}", path.display()))?;

    // Check all names, including numbered copies even if an earlier one was deleted.
    let identical = |p: &Path| {
        p.to_str().is_some()
            && p.metadata()
                .is_ok_and(|m| m.is_file() && m.len() == text.len() as u64)
            && read_disk(p, text.len()).is_ok_and(|existing| existing == text)
    };
    let installed = |paths: &[PathBuf]| {
        paths.iter().find(|p| identical(p)).map(|existing| Import {
            path: existing.clone(),
            added: false,
        })
    };
    // Nothing to write needs no lock, so a read-only library still accepts it.
    if let Some(existing) = library_paths(dir).ok().and_then(|p| installed(&p)) {
        return Ok(existing);
    }

    let err = |e: io::Error| {
        format!(
            "can't import {} into {}: {e}",
            path.display(),
            dir.display()
        )
    };
    fs::create_dir_all(dir).map_err(err)?;
    // Serialize the scan through publication across CLI and app processes.
    // Keep the lock file: unlinking it would let new writers lock a different inode.
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".import.lock"))
        .map_err(err)?;
    lock.lock().map_err(err)?;

    let paths = library_paths(dir).map_err(|e| e.to_string())?;
    if let Some(existing) = installed(&paths) {
        return Ok(existing);
    }
    if paths.len() >= MAX_LIBRARY_ENTRIES {
        return Err(format!(
            "{}: library is full ({MAX_LIBRARY_ENTRIES} files)",
            dir.display()
        ));
    }

    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut target = dir.join(format!("{stem}.asc"));
    if target.to_str().is_none() {
        return Err(format!("{}: library path is not UTF-8", dir.display()));
    }
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
    file.write_all(text.as_bytes()).map_err(err)?;
    file.as_file().sync_all().map_err(err)?;
    let mut n = 2;
    loop {
        match file.persist_noclobber(&target) {
            Ok(_) => {
                return Ok(Import {
                    path: target,
                    added: true,
                });
            }
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                // Another process may have published the same file since the scan.
                if identical(&target) {
                    return Ok(Import {
                        path: target,
                        added: false,
                    });
                }
                file = e.file;
                target = dir.join(format!("{stem}-{n}.asc"));
                n += 1;
            }
            Err(e) => return Err(err(e.error)),
        }
    }
}
