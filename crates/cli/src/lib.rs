//! The command line. With no subcommand, `asciimural` opens the app.

mod build;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;

use asciimural_core::asc::{Content, Input};
use asciimural_core::config::{CHARACTER_SIZES, DEFAULT_CHARACTER_SIZE};
use asciimural_core::{Effects, Fit, Placement, Wallpaper};
use asciimural_render_cpu::{Canvas, Font, Renderer, Still, render_grid_still, render_still};
use asciimural_script::{Engine, Event, Instance, Limits};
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
    Daemon {
        /// Settings file to use instead of the default one.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },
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
        /// A trusted .rs file, script crate folder, or Cargo.toml.
        script: PathBuf,
        /// Where to write the .asc (default: next to the file or crate folder).
        #[arg(long, value_name = "ASC")]
        out: Option<PathBuf>,
        /// Leave author source files out of the .asc.
        #[arg(long)]
        no_source: bool,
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
        /// Font size in pixels for an .asc script (6–24).
        #[arg(long, default_value_t = DEFAULT_CHARACTER_SIZE, value_parser = clap::value_parser!(u8).range(6..=24))]
        character_size: u8,
        /// How static or frames art is scaled: fill or fit.
        #[arg(long, value_name = "MODE", default_value = "fill")]
        fit: Fit,
        /// Mouse effects to draw: glow, ripple, lens (comma-separated), or none.
        #[arg(long, value_name = "LIST", default_value = "none")]
        effects: Effects,
        /// Pretend the cursor is at this pixel, for example 960,540.
        #[arg(long, value_name = "X,Y")]
        cursor: Option<Point>,
        /// Pretend the user clicked at the cursor this many seconds ago.
        #[arg(long, value_name = "SECONDS")]
        ripple_age: Option<f32>,
    },
}

/// A pixel position written as `X,Y`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl FromStr for Point {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("expected X,Y in pixels, got `{s}`");
        let (x, y) = s.split_once(',').ok_or_else(bad)?;
        let parse = |v: &str| v.trim().parse::<f32>().ok().filter(|v| v.is_finite());
        Ok(Point {
            x: parse(x).ok_or_else(bad)?,
            y: parse(y).ok_or_else(bad)?,
        })
    }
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
        Some(Command::Daemon { config }) => {
            asciimural_daemon::run(asciimural_daemon::Options { config })
        }
        Some(Command::Build {
            script,
            out,
            no_source,
        }) => build::pack(&script, out.as_deref(), !no_source),
        Some(Command::Render {
            file,
            out,
            size,
            time,
            character_size,
            fit,
            effects,
            cursor,
            ripple_age,
        }) => render(
            &file,
            &out,
            &Still {
                width: size.width,
                height: size.height,
                time,
                fit,
                effects,
                cursor: cursor.map(|p| (p.x, p.y)),
                ripple_age,
            },
            character_size,
        ),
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

type BoxError = Box<dyn std::error::Error>;

/// Loads an `.asc` file, printing its warnings.
fn load(path: &Path) -> Result<Wallpaper, BoxError> {
    let name = path.display();
    let text = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
    let parsed = Wallpaper::parse(&text).map_err(|e| format!("{name}: {e}"))?;
    for w in &parsed.warnings {
        eprintln!("asciimural: warning: {name}: {w}");
    }
    Ok(parsed.wallpaper)
}

fn render(file: &Path, out: &Path, still: &Still, character_size: u8) -> Result<(), BoxError> {
    let wallpaper = load(file)?;
    let canvas = render_frame(&wallpaper, still, character_size)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let f = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    canvas
        .write_png(std::io::BufWriter::new(f))
        .map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(())
}

fn render_frame(
    wallpaper: &Wallpaper,
    still: &Still,
    character_size: u8,
) -> Result<Canvas, BoxError> {
    if !still.time.is_finite() || still.time < 0.0 {
        return Err("time must be finite and at least zero".into());
    }
    if still
        .ripple_age
        .is_some_and(|age| !age.is_finite() || age < 0.0)
    {
        return Err("ripple age must be finite and at least zero".into());
    }
    let mut renderer = Renderer::new(Font::bundled());
    let Content::Script(script) = &wallpaper.content else {
        return Ok(render_still(&mut renderer, wallpaper, still)?);
    };
    if still.width == 0 || still.height == 0 || !CHARACTER_SIZES.contains(&character_size) {
        return Err("invalid size for a script render".into());
    }
    let p = Placement::covering(
        f32::from(character_size),
        still.width,
        still.height,
        renderer.cell_metrics(),
    );
    let program = Engine::new()?.compile(&script.wasm)?;
    let mut instance = Instance::start(&program, 0, Limits::default())?;
    instance.resize(p.cols, p.rows, p.cell_aspect())?;
    if let Some((x, y)) = still.cursor
        && wallpaper.meta.input.contains(&Input::Mouse)
    {
        let (col, row) = p.cell_at(x, y);
        instance.event(Event::MouseMove { col, row })?;
    }
    let grid = instance.frame(still.time)?;
    Ok(render_grid_still(
        &mut renderer,
        grid,
        p,
        &wallpaper.meta,
        still,
    ))
}

fn not_yet(cmd: &Command) -> String {
    let (name, when) = match cmd {
        Command::Daemon { .. } => ("daemon", "milestone 2, feat/wayland"),
        Command::Set { .. } => ("set", "milestone 5, feat/ipc-cli"),
        Command::Next => ("next", "milestone 5, feat/ipc-cli"),
        Command::Pause => ("pause", "milestone 5, feat/ipc-cli"),
        Command::Resume => ("resume", "milestone 5, feat/ipc-cli"),
        Command::List => ("list", "milestone 5, feat/ipc-cli"),
        Command::Status => ("status", "milestone 5, feat/ipc-cli"),
        Command::Build { .. } => unreachable!("handled above"),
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
    fn parses_point() {
        assert_eq!("10,20.5".parse::<Point>(), Ok(Point { x: 10.0, y: 20.5 }));
        assert!("10".parse::<Point>().is_err());
        assert!("a,1".parse::<Point>().is_err());
        assert!("inf,1".parse::<Point>().is_err());
    }

    #[test]
    fn render_writes_a_png() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::env::temp_dir().join(format!("asciimural-cli-{}.png", std::process::id()));
        let still = Still {
            effects: Effects::default(),
            cursor: Some((40.0, 30.0)),
            ..Still::new(80, 60)
        };
        render(
            &root.join("examples/moon.asc"),
            &out,
            &still,
            DEFAULT_CHARACTER_SIZE,
        )
        .unwrap();
        let bytes = std::fs::read(&out).unwrap();
        std::fs::remove_file(&out).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));

        let err = render(
            &root.join("README.md"),
            &out,
            &still,
            DEFAULT_CHARACTER_SIZE,
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("README.md: line 1: not an asciimural wallpaper")
        );
    }

    #[test]
    fn no_command_opens_the_app() {
        let cli = Cli::try_parse_from(["asciimural"]).unwrap();
        assert!(cli.command.is_none());
    }
}
