//! `asciimural resources`: what asciimural costs right now.

use std::collections::BTreeMap;
use std::io::Write as _;

use asciimural_daemon::ProcessMeter;
use std::time::{Duration, Instant};

use asciimural_ipc::{Client, Endpoint, ProcessUsage, Renderer, Request, Resources, Response};
use asciimural_platform::process;
use serde_json::json;

use crate::BoxError;

const MIB: f64 = 1024.0 * 1024.0;
const BAR: usize = 16;

/// The app is the same executable without a subcommand.
fn apps(meters: &mut BTreeMap<u32, ProcessMeter>) -> Vec<ProcessUsage> {
    let found = process::find("asciimural");
    meters.retain(|pid, _| found.iter().any(|p| p.pid == *pid));
    found
        .into_iter()
        .filter(|p| p.pid != process::own_pid() && p.args.len() == 1)
        .map(|p| meters.entry(p.pid).or_default().sample(&p))
        .collect()
}

fn totals(r: &Resources, apps: &[ProcessUsage]) -> (f64, u64, u64, bool) {
    let cpu = r.daemon.cpu_percent + apps.iter().map(|p| p.cpu_percent).sum::<f64>();
    let ram = r.daemon.memory_bytes + apps.iter().map(|p| p.memory_bytes).sum::<u64>();
    let vram = r.daemon.video_driver_bytes.unwrap_or(r.video_bytes)
        + apps
            .iter()
            .filter_map(|p| p.video_driver_bytes)
            .sum::<u64>();
    let partial = r.daemon.video_driver_bytes.is_none()
        || apps.iter().any(|p| p.video_driver_bytes.is_none());
    (cpu, ram, vram, partial)
}

fn fetch(runtime: &tokio::runtime::Runtime) -> Result<Resources, String> {
    let endpoint = Endpoint::current().map_err(|e| e.to_string())?;
    let response = runtime
        .block_on(async {
            Client::connect(&endpoint)
                .await?
                .request(Request::Resources)
                .await
        })
        .map_err(|e| e.to_string())?;
    match response {
        Response::Resources { resources } => Ok(resources),
        _ => Err("unexpected reply from the daemon".into()),
    }
}

pub fn run(watch: bool, json: bool) -> Result<(), BoxError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut meters = BTreeMap::new();
    if !watch && !apps(&mut meters).is_empty() {
        // The daemon already keeps ten seconds of history. An app has to
        // be sampled here, without asking it to wake a hidden window.
        std::thread::sleep(Duration::from_secs(10));
    }
    loop {
        let start = Instant::now();
        let resources = fetch(&runtime);
        let apps = apps(&mut meters);
        if json {
            let total = resources.as_ref().ok().map(|r| {
                let (cpu, ram, video, partial) = totals(r, &apps);
                json!({"cpu_percent":cpu, "memory_bytes":ram, "video_bytes":video, "video_partial":partial})
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "resources": 1,
                    "daemon_running": resources.is_ok(),
                    "daemon": resources.as_ref().ok(),
                    "app": apps,
                    "total": total,
                }))?
            );
        } else {
            let mut out = std::io::stdout().lock();
            if watch {
                write!(out, "\x1b[2J\x1b[H")?;
            }
            write!(out, "{}", report(resources.as_ref(), &apps, watch))?;
            if watch && resources.is_ok() {
                writeln!(out, "\nCtrl+C to stop")?;
            }
            out.flush()?;
        }
        if let Err(e) = resources {
            return Err(format!("daemon not running ({e})").into());
        }
        if !watch {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
    }
}

fn bar(percent: f64, color: bool) -> String {
    const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    // A full bar is 10% of a core: asciimural should stay well below.
    let eighths = ((percent / 10.0).clamp(0.0, 1.0) * (BAR * 8) as f64).round() as usize;
    let mut s: String = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        s.push(EIGHTHS[eighths % 8 - 1]);
    }
    let pad = BAR - s.chars().count();
    s.push_str(&" ".repeat(pad));
    if !color {
        return format!("▕{s}▏");
    }
    let code = if percent < 2.0 {
        32
    } else if percent < 5.0 {
        33
    } else {
        31
    };
    format!("▕\x1b[{code}m{s}\x1b[0m▏")
}

fn mib(bytes: u64) -> String {
    format!("{:.0} MiB", bytes as f64 / MIB)
}

fn report(resources: Result<&Resources, &String>, apps: &[ProcessUsage], color: bool) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let process_line = |s: &mut String, what: &str, p: &ProcessUsage| {
        let _ = write!(
            s,
            "{what:<7} pid {:<8} CPU {:>5.1}% {}  RAM {:>8}",
            p.pid,
            p.cpu_percent,
            bar(p.cpu_percent, color),
            mib(p.memory_bytes)
        );
        if let Some(v) = p.video_driver_bytes {
            let _ = write!(s, "  VRAM {} (driver)", mib(v));
        } else {
            s.push_str("  VRAM n/a (driver)");
        }
        s.push('\n');
    };
    let r = match resources {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(s, "daemon  not running ({e})");
            for a in apps {
                process_line(&mut s, "app", a);
            }
            return s;
        }
    };
    process_line(&mut s, "daemon", &r.daemon);
    for a in apps {
        process_line(&mut s, "app", a);
    }
    let _ = writeln!(
        s,
        "GPU     {}",
        r.gpu.as_deref().unwrap_or("not in use").escape_debug()
    );
    if let Some(soft) = &r.software {
        let _ = writeln!(
            s,
            "CPU     shaders on the software adapter ({})",
            soft.escape_debug()
        );
    }
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "{:<10} {:<26} {:<4} {:>9} {:>7} {:>9} {:>9} {:>8}",
        "screen", "wallpaper", "on", "fps", "CPU", "frame CPU", "frame GPU", "VRAM"
    );
    for sc in &r.screens {
        let wallpaper = sc.wallpaper.as_ref().map_or("—".to_owned(), |w| {
            let kind = w.kind.as_deref().unwrap_or("error");
            // Wallpaper text comes from files: never let it reach the
            // terminal as control sequences.
            let mut n = format!("{} ({})", w.name.escape_debug(), kind.escape_debug());
            if n.chars().count() > 26 {
                n = n.chars().take(25).collect::<String>() + "…";
            }
            n
        });
        let on = match (sc.renderer, sc.software) {
            (_, true) => "cpu*",
            (Some(Renderer::Gpu), _) => "gpu",
            (Some(Renderer::Cpu), _) => "cpu",
            (None, _) => "—",
        };
        let _ = writeln!(
            s,
            "{:<10} {:<26} {:<4} {:>4.0}/{:<4.0} {:>6.1}% {:>6.2} ms {:>9} {:>8}",
            sc.name.escape_debug().to_string(),
            wallpaper,
            on,
            sc.fps,
            sc.fps_target,
            sc.cpu_percent,
            sc.frame_cpu_ms,
            sc.frame_gpu_ms
                .map_or("—".to_owned(), |g| format!("{g:.2} ms")),
            mib(sc.video_bytes),
        );
        if let Some(h) = &sc.heavy {
            let _ = writeln!(s, "{:<10} heavy: {}", "", h.detail.escape_debug());
        }
        if let Some(w) = sc.wallpaper.as_ref().and_then(|w| w.warning.as_ref()) {
            let _ = writeln!(s, "{:<10} warning: {}", "", w.escape_debug());
        }
    }
    if r.screens.iter().any(|s| s.software) {
        let _ = writeln!(s, "cpu* = a shader on the software adapter");
    }
    let (cpu, ram, vram, partial) = totals(r, apps);
    let _ = writeln!(
        s,
        "\ntotal: {cpu:.1}% CPU · {} RAM · {} VRAM{}",
        mib(ram),
        mib(vram),
        if !partial {
            ""
        } else {
            " (partial; driver data unavailable)"
        }
    );
    s
}
