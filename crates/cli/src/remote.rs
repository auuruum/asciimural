use std::path::Path;

use asciimural_ipc::{Client, Endpoint, Renderer, Request, Response};

use crate::BoxError;

pub(crate) fn set(mut wallpaper: String, screen: Option<String>) -> Result<Request, BoxError> {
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
    Ok(Request::Set { wallpaper, screen })
}

pub(crate) fn run(request: Result<Request, BoxError>) -> Result<(), BoxError> {
    let request = request?;
    let endpoint = Endpoint::current()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let response =
        runtime.block_on(async { Client::connect(&endpoint).await?.request(request).await })?;
    match response {
        Response::Ok => (),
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
            if status.screens.is_empty() {
                println!("No connected screens");
            }
            for screen in status.screens {
                let renderer = match screen.renderer {
                    Some(Renderer::Cpu) => "cpu",
                    Some(Renderer::Gpu) => "gpu",
                    None => "no active renderer",
                };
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
            }
        }
        Response::Settings { .. } => return Err("unexpected settings reply from daemon".into()),
    }
    Ok(())
}
