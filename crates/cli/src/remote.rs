use std::path::Path;

use asciimural_ipc::{Client, ClientError, Profile, Renderer, Request, Response};

use crate::BoxError;

fn set(
    profile: &Profile,
    mut wallpaper: String,
    screen: Option<String>,
    force: bool,
) -> Result<Request, BoxError> {
    let path = Path::new(&wallpaper);
    if !wallpaper.starts_with("~/")
        && (wallpaper.contains(['/', '\\'])
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("asc")))
    {
        // The daemon may have started at login, in a different directory.
        wallpaper = std::path::absolute(path)?
            .into_os_string()
            .into_string()
            .map_err(|_| "wallpaper path is not UTF-8")?;
    }
    let mut checked = None;
    if !force {
        wallpaper = asciimural_daemon::resolve(wallpaper, profile.library())?;
        let source = asciimural_daemon::load_source(&wallpaper)?;
        let gpu = asciimural_daemon::saved_gpu(profile.config());
        asciimural_daemon::budget::validate(&source.wallpaper, &gpu).map_err(|e| {
            format!("{wallpaper}: {e}. Run `asciimural check` for details, or add --force to skip the cost check")
        })?;
        // The daemon reads the file again: it must be the version measured.
        checked = source.revision();
    }
    Ok(Request::Set {
        wallpaper,
        screen,
        checked,
    })
}

pub(crate) fn run_set(
    wallpaper: String,
    screen: Option<String>,
    force: bool,
) -> Result<(), BoxError> {
    let profile = Profile::current()?;
    let request = set(&profile, wallpaper, screen, force)?;
    run_in(profile, request)
}

pub(crate) fn run(request: Request) -> Result<(), BoxError> {
    run_in(Profile::current()?, request)
}

fn run_in(profile: Profile, request: Request) -> Result<(), BoxError> {
    let endpoint = profile.endpoint();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let listing = matches!(request, Request::List);
    let quitting = matches!(request, Request::Quit);
    let response =
        runtime.block_on(async { Client::connect(endpoint).await?.request(request).await });
    let response = match response {
        Err(ClientError::Connect(e))
            if quitting
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
        {
            // An offline manager (including one between subscriptions) must
            // close too. Never launch or contact another profile to do so.
            endpoint.signal_app_quit()?;
            Response::Ok
        }
        Err(ClientError::Connect(e))
            if listing
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
        {
            Response::Library {
                wallpapers: asciimural_daemon::library(profile.library())?,
            }
        }
        other => other?,
    };
    match response {
        // The CLI never asks for a wallpaper's source.
        Response::Ok | Response::Source { .. } => (),
        Response::Library { wallpapers } => {
            for wallpaper in wallpapers {
                if wallpaper.builtin {
                    println!("{}", wallpaper.name.escape_debug());
                } else {
                    println!(
                        "{}\t{}",
                        wallpaper.name.escape_debug(),
                        wallpaper.wallpaper.escape_debug()
                    );
                }
            }
        }
        Response::Status { status } => {
            println!("{}", if status.paused { "Paused" } else { "Running" });
            if let Some(error) = status.desktop_error {
                println!("{error}");
            } else if status.screens.is_empty() {
                println!("No connected screens");
            }
            for screen in status.screens {
                let renderer = match screen.renderer {
                    Some(Renderer::Cpu) => "cpu",
                    Some(Renderer::Gpu) => "gpu",
                    None => "no active renderer",
                };
                let warning = screen.wallpaper.as_ref().and_then(|w| w.warning.clone());
                let wallpaper = match screen.wallpaper {
                    Some(w) if w.name == w.selection => w.name.escape_debug().to_string(),
                    Some(w) => {
                        format!("{} ({})", w.name.escape_debug(), w.selection.escape_debug())
                    }
                    None => "no frame yet".into(),
                };
                println!(
                    "{} ({}x{}): {wallpaper}, {renderer}, {:.1} fps{}",
                    screen.name.escape_debug(),
                    screen.width,
                    screen.height,
                    screen.fps,
                    if screen.covered { " (covered)" } else { "" }
                );
                if let Some(gpu) = screen.gpu {
                    println!("  GPU: {}", printable(&gpu));
                }
                if let Some(problem) = screen.gpu_problem {
                    println!("  GPU unavailable: {}", printable(&problem));
                }
                if let Some(h) = screen.heavy {
                    println!("  heavy: {}", h.detail.escape_debug());
                }
                for w in screen.assignment_warning.into_iter().chain(warning) {
                    println!("  warning: {}", w.escape_debug());
                }
            }
        }
        Response::Settings { .. } | Response::Resources { .. } => {
            return Err("unexpected reply from daemon".into());
        }
    }
    Ok(())
}

/// `text` from a driver or a settings file, safe for a terminal. Unlike
/// `escape_debug`, it keeps quotes readable.
pub(crate) fn printable(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        match c.is_control() {
            true => out.extend(c.escape_debug()),
            false => out.push(c),
        }
        out
    })
}
