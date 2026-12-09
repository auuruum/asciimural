//! The command line. With no subcommand, `asciimural` opens the app.

use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

use clap::{Parser, Subcommand};

/// Live ASCII wallpapers for every desktop.
///
/// Run with no command to open the app.
#[derive(Debug, Parser)]
#[command(name = "asciimural", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the wallpaper in the background (started at login).
    Daemon,
    /// Show a wallpaper, on every screen or on one.
    Set {
        /// Wallpaper name from the library, or a path to an .asc file.
        wallpaper: String,
        /// Only this screen, for example DP-1.
        #[arg(long, value_name = "NAME")]
        screen: Option<String>,
    },
    /// Switch to the next wallpaper in the library.
    Next,
    /// Pause drawing on every screen.
    Pause,
    /// Resume drawing.
    Resume,
    /// List the wallpapers in the library.
    List,
    /// Show each screen, its wallpaper, the renderer and the fps.
    Status,
    /// Compile a script wallpaper and pack it into an .asc file.
    Build {
        /// The script's source file or crate folder.
        script: PathBuf,
    },
    /// Render one frame of a wallpaper to a PNG file.
    Render {
        /// The .asc file to render.
        file: PathBuf,
        /// Where to write the PNG.
        #[arg(long, value_name = "PNG")]
        out: PathBuf,
        /// Image size in pixels, for example 1920x1080.
        #[arg(long, value_name = "WxH", default_value = "1920x1080")]
        size: Size,
        /// Time in seconds since the wallpaper started.
        #[arg(long, value_name = "SECONDS", default_value_t = 0.0)]
        time: f64,
    },
}

/// A pixel size written as `WIDTHxHEIGHT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl FromStr for Size {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (w, h) = s
            .split_once(['x', 'X'])
            .ok_or_else(|| format!("expected WIDTHxHEIGHT, got `{s}`"))?;
        let parse = |v: &str| match v.trim().parse::<u32>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("`{v}` is not a positive whole number")),
        };
        Ok(Size {
            width: parse(w)?,
            height: parse(h)?,
        })
    }
}

/// Parses the arguments and runs the command.
pub fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        None => asciimural_ui::run(),
        Some(Command::Daemon) => asciimural_daemon::run(),
        Some(cmd) => Err(not_yet(&cmd).into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("asciimural: {err}");
            ExitCode::FAILURE
        }
    }
}

fn not_yet(cmd: &Command) -> String {
    let (name, when) = match cmd {
        Command::Daemon => ("daemon", "milestone 2, feat/wayland"),
        Command::Set { .. } => ("set", "milestone 5, feat/ipc-cli"),
        Command::Next => ("next", "milestone 5, feat/ipc-cli"),
        Command::Pause => ("pause", "milestone 5, feat/ipc-cli"),
        Command::Resume => ("resume", "milestone 5, feat/ipc-cli"),
        Command::List => ("list", "milestone 5, feat/ipc-cli"),
        Command::Status => ("status", "milestone 5, feat/ipc-cli"),
        Command::Build { .. } => ("build", "milestone 3, feat/scripts"),
        Command::Render { .. } => ("render", "milestone 1, feat/core"),
    };
    format!("`{name}` is not implemented yet (planned: {when})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_size() {
        assert_eq!(
            "1920x1080".parse::<Size>(),
            Ok(Size {
                width: 1920,
                height: 1080
            })
        );
        assert!("1920".parse::<Size>().is_err());
        assert!("0x10".parse::<Size>().is_err());
        assert!("ax10".parse::<Size>().is_err());
    }

    #[test]
    fn parses_render_command() {
        let cli = Cli::try_parse_from([
            "asciimural",
            "render",
            "fire.asc",
            "--out",
            "x.png",
            "--size",
            "800x600",
            "--time",
            "1.5",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Render { size, time, .. }) => {
                assert_eq!(size.width, 800);
                assert_eq!(time, 1.5);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn no_command_opens_the_app() {
        let cli = Cli::try_parse_from(["asciimural"]).unwrap();
        assert!(cli.command.is_none());
    }
}
