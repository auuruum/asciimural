//! `asciimural resources`: what asciimural costs right now.

use std::collections::BTreeMap;
use std::io::Write as _;

use asciimural_daemon::ProcessMeter;
use std::time::{Duration, Instant};

use asciimural_ipc::{Client, Endpoint, ProcessUsage, Renderer, Request, Resources, Response};
use asciimural_platform::process::{self, Lookup};
use serde_json::json;

use crate::BoxError;
use crate::remote::printable;

const MIB: f64 = 1024.0 * 1024.0;
const BAR: usize = 16;

/// The app window, found through the identity it publishes while it holds
/// the app lock: no process scan, and a reused PID reads as exited.
struct App {
    state: &'static str,
    usage: Option<ProcessUsage>,
    pid: Option<u32>,
}

fn app(endpoint: Option<&Endpoint>, meters: &mut BTreeMap<u32, ProcessMeter>) -> App {
    let identity = match endpoint.map(Endpoint::app_identity) {
        Some(Ok(Some(identity))) => identity,
        Some(Ok(None)) => {
            meters.clear();
            return App {
                state: "none",
                usage: None,
                pid: None,
            };
        }
        _ => {
            return App {
                state: "unavailable",
                usage: None,
                pid: None,
            };
        }
    };
    let pid = Some(identity.pid);
    meters.retain(|p, _| *p == identity.pid);
    match process::lookup(identity.pid, identity.started) {
        Lookup::Found(p) => App {
            state: "running",
            usage: Some(meters.entry(p.pid).or_default().sample(&p)),
            pid,
        },
        Lookup::Exited => {
            meters.clear();
            App {
                state: "exited",
                usage: None,
                pid,
            }
        }
        Lookup::Unavailable => App {
            state: "unavailable",
            usage: Some(ProcessUsage {
                pid: identity.pid,
                cpu_percent: None,
                memory_bytes: None,
                video_driver_bytes: None,
                video: Some(asciimural_ipc::VideoMemory {
                    detail: Some("the system doesn't let this process be read".into()),
                    ..Default::default()
                }),
            }),
            pid,
        },
    }
}

struct Totals {
    cpu: Option<f64>,
    memory: Option<u64>,
    /// Driver numbers; asciimural's own estimate for a daemon without them,
    /// and nothing for an app without them: then `partial` is set.
    video: u64,
    partial: bool,
    /// Measured only: `None` if any process lacks a number.
    local: Option<u64>,
    non_local: Option<u64>,
}

fn totals(r: &Resources, apps: &[ProcessUsage]) -> Totals {
    let cpu = r.daemon.cpu_percent.and_then(|start| {
        apps.iter()
            .try_fold(start, |sum, p| Some(sum + p.cpu_percent?))
    });
    let ram = r.daemon.memory_bytes.and_then(|start| {
        apps.iter()
            .try_fold(start, |sum, p| Some(sum + p.memory_bytes?))
    });
    let video = r.daemon.video_driver_bytes.unwrap_or(r.video_bytes)
        + apps
            .iter()
            .filter_map(|p| p.video_driver_bytes)
            .sum::<u64>();
    let partial = r.daemon.video_driver_bytes.is_none()
        || apps.iter().any(|p| p.video_driver_bytes.is_none());
    let measured = |of: fn(&asciimural_ipc::VideoMemory) -> Option<u64>| {
        let mut processes = std::iter::once(&r.daemon).chain(apps);
        processes.try_fold(0, |sum, p| Some(sum + p.video.as_ref().and_then(of)?))
    };
    Totals {
        cpu,
        memory: ram,
        video,
        partial,
        local: measured(asciimural_ipc::VideoMemory::local),
        non_local: measured(asciimural_ipc::VideoMemory::non_local),
    }
}

fn fetch(
    runtime: &tokio::runtime::Runtime,
    endpoint: Result<&Endpoint, &String>,
) -> Result<Resources, String> {
    let endpoint = endpoint.map_err(Clone::clone)?;
    let response = runtime
        .block_on(async {
            Client::connect(endpoint)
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
    let profile = asciimural_ipc::Profile::current().map_err(|e| e.to_string());
    let endpoint = profile.as_ref().map(asciimural_ipc::Profile::endpoint);
    let mut meters = BTreeMap::new();
    if !watch && app(endpoint.ok(), &mut meters).state == "running" {
        // The daemon already keeps ten seconds of history. An app has to
        // be sampled here, without asking it to wake a hidden window.
        std::thread::sleep(Duration::from_secs(10));
    }
    loop {
        let start = Instant::now();
        let resources = fetch(&runtime, endpoint);
        let app = app(endpoint.ok(), &mut meters);
        let apps: Vec<ProcessUsage> = app.usage.iter().cloned().collect();
        if json {
            let total = resources.as_ref().ok().map(|r| {
                let t = totals(r, &apps);
                json!({
                    "cpu_percent": t.cpu,
                    "memory_bytes": t.memory,
                    "video_bytes": t.video,
                    "video_partial": t.partial,
                    "video_local_bytes": t.local,
                    "video_non_local_bytes": t.non_local,
                })
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "resources": 2,
                    "daemon_running": resources.is_ok(),
                    "daemon": resources.as_ref().ok(),
                    "app": apps,
                    "app_state": app.state,
                    "app_pid": app.pid,
                    "total": total,
                }))?
            );
        } else {
            let mut out = std::io::stdout().lock();
            if watch {
                write!(out, "\x1b[2J\x1b[H")?;
            }
            write!(out, "{}", report(resources.as_ref(), &app, &apps, watch))?;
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

/// A number asciimural worked out itself. Nothing is exactly nothing.
fn estimate(bytes: u64) -> String {
    let mark = if bytes > 0 { "~" } else { "" };
    format!("{mark}{}", mib(bytes))
}

fn report(
    resources: Result<&Resources, &String>,
    app: &App,
    apps: &[ProcessUsage],
    color: bool,
) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let process_line = |s: &mut String, what: &str, p: &ProcessUsage| {
        let cpu = p.cpu_percent.map_or_else(
            || "n/a".to_owned(),
            |cpu| format!("{cpu:.1}% {}", bar(cpu, color)),
        );
        let ram = p.memory_bytes.map_or_else(|| "n/a".to_owned(), mib);
        let _ = write!(s, "{what:<7} pid {:<8} CPU {cpu}  RAM {ram}", p.pid);
        if let Some(v) = p.video_driver_bytes {
            let _ = write!(s, "  VRAM {} (driver)", mib(v));
        } else {
            s.push_str("  VRAM n/a (driver)");
        }
        s.push('\n');
        let Some(video) = &p.video else {
            return;
        };
        for adapter in &video.adapters {
            let _ = writeln!(s, "{:<7} {}", "", printable(&adapter.to_string()));
        }
        if let Some(why) = &video.detail {
            let _ = writeln!(s, "{:<7} VRAM n/a: {}", "", printable(why));
        }
    };
    let r = match resources {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(s, "daemon  not running ({e})");
            app_lines(&mut s, app, apps, process_line);
            return s;
        }
    };
    process_line(&mut s, "daemon", &r.daemon);
    app_lines(&mut s, app, apps, process_line);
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
            sc.video_estimate().map_or("—".to_owned(), estimate),
        );
        if let Some(adapter) = &sc.adapter {
            let _ = writeln!(s, "{:<10} {}", "", printable(&adapter.to_string()));
        }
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
    if r.screens.iter().any(|s| s.video_bytes > 0) {
        let _ = writeln!(s, "~ = asciimural's estimate, part of the daemon's VRAM");
    }
    let t = totals(r, apps);
    let (cpu, ram, partial) = (t.cpu, t.memory, t.partial);
    let _ = writeln!(
        s,
        "\ntotal: {} CPU · {} RAM · {} VRAM{}",
        cpu.map_or_else(|| "n/a".to_owned(), |v| format!("{v:.1}%")),
        ram.map_or_else(|| "n/a".to_owned(), mib),
        if r.daemon.video_driver_bytes.is_some() {
            mib(t.video)
        } else {
            estimate(t.video)
        },
        if !partial {
            ""
        } else {
            " (partial; driver data unavailable)"
        }
    );
    s
}

fn app_lines(
    s: &mut String,
    app: &App,
    apps: &[ProcessUsage],
    process_line: impl Fn(&mut String, &str, &ProcessUsage),
) {
    use std::fmt::Write as _;
    match (app.state, app.pid) {
        ("exited", Some(pid)) => {
            let _ = writeln!(s, "{:<7} pid {pid:<8} exited", "app");
        }
        ("unavailable", None) => {
            let _ = writeln!(s, "{:<7} unavailable (runtime directory unreadable)", "app");
        }
        _ => {
            for a in apps {
                process_line(s, "app", a);
            }
        }
    }
}
