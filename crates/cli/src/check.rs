//! `asciimural check`: the author's eyes and scale (ADR 0025). Validates a
//! wallpaper, renders a few frames to look at, measures what it costs and
//! says whether it fits the budget.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use asciimural_core::config::GpuPreference;
use asciimural_core::{Effects, Fit, Wallpaper};
use asciimural_daemon::budget::{self, Cost, Measure};
use asciimural_render_cpu::Still;
use asciimural_shader::AdapterChoice;
use serde_json::{Value, json};

use crate::frames::{self, Shaders};
use crate::{Adapter, BoxError};

/// Version of the `--json` output. Fields are only added within a version.
pub const JSON_VERSION: u32 = 1;
/// Frames measured for the cost.
const MEASURE_FRAMES: u32 = 60;
/// Size of the PNGs.
const PNG: (u32, u32) = (1280, 720);

/// Why `check` failed, as an exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// The file or the shader is invalid: exit 1.
    Invalid,
    /// Valid, but over budget: exit 2.
    OverBudget,
}

pub struct Options {
    pub out: Option<PathBuf>,
    pub json: bool,
    /// `None` follows the GPU setting; an explicit adapter ignores it.
    pub adapter: Option<Adapter>,
    pub character_size: u8,
}

/// Runs the check; with `watch`, again after every save until interrupted.
pub fn run(file: &Path, opts: &Options, watch: bool) -> Result<Outcome, BoxError> {
    if !watch {
        return Ok(check(file, opts));
    }
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut last = None;
    loop {
        let now = modified(file);
        if Some(now) != last {
            last = Some(now);
            if !opts.json {
                println!("\n── {} ──", chrono_free_time());
            }
            check(file, opts);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn chrono_free_time() -> String {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!(
        "{:02}:{:02}:{:02} UTC",
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60
    )
}

/// One check: prints the report and returns the outcome.
pub fn check(file: &Path, opts: &Options) -> Outcome {
    let mut report = Report::new(file);
    let outcome = check_into(file, opts, &mut report);
    report.outcome = outcome;
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report.json()).unwrap());
    } else {
        print!("{}", report.text());
    }
    outcome
}

fn check_into(file: &Path, opts: &Options, report: &mut Report) -> Outcome {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => {
            report.errors.push(format!("{}: {e}", file.display()));
            return Outcome::Invalid;
        }
    };
    let parsed = match Wallpaper::parse(&text) {
        Ok(p) => p,
        Err(e) => {
            report.errors.push(e.to_string());
            return Outcome::Invalid;
        }
    };
    report.warnings = parsed.warnings.iter().map(ToString::to_string).collect();
    let wallpaper = parsed.wallpaper;
    report.name = Some(wallpaper.meta.name.clone());
    report.kind = Some(wallpaper.kind().as_str());
    report.fps = wallpaper.fps();
    if wallpaper.shader().is_some()
        && let Err(e) = asciimural_shader::Program::compile(&wallpaper)
    {
        report.errors.push(e.to_string());
        return Outcome::Invalid;
    }

    // Frames to look at.
    let out = opts.out.clone().unwrap_or_else(|| default_out(file));
    if let Err(e) = std::fs::create_dir_all(&out) {
        report.errors.push(format!("{}: {e}", out.display()));
        return Outcome::Invalid;
    }
    let (choice, gpu) = match opts.adapter {
        Some(adapter) => (adapter.into(), GpuPreference::Auto),
        None => (AdapterChoice::Any, saved_gpu()),
    };
    let mut shaders = Shaders::preferring(choice, gpu.clone());
    let center = (PNG.0 as f32 / 2.0, PNG.1 as f32 / 2.0);
    let shots = [
        ("t0", 0.0, None, None, "the first frame, no mouse"),
        ("t2", 2.0, None, None, "after 2 seconds, no mouse"),
        ("t5", 5.0, None, None, "after 5 seconds, no mouse"),
        (
            "mouse",
            2.0,
            Some(center),
            None,
            "after 2 seconds, mouse in the center",
        ),
        (
            "click",
            2.3,
            Some(center),
            Some(0.3),
            "0.3 seconds after a click in the center",
        ),
    ];
    for (name, time, cursor, click, about) in shots {
        let still = Still {
            width: PNG.0,
            height: PNG.1,
            time,
            fit: Fit::Fill,
            effects: Effects::NONE,
            cursor,
            ripple_age: click,
        };
        let path = out.join(format!("{name}.png"));
        let result = frames::render(&wallpaper, &still, opts.character_size, &mut shaders)
            .and_then(|canvas| {
                let f = std::fs::File::create(&path)?;
                canvas.write_png(std::io::BufWriter::new(f))?;
                Ok(())
            });
        match result {
            Ok(()) => report.frames.push(Shot {
                path,
                time,
                cursor,
                click,
                about,
            }),
            Err(e) => {
                report.errors.push(format!("rendering {name}: {e}"));
                return Outcome::Invalid;
            }
        }
    }

    // Cost.
    let hardware = (choice != AdapterChoice::Software).then_some(&gpu);
    match budget::measure(&wallpaper, MEASURE_FRAMES, hardware) {
        Ok(cost) => {
            let ok = cost.ok();
            report.cost = Some(cost);
            if ok { Outcome::Ok } else { Outcome::OverBudget }
        }
        Err(e) => {
            report.errors.push(format!("measuring: {e}"));
            Outcome::Invalid
        }
    }
}

/// The GPU setting of this profile.
fn saved_gpu() -> GpuPreference {
    match asciimural_ipc::Profile::current() {
        Ok(profile) => asciimural_daemon::saved_gpu(profile.config()),
        Err(_) => GpuPreference::Auto,
    }
}

/// `NAME-check/` next to `NAME.asc`.
fn default_out(file: &Path) -> PathBuf {
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("wallpaper");
    file.with_file_name(format!("{stem}-check"))
}

struct Shot {
    path: PathBuf,
    time: f64,
    cursor: Option<(f32, f32)>,
    click: Option<f32>,
    about: &'static str,
}

struct Report {
    file: PathBuf,
    name: Option<String>,
    kind: Option<&'static str>,
    fps: Option<f32>,
    warnings: Vec<String>,
    errors: Vec<String>,
    frames: Vec<Shot>,
    cost: Option<Cost>,
    outcome: Outcome,
}

impl Report {
    fn new(file: &Path) -> Report {
        Report {
            file: file.to_path_buf(),
            name: None,
            kind: None,
            fps: None,
            warnings: Vec::new(),
            errors: Vec::new(),
            frames: Vec::new(),
            cost: None,
            outcome: Outcome::Invalid,
        }
    }

    fn verdict(&self) -> &'static str {
        match self.outcome {
            Outcome::Ok => "ok",
            Outcome::Invalid => "invalid",
            Outcome::OverBudget => "over budget",
        }
    }

    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let _ = write!(s, "{}", self.file.display());
        if let (Some(name), Some(kind)) = (&self.name, self.kind) {
            let _ = write!(s, ": {name} ({kind}");
            if let Some(fps) = self.fps {
                let _ = write!(s, ", {fps} fps");
            }
            s.push(')');
        }
        s.push('\n');
        for w in &self.warnings {
            let _ = writeln!(s, "  warning: {w}");
        }
        for e in &self.errors {
            let _ = writeln!(s, "  error: {e}");
        }
        if !self.frames.is_empty() {
            let _ = writeln!(s, "  frames:");
            for f in &self.frames {
                let _ = writeln!(s, "    {} ({})", f.path.display(), f.about);
            }
        }
        if let Some(c) = &self.cost {
            let _ = writeln!(
                s,
                "  cost at {}×{}, 12 px ({} × {} cells), {} fps:",
                budget::SCREEN.0,
                budget::SCREEN.1,
                c.grid.0,
                c.grid.1,
                c.fps
            );
            let line = |s: &mut String, what: &str, m: &Measure, unit: &str| {
                let _ = writeln!(
                    s,
                    "    {what} ({}): {:.3}{unit} (budget {}{unit})  {}",
                    m.on,
                    m.value,
                    m.budget,
                    if m.ok() { "ok" } else { "OVER" }
                );
            };
            if let Some(m) = &c.gpu_ms {
                line(&mut s, "GPU", m, " ms per frame");
            }
            if let Some(m) = &c.software_percent {
                line(&mut s, "CPU, software adapter", m, "% of a core");
            }
            if let Some(m) = &c.script_percent {
                line(&mut s, "CPU, script", m, "% of a core");
            }
            if c.gpu_ms.is_none() && c.software_percent.is_none() && c.script_percent.is_none() {
                let _ = writeln!(s, "    nothing to measure: it is drawn once per change");
            }
            for n in &c.notes {
                let _ = writeln!(s, "    note: {n}");
            }
        }
        let _ = writeln!(s, "  verdict: {}", self.verdict());
        if self.outcome == Outcome::OverBudget
            && let Some(c) = &self.cost
        {
            for o in c.over() {
                let _ = writeln!(s, "    over: {o}");
            }
            let _ = writeln!(
                s,
                "    usual fixes: fewer fbm octaves, lower frequencies, no per-cell loops, fewer prev() reads"
            );
        }
        s
    }

    fn json(&self) -> Value {
        let measure = |m: &Option<Measure>| {
            m.as_ref()
                .map(|m| json!({ "on": m.on, "value": m.value, "budget": m.budget, "ok": m.ok() }))
        };
        json!({
            "check": JSON_VERSION,
            // Paths that aren't UTF-8 are written lossily: serializing a
            // `PathBuf` would fail, and `json!` panics on that.
            "file": self.file.to_string_lossy(),
            "name": self.name,
            "kind": self.kind,
            "fps": self.fps,
            "verdict": self.verdict(),
            "ok": self.outcome == Outcome::Ok,
            "warnings": self.warnings,
            "errors": self.errors,
            "frames": self.frames.iter().map(|f| json!({
                "path": f.path.to_string_lossy(),
                "time": f.time,
                "cursor": f.cursor.map(|(x, y)| json!([x, y])),
                "click_age": f.click,
                "about": f.about,
            })).collect::<Vec<_>>(),
            "cost": self.cost.as_ref().map(|c| json!({
                "screen": [budget::SCREEN.0, budget::SCREEN.1],
                "character_size": budget::CHARACTER_SIZE,
                "grid": [c.grid.0, c.grid.1],
                "fps": c.fps,
                "gpu_ms_per_frame": measure(&c.gpu_ms),
                "software_percent_of_core": measure(&c.software_percent),
                "script_percent_of_core": measure(&c.script_percent),
                "over": c.over(),
                "notes": c.notes,
            })),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn paths_that_are_not_utf8_still_make_json() {
        let file = std::path::Path::new(OsStr::from_bytes(b"bad\xff.asc"));
        let json = super::Report::new(file).json();
        assert_eq!(json["file"], "bad\u{fffd}.asc");
    }
}
