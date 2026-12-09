//! The background process that owns the wallpaper. It reads the config,
//! drives a platform backend and answers IPC requests. Closing the app never
//! stops it.

/// Runs the daemon until it is told to stop.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    asciimural_platform::start_wallpaper()?;
    Ok(())
}
