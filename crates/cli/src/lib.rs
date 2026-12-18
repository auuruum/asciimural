//! The command line. With no subcommand, `asciimural` opens the app.

mod build;
mod check;
mod doctor;
mod frames;
#[cfg(any(windows, test))]
mod installer;
mod new;
mod path;
mod remote;
mod resources;
mod skill;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;

use asciimural_core::config::DEFAULT_CHARACTER_SIZE;
use asciimural_core::{Effects, Fit, Wallpaper};
use asciimural_render_cpu::Still;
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
    #[command(hide = true)]
    NativeDoctor { probe: String },
    #[cfg(windows)]
    #[command(hide = true)]
    Installer {
        #[command(subcommand)]
        action: installer::Action,
    },
    /// Run the wallpaper in the background (started at login).
    Daemon {
        /// Settings file to use instead of the default one.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
        /// Internal login entry: release only a console allocated for this process.
        #[arg(long, hide = true)]
        login: bool,
        /// Internal manager launch: cancel if that manager received Quit.
        #[arg(long, hide = true)]
        from_manager: bool,
    },
    /// Show a wallpaper, on every screen or on one.
    Set {
        /// Wallpaper name from the library, or a path to an .asc file.
        wallpaper: String,
        /// Only this screen, for example DP-1.
        #[arg(long, value_name = "NAME")]
        screen: Option<String>,
        /// Skip the cost check of shader and script files.
        #[arg(long)]
        force: bool,
    },
    /// Switch to the next wallpaper in the library.
    Next,
    /// Pause drawing on every screen.
    Pause,
    /// Resume drawing.
    Resume,
    /// Stop this profile's manager and daemon (login preferences are unchanged).
    Quit,
    /// Check and copy an .asc file into the library without changing the wallpaper.
    ///
    /// Prints the library path. Reuses identical files and adds a numeric
    /// suffix on name conflicts. No running daemon required.
    Import {
        /// Wallpaper file to add to the library.
        #[arg(value_name = "FILE.asc")]
        file: PathBuf,
    },
    /// List the wallpapers in the library, even when the daemon is stopped.
    List,
    /// Show each screen, its wallpaper, the renderer and the fps.
    Status,
    /// Diagnose the current profile without starting the daemon or changing anything.
    Doctor {
        /// Print the versioned, sanitized report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Let terminals run asciimural from any folder, or undo that.
    ///
    /// Without an action, shows what is set up. Only your user account is
    /// changed, never without `add`, and `remove` undoes only what `add` did.
    /// Portable copies never change it.
    Path {
        #[command(subcommand)]
        action: Option<PathAction>,
    },
    /// Show what asciimural costs: CPU, memory and video memory, per screen.
    Resources {
        /// Update every second, like `top`, until Ctrl+C.
        #[arg(long)]
        watch: bool,
        /// Print JSON for scripts and agents.
        #[arg(long, conflicts_with = "watch")]
        json: bool,
    },
    /// Check a wallpaper: validate it, render frames to look at, measure
    /// its cost against the budget. Exit code 1: invalid; 2: over budget.
    Check {
        /// The .asc file.
        file: PathBuf,
        /// Folder for the PNG frames (default: NAME-check next to the file).
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Print JSON for agents (stable format, see docs/authoring.md).
        #[arg(long)]
        json: bool,
        /// Check again every time the file is saved, until Ctrl+C.
        #[arg(long)]
        watch: bool,
        /// Where a shader runs: software (no GPU is opened), gpu or any.
        /// Without it, any, on the GPU chosen in the settings.
        #[arg(long, value_name = "ADAPTER")]
        adapter: Option<Adapter>,
        /// Font size in pixels of the frames (6–24).
        #[arg(long, default_value_t = DEFAULT_CHARACTER_SIZE, value_parser = clap::value_parser!(u8).range(6..=24))]
        character_size: u8,
    },
    /// Start a new shader wallpaper in a folder, ready for you or a coding
    /// agent.
    New {
        /// The folder and wallpaper name.
        name: String,
    },
    /// The coding-agent skill for writing wallpapers.
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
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
        /// Font size in pixels for an .asc script or shader (6–24).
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
        /// Where a shader runs: software (the CPU, reproducible), gpu, or
        /// any. The GPU setting doesn't apply.
        #[arg(long, value_name = "ADAPTER", default_value = "software")]
        adapter: Adapter,
    },
}

#[derive(Clone, Copy, Debug, Subcommand)]
pub enum PathAction {
    /// Show what is set up (the default).
    Status,
    /// Set it up for your user account, without administrator rights.
    Add,
    /// Undo what `add` changed, if it's still as asciimural left it.
    Remove,
}

#[derive(Debug, Subcommand)]
pub enum SkillAction {
    /// Install it for Claude Code (~/.claude/skills) and other agents
    /// (~/.agents/skills).
    Install {
        /// Print SKILL.md instead of installing.
        #[arg(long)]
        print: bool,
        /// Install into this folder instead.
        #[arg(long, value_name = "PATH", conflicts_with = "print")]
        dir: Option<PathBuf>,
    },
}

/// The `--adapter` of `render` and `check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    Software,
    Gpu,
    Any,
}

impl FromStr for Adapter {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "software" | "cpu" => Ok(Adapter::Software),
            "gpu" => Ok(Adapter::Gpu),
            "any" => Ok(Adapter::Any),
            _ => Err(format!(
                "`{s}` is not an adapter; expected software, gpu or any"
            )),
        }
    }
}

impl From<Adapter> for asciimural_shader::AdapterChoice {
    fn from(a: Adapter) -> Self {
        match a {
            Adapter::Software => asciimural_shader::AdapterChoice::Software,
            Adapter::Gpu => asciimural_shader::AdapterChoice::Hardware,
            Adapter::Any => asciimural_shader::AdapterChoice::Any,
        }
    }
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
        None => {
            asciimural_platform::process::release_manager_console();
            asciimural_ui::run()
        }
        Some(Command::Daemon {
            config,
            login,
            from_manager,
        }) => {
            if login {
                asciimural_platform::process::release_manager_console();
            }
            return match asciimural_daemon::run(asciimural_daemon::Options {
                config,
                from_manager,
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("asciimural: {err}");
                    ExitCode::from(asciimural_daemon::failure_exit_code(err.as_ref()))
                }
            };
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
            adapter,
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
            &mut frames::Shaders::new(adapter.into()),
        ),
        Some(Command::Set {
            wallpaper,
            screen,
            force,
        }) => remote::run_set(wallpaper, screen, force),
        Some(Command::Doctor { json }) => return doctor::run(json),
        #[cfg(windows)]
        Some(Command::Installer { action }) => return installer::run(action),
        Some(Command::NativeDoctor { probe }) => {
            return match asciimural_daemon::doctor::run_native_probe(&probe) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        Some(Command::Path { action }) => path::run(action.unwrap_or(PathAction::Status)),
        Some(Command::Resources { watch, json }) => resources::run(watch, json),
        Some(Command::Check {
            file,
            out,
            json,
            watch,
            adapter,
            character_size,
        }) => {
            let opts = check::Options {
                out,
                json,
                adapter,
                character_size,
            };
            return match check::run(&file, &opts, watch) {
                Ok(check::Outcome::Ok) => ExitCode::SUCCESS,
                Ok(check::Outcome::Invalid) => ExitCode::from(1),
                Ok(check::Outcome::OverBudget) => ExitCode::from(2),
                Err(err) => {
                    eprintln!("asciimural: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        Some(Command::New { name }) => new::run(&name),
        Some(Command::Skill {
            action: SkillAction::Install { print, dir },
        }) => skill::install(print, dir.as_deref()),
        Some(Command::Next) => remote::run(asciimural_ipc::Request::Next),
        Some(Command::Pause) => remote::run(asciimural_ipc::Request::Pause),
        Some(Command::Resume) => remote::run(asciimural_ipc::Request::Resume),
        Some(Command::Quit) => remote::run(asciimural_ipc::Request::Quit),
        Some(Command::Import { file }) => import(&file),
        Some(Command::List) => remote::run(asciimural_ipc::Request::List),
        Some(Command::Status) => remote::run(asciimural_ipc::Request::Status),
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

fn import(path: &Path) -> Result<(), BoxError> {
    let profile = asciimural_ipc::Profile::current()?;
    let gpu = asciimural_daemon::saved_gpu(profile.config());
    let result = asciimural_daemon::import(path, profile.library(), &gpu)?;
    println!("{}", result.path.display());
    Ok(())
}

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

fn render(
    file: &Path,
    out: &Path,
    still: &Still,
    character_size: u8,
    shaders: &mut frames::Shaders,
) -> Result<(), BoxError> {
    let wallpaper = load(file)?;
    let canvas = frames::render(&wallpaper, still, character_size, shaders)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let f = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    canvas
        .write_png(std::io::BufWriter::new(f))
        .map_err(|e| format!("{}: {e}", out.display()))?;
    if let Some(adapter) = shaders.adapter() {
        println!("shader ran on {adapter}");
    }
    Ok(())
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
        let mut shaders = frames::Shaders::new(asciimural_shader::AdapterChoice::Any);
        render(
            &root.join("examples/moon.asc"),
            &out,
            &still,
            DEFAULT_CHARACTER_SIZE,
            &mut shaders,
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
            &mut shaders,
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
