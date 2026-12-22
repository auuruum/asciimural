//! The settings file, `config.toml`: its model, its parser and the file a new
//! user starts with. The format is described in `docs/config.md`.
//!
//! Like the rest of this crate, nothing here touches the disk: callers pass
//! the text in and get a [`Config`] (plus warnings) back.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use toml::de::{DeTable, DeValue};
use toml::{Table, Value};

use crate::asc::{MAX_FPS, Problem};
use crate::{Effects, Fit, Rgb};

/// The wallpaper every screen shows until the user picks one.
pub const DEFAULT_WALLPAPER: &str = "ouranos";
/// Frame rate cap when the file doesn't set one.
pub const DEFAULT_FPS_CAP: u32 = 60;
/// The frame rate used on battery when `save_battery` is on.
pub const BATTERY_FPS: u32 = 10;
/// Default font size in pixels for a script's grid.
pub const DEFAULT_CHARACTER_SIZE: u8 = 12;
pub const CHARACTER_SIZES: std::ops::RangeInclusive<u8> = 6..=24;

/// Which renderer draws the wallpaper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RendererMode {
    /// Try GPU rendering, falling back to CPU on failure.
    #[default]
    Auto,
    /// Require a working GPU renderer.
    Gpu,
    /// Use the CPU without opening a GPU device.
    Cpu,
}

impl FromStr for RendererMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(RendererMode::Auto),
            "gpu" => Ok(RendererMode::Gpu),
            "cpu" => Ok(RendererMode::Cpu),
            _ => Err(format!(
                "unknown renderer \"{s}\" (expected auto, gpu or cpu)"
            )),
        }
    }
}

impl fmt::Display for RendererMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RendererMode::Auto => "auto",
            RendererMode::Gpu => "gpu",
            RendererMode::Cpu => "cpu",
        })
    }
}

/// Which GPU draws when a renderer uses one, independently of
/// [`RendererMode`], which says whether one may be used (ADR 0032).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GpuPreference {
    /// Any GPU that works, low-power ones first.
    #[default]
    Auto,
    /// Never a discrete GPU while the computer has an integrated one.
    PowerSaving,
    /// Never an integrated GPU while the computer has a discrete one.
    HighPerformance,
    /// Only the GPU with this name.
    Named(String),
}

impl FromStr for GpuPreference {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "" => Err("`gpu` is empty (expected auto, power-saving, \
                       high-performance or the name of a GPU)"
                .into()),
            "auto" => Ok(GpuPreference::Auto),
            "power-saving" => Ok(GpuPreference::PowerSaving),
            "high-performance" => Ok(GpuPreference::HighPerformance),
            name => Ok(GpuPreference::Named(name.to_owned())),
        }
    }
}

impl fmt::Display for GpuPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            GpuPreference::Auto => "auto",
            GpuPreference::PowerSaving => "power-saving",
            GpuPreference::HighPerformance => "high-performance",
            GpuPreference::Named(name) => name,
        })
    }
}

/// How the wallpaper reacts to the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseMode {
    /// React while the cursor is over the bare desktop.
    #[default]
    Desktop,
    /// Also react while the cursor is over windows, where the platform
    /// allows it (Hyprland). Elsewhere this behaves like `Desktop`.
    Everywhere,
    /// Ignore the mouse; clicks pass through to desktop widgets below.
    Off,
}

impl FromStr for MouseMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "desktop" => Ok(MouseMode::Desktop),
            "everywhere" => Ok(MouseMode::Everywhere),
            "off" => Ok(MouseMode::Off),
            _ => Err(format!(
                "unknown mouse mode \"{s}\" (expected desktop, everywhere or off)"
            )),
        }
    }
}

impl fmt::Display for MouseMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MouseMode::Desktop => "desktop",
            MouseMode::Everywhere => "everywhere",
            MouseMode::Off => "off",
        })
    }
}

/// A color the user can leave to the wallpaper or fix to one value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorChoice {
    /// Keep the wallpaper's own colors.
    #[default]
    Wallpaper,
    /// Use this color instead.
    Fixed(Rgb),
}

impl fmt::Display for ColorChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ColorChoice::Wallpaper => f.write_str("wallpaper"),
            ColorChoice::Fixed(c) => write!(f, "{c}"),
        }
    }
}

/// Settings that apply to every screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Playback {
    /// Stop drawing a screen while a fullscreen app covers it.
    pub pause_behind_fullscreen: bool,
    /// Drop to [`BATTERY_FPS`] while running on battery.
    pub save_battery: bool,
    /// No screen draws faster than this.
    pub fps_cap: u32,
}

impl Default for Playback {
    fn default() -> Self {
        Playback {
            pause_behind_fullscreen: true,
            save_battery: true,
            fps_cap: DEFAULT_FPS_CAP,
        }
    }
}

/// What one screen shows, and how.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenConfig {
    /// A built-in wallpaper's name (`ouranos`) or a path to an `.asc` file.
    pub wallpaper: String,
    pub fit: Fit,
    /// Font size in pixels (script wallpapers only).
    pub character_size: u8,
    /// Playback speed; `None` uses the wallpaper's own.
    pub fps: Option<f32>,
    /// Character color: the wallpaper's, or one color for every character.
    pub color: ColorChoice,
    pub background: ColorChoice,
    pub effects: Effects,
    /// This screen's renderer; `None` uses the top-level `renderer`.
    pub renderer: Option<RendererMode>,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        ScreenConfig {
            wallpaper: DEFAULT_WALLPAPER.into(),
            fit: Fit::Fill,
            character_size: DEFAULT_CHARACTER_SIZE,
            fps: None,
            color: ColorChoice::Wallpaper,
            background: ColorChoice::Wallpaper,
            effects: Effects::default(),
            renderer: None,
        }
    }
}

/// Per-screen settings that differ from `[screens.default]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScreenOverride {
    pub wallpaper: Option<String>,
    pub fit: Option<Fit>,
    pub character_size: Option<u8>,
    pub fps: Option<f32>,
    pub color: Option<ColorChoice>,
    pub background: Option<ColorChoice>,
    pub effects: Option<Effects>,
    pub renderer: Option<RendererMode>,
}

/// Both switches must agree before a script can receive keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardConfig {
    pub enabled: bool,
    /// Exact `wallpaper` settings; never names taken from an untrusted header.
    pub allow: Vec<String>,
}

impl KeyboardConfig {
    pub fn allows(&self, wallpaper: &str) -> bool {
        self.enabled && self.allow.iter().any(|entry| entry == wallpaper)
    }
}

/// `[system]`: how asciimural fits into the desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemConfig {
    /// Show a tray icon with playback, open and quit actions where supported.
    pub tray: bool,
}

impl Default for SystemConfig {
    fn default() -> Self {
        SystemConfig { tray: true }
    }
}

/// Everything in `config.toml`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub renderer: RendererMode,
    /// The GPU for every screen whose renderer uses one.
    pub gpu: GpuPreference,
    pub playback: Playback,
    pub mouse: MouseMode,
    pub keyboard: KeyboardConfig,
    pub system: SystemConfig,
    /// `[screens.default]`: what every screen shows unless overridden.
    pub default_screen: ScreenConfig,
    /// `[screens."NAME"]`, keyed by the output's connector name (`DP-1`).
    pub screens: Vec<(String, ScreenOverride)>,
    /// `[params."WALLPAPER"]`: a shader's params the user changed, keyed by
    /// the exact `wallpaper` setting. Checked against the wallpaper's
    /// `[params]` when it loads ([`crate::asc::resolve_values`]).
    pub params: Vec<(String, Table)>,
}

/// A parsed config and anything in it that was ignored.
#[derive(Clone, Debug)]
pub struct ParsedConfig {
    pub config: Config,
    pub warnings: Vec<Problem>,
}

impl Config {
    /// The file written for a new user. It parses to [`Config::default`].
    pub const STARTER: &'static str = include_str!("config-starter.toml");

    /// Parses `config.toml`. Unknown keys are warnings, so a newer file still
    /// loads; bad values are errors.
    pub fn parse(text: &str) -> Result<ParsedConfig, Problem> {
        let mut table: Table = text.parse().map_err(|e: toml::de::Error| {
            let line = e.span().map_or(1, |s| line_of(text, s.start));
            Problem::at(line, e.message().trim().to_string())
        })?;
        let lines = key_lines(text);
        let mut p = Parser {
            lines: &lines,
            warnings: Vec::new(),
        };
        let mut config = Config::default();

        if let Some(v) = table.remove("renderer") {
            config.renderer = p
                .string("renderer", v)?
                .parse()
                .map_err(|e| p.err("renderer", e))?;
        }

        if let Some(v) = table.remove("gpu") {
            let s = p.string("gpu", v)?;
            config.gpu = s.parse().map_err(|e| p.err("gpu", e))?;
        }

        if let Some(v) = table.remove("playback") {
            let mut t = p.table("playback", v)?;
            let pb = &mut config.playback;
            if let Some(v) = t.remove("pause_behind_fullscreen") {
                pb.pause_behind_fullscreen = p.bool("playback.pause_behind_fullscreen", v)?;
            }
            if let Some(v) = t.remove("save_battery") {
                pb.save_battery = p.bool("playback.save_battery", v)?;
            }
            if let Some(v) = t.remove("fps_cap") {
                let path = "playback.fps_cap";
                let n = match v {
                    Value::Integer(n) if n >= 1 && n <= MAX_FPS as i64 => n as u32,
                    _ => {
                        return Err(p.err(
                            path,
                            format!("`fps_cap` must be a whole number from 1 to {MAX_FPS}"),
                        ));
                    }
                };
                pb.fps_cap = n;
            }
            p.unknown("playback", t);
        }

        if let Some(v) = table.remove("mouse") {
            let mut t = p.table("mouse", v)?;
            if let Some(v) = t.remove("mode") {
                let s = p.string("mouse.mode", v)?;
                config.mouse = s.parse().map_err(|e| p.err("mouse.mode", e))?;
            }
            p.unknown("mouse", t);
        }

        if let Some(v) = table.remove("keyboard") {
            let mut t = p.table("keyboard", v)?;
            if let Some(v) = t.remove("enabled") {
                config.keyboard.enabled = p.bool("keyboard.enabled", v)?;
            }
            if let Some(v) = t.remove("allow") {
                let bad = || {
                    p.err(
                        "keyboard.allow",
                        "`keyboard.allow` must be a list of wallpaper names or paths",
                    )
                };
                let Value::Array(entries) = v else {
                    return Err(bad());
                };
                for entry in &entries {
                    let spec = entry
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(bad)?;
                    config.keyboard.allow.push(spec.to_owned());
                }
            }
            p.unknown("keyboard", t);
        }

        if let Some(v) = table.remove("system") {
            let mut t = p.table("system", v)?;
            if let Some(v) = t.remove("tray") {
                config.system.tray = p.bool("system.tray", v)?;
            }
            p.unknown("system", t);
        }

        if let Some(v) = table.remove("screens") {
            let mut t = p.table("screens", v)?;
            if let Some(v) = t.remove("default") {
                let o = p.screen("screens.default", v)?;
                config.default_screen = config.default_screen.with(&o);
            }
            for (name, v) in t {
                let path = format!("screens.{name}");
                let o = p.screen(&path, v)?;
                config.screens.push((name, o));
            }
        }

        if let Some(v) = table.remove("params") {
            let t = p.table("params", v)?;
            for (wallpaper, v) in t {
                let path = format!("params.{wallpaper}");
                let values = p.table(&path, v)?;
                config.params.push((wallpaper, values));
            }
        }

        p.unknown("", table);
        p.warnings.sort_by_key(|w| w.line);
        Ok(ParsedConfig {
            config,
            warnings: p.warnings,
        })
    }

    /// The settings for the screen with connector name `name`.
    pub fn screen(&self, name: &str) -> ScreenConfig {
        match self.screens.iter().find(|(n, _)| n == name) {
            Some((_, o)) => self.default_screen.with(o),
            None => self.default_screen.clone(),
        }
    }

    /// The renderer for the screen with connector name `name`.
    pub fn renderer_for(&self, name: &str) -> RendererMode {
        self.screen(name).renderer.unwrap_or(self.renderer)
    }

    /// The user's param values for the wallpaper setting `wallpaper`.
    pub fn params_for(&self, wallpaper: &str) -> Option<&Table> {
        self.params
            .iter()
            .find(|(w, _)| w == wallpaper)
            .map(|(_, t)| t)
    }

    /// The frame rate limit right now.
    pub fn fps_limit(&self, on_battery: bool) -> u32 {
        if on_battery && self.playback.save_battery {
            self.playback.fps_cap.min(BATTERY_FPS)
        } else {
            self.playback.fps_cap
        }
    }
}

impl ScreenConfig {
    /// These settings with `o` applied on top.
    pub fn with(&self, o: &ScreenOverride) -> ScreenConfig {
        ScreenConfig {
            wallpaper: o
                .wallpaper
                .clone()
                .unwrap_or_else(|| self.wallpaper.clone()),
            fit: o.fit.unwrap_or(self.fit),
            character_size: o.character_size.unwrap_or(self.character_size),
            fps: o.fps.or(self.fps),
            color: o.color.unwrap_or(self.color),
            background: o.background.unwrap_or(self.background),
            effects: o.effects.unwrap_or(self.effects),
            renderer: o.renderer.or(self.renderer),
        }
    }
}

/// The 1-based line of byte offset `at`.
fn line_of(text: &str, at: usize) -> usize {
    text[..at.min(text.len())].matches('\n').count() + 1
}

/// The line of every key, by dotted path (`playback.fps_cap`).
fn key_lines(text: &str) -> HashMap<String, usize> {
    fn walk(text: &str, table: &DeTable<'_>, prefix: &str, out: &mut HashMap<String, usize>) {
        for (k, v) in table.iter() {
            let path = if prefix.is_empty() {
                k.get_ref().to_string()
            } else {
                format!("{prefix}.{}", k.get_ref())
            };
            out.insert(path.clone(), line_of(text, k.span().start));
            if let DeValue::Table(t) = v.get_ref() {
                walk(text, t, &path, out);
            }
        }
    }
    let mut out = HashMap::new();
    if let Ok(t) = DeTable::parse(text) {
        walk(text, t.get_ref(), "", &mut out);
    }
    out
}

struct Parser<'a> {
    lines: &'a HashMap<String, usize>,
    warnings: Vec<Problem>,
}

impl Parser<'_> {
    fn err(&self, path: &str, msg: impl Into<String>) -> Problem {
        match self.lines.get(path) {
            Some(&l) => Problem::at(l, msg),
            None => Problem::general(msg),
        }
    }

    fn table(&self, path: &str, v: Value) -> Result<Table, Problem> {
        match v {
            Value::Table(t) => Ok(t),
            _ => Err(self.err(path, format!("`{path}` must be a table"))),
        }
    }

    fn bool(&self, path: &str, v: Value) -> Result<bool, Problem> {
        v.as_bool()
            .ok_or_else(|| self.err(path, format!("`{path}` must be true or false")))
    }

    fn string(&self, path: &str, v: Value) -> Result<String, Problem> {
        match v {
            Value::String(s) => Ok(s),
            _ => Err(self.err(path, format!("`{path}` must be a string"))),
        }
    }

    fn color(&self, path: &str, v: Value) -> Result<ColorChoice, Problem> {
        let s = self.string(path, v)?;
        if s == "wallpaper" {
            return Ok(ColorChoice::Wallpaper);
        }
        Rgb::from_hex(&s).map(ColorChoice::Fixed).ok_or_else(|| {
            self.err(
                path,
                format!("`{path}` must be \"wallpaper\" or a color like \"#ededed\""),
            )
        })
    }

    fn screen(&mut self, path: &str, v: Value) -> Result<ScreenOverride, Problem> {
        let mut t = self.table(path, v)?;
        let mut o = ScreenOverride::default();
        let key = |k: &str| format!("{path}.{k}");
        if let Some(v) = t.remove("wallpaper") {
            let s = self.string(&key("wallpaper"), v)?;
            if s.trim().is_empty() {
                return Err(self.err(&key("wallpaper"), "`wallpaper` must not be empty"));
            }
            o.wallpaper = Some(s);
        }
        if let Some(v) = t.remove("fit") {
            let s = self.string(&key("fit"), v)?;
            o.fit = Some(s.parse().map_err(|e: String| self.err(&key("fit"), e))?);
        }
        if let Some(v) = t.remove("character_size") {
            o.character_size = Some(
                v.as_integer()
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|n| CHARACTER_SIZES.contains(n))
                    .ok_or_else(|| {
                        self.err(
                            &key("character_size"),
                            "`character_size` must be a whole number from 6 to 24",
                        )
                    })?,
            );
        }
        if let Some(v) = t.remove("fps") {
            let f = match v {
                Value::Integer(i) => i as f64,
                Value::Float(f) => f,
                _ => return Err(self.err(&key("fps"), "`fps` must be a number")),
            };
            if !(f > 0.0 && f <= MAX_FPS as f64) {
                return Err(self.err(
                    &key("fps"),
                    format!("`fps` must be greater than 0 and at most {MAX_FPS}"),
                ));
            }
            o.fps = Some(f as f32);
        }
        if let Some(v) = t.remove("color") {
            o.color = Some(self.color(&key("color"), v)?);
        }
        if let Some(v) = t.remove("background") {
            o.background = Some(self.color(&key("background"), v)?);
        }
        if let Some(v) = t.remove("effects") {
            let bad = || {
                self.err(
                    &key("effects"),
                    "`effects` must be a list such as [\"glow\", \"ripple\"]",
                )
            };
            let Value::Array(items) = v else {
                return Err(bad());
            };
            let mut names = Vec::new();
            for item in items {
                names.push(item.as_str().ok_or_else(bad)?.to_string());
            }
            o.effects = Some(
                names
                    .join(",")
                    .parse()
                    .map_err(|e: String| self.err(&key("effects"), e))?,
            );
        }
        if let Some(v) = t.remove("renderer") {
            let s = self.string(&key("renderer"), v)?;
            o.renderer = Some(s.parse().map_err(|e| self.err(&key("renderer"), e))?);
        }
        self.unknown(path, t);
        Ok(o)
    }

    /// Warns about every key left in `t`.
    fn unknown(&mut self, prefix: &str, t: Table) {
        for k in t.keys() {
            let path = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            let msg = format!("unknown setting `{path}` is ignored");
            let w = self.err(&path, msg);
            self.warnings.push(w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Config {
        let p = Config::parse(text).unwrap();
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        p.config
    }

    #[test]
    fn script_size_and_keyboard_settings() {
        let c = Config::parse(
            "[screens.default]\ncharacter_size = 8\n[screens.\"DP-1\"]\ncharacter_size = 24\n[keyboard]\nenabled = true\nallow = ['~/demo.asc']\n"
        ).unwrap().config;
        assert_eq!(c.screen("DP-1").character_size, 24);
        assert_eq!(c.screen("DP-2").character_size, 8);
        assert!(c.keyboard.allows("~/demo.asc"));
        assert!(!c.keyboard.allows("demo.asc"));

        let c = Config::parse("[keyboard]\nallow = ['demo.asc']\n")
            .unwrap()
            .config;
        assert!(!c.keyboard.allows("demo.asc"));
        for invalid in ["5", "25", "12.5"] {
            let text = format!("[screens.default]\ncharacter_size = {invalid}");
            let err = Config::parse(&text).unwrap_err();
            assert_eq!(err.line, Some(2));
        }
    }

    #[test]
    fn starter_file_is_the_default() {
        assert_eq!(parse(Config::STARTER), Config::default());
    }

    #[test]
    fn tray_can_be_turned_off() {
        assert!(!parse("[system]\ntray = false\n").system.tray);
        let error = Config::parse("[system]\ntray = 1\n").unwrap_err();
        assert_eq!(error.line, Some(2));
    }

    #[test]
    fn empty_file_is_the_default() {
        assert_eq!(parse(""), Config::default());
    }

    #[test]
    fn the_gpu_preference_is_independent_of_the_renderer() {
        for (text, gpu) in [
            ("", GpuPreference::Auto),
            ("gpu = 'auto'", GpuPreference::Auto),
            ("gpu = 'power-saving'", GpuPreference::PowerSaving),
            ("gpu = 'high-performance'", GpuPreference::HighPerformance),
            (
                "gpu = ' Radeon RX 6600 '",
                GpuPreference::Named("Radeon RX 6600".into()),
            ),
        ] {
            for renderer in ["auto", "gpu", "cpu"] {
                let c = parse(&format!("renderer = '{renderer}'\n{text}"));
                assert_eq!(c.gpu, gpu);
                assert_eq!(c.renderer.to_string(), renderer);
            }
            // What the app writes means the same when it is read back.
            assert_eq!(gpu.to_string().parse(), Ok(gpu));
        }
        for setting in ["''", "'  '", "true", "1"] {
            let error = Config::parse(&format!("\ngpu = {setting}")).unwrap_err();
            assert_eq!(error.line, Some(2));
            assert!(error.to_string().contains("gpu"), "{error}");
        }
    }

    #[test]
    fn renderer_modes_are_validated() {
        for (setting, mode) in [
            ("auto", RendererMode::Auto),
            ("gpu", RendererMode::Gpu),
            ("cpu", RendererMode::Cpu),
        ] {
            assert_eq!(parse(&format!("renderer = '{setting}'")).renderer, mode);
        }
        for setting in ["'vulkan'", "true"] {
            let error = Config::parse(&format!("\nrenderer = {setting}")).unwrap_err();
            assert_eq!(error.line, Some(2));
            assert!(error.to_string().contains("renderer"));
        }
    }

    #[test]
    fn full_file() {
        let c = parse(
            r##"
[playback]
pause_behind_fullscreen = false
save_battery = false
fps_cap = 144

[mouse]
mode = "everywhere"

[screens.default]
wallpaper = "moon"
fit = "fit"
effects = ["lens"]

[screens."DP-1"]
wallpaper = "/home/me/art/cat.asc"
fps = 24
color = "#ededed"
background = "#0b0d14"
effects = []
"##,
        );
        assert_eq!(
            c.playback,
            Playback {
                pause_behind_fullscreen: false,
                save_battery: false,
                fps_cap: 144
            }
        );
        assert_eq!(c.mouse, MouseMode::Everywhere);
        let other = c.screen("HDMI-A-1");
        assert_eq!(other.wallpaper, "moon");
        assert_eq!(other.fit, Fit::Fit);
        assert_eq!(other.effects, "lens".parse().unwrap());
        let dp1 = c.screen("DP-1");
        assert_eq!(dp1.wallpaper, "/home/me/art/cat.asc");
        assert_eq!(dp1.fit, Fit::Fit);
        assert_eq!(dp1.fps, Some(24.0));
        assert_eq!(dp1.color, ColorChoice::Fixed(Rgb::new(0xed, 0xed, 0xed)));
        assert_eq!(
            dp1.background,
            ColorChoice::Fixed(Rgb::new(0x0b, 0x0d, 0x14))
        );
        assert_eq!(dp1.effects, Effects::NONE);
    }

    #[test]
    fn errors_name_the_line() {
        let e = Config::parse("[playback]\nsave_battery = true\nfps_cap = 0\n").unwrap_err();
        assert_eq!(e.line, Some(3), "{e}");
        assert!(e.to_string().contains("fps_cap"), "{e}");

        let e = Config::parse("[mouse]\nmode = \"sometimes\"\n").unwrap_err();
        assert_eq!(e.line, Some(2), "{e}");

        let e = Config::parse("[screens.\"DP-1\"]\n\ncolor = \"red\"\n").unwrap_err();
        assert_eq!(e.line, Some(3), "{e}");

        let e = Config::parse("[playback\n").unwrap_err();
        assert_eq!(e.line, Some(1), "{e}");
    }

    #[test]
    fn unknown_keys_warn() {
        let p = Config::parse("future = 1\n[playback]\nturbo = true\n").unwrap();
        assert_eq!(p.config, Config::default());
        let lines: Vec<_> = p.warnings.iter().map(|w| w.line).collect();
        assert_eq!(lines, [Some(1), Some(3)]);
    }

    #[test]
    fn per_screen_renderer_and_params() {
        let c = parse(
            "renderer = 'gpu'\n[screens.\"DP-1\"]\nrenderer = 'cpu'\n[params.\"~/rain.asc\"]\ndensity = 0.5\ntint = '#ffffff'\n",
        );
        assert_eq!(c.renderer_for("DP-1"), RendererMode::Cpu);
        assert_eq!(c.renderer_for("DP-2"), RendererMode::Gpu);
        let p = c.params_for("~/rain.asc").unwrap();
        assert_eq!(p.get("density").and_then(Value::as_float), Some(0.5));
        assert!(c.params_for("rain.asc").is_none());
        let e = Config::parse("[screens.default]\nrenderer = 'fast'\n").unwrap_err();
        assert_eq!(e.line, Some(2));
        let e = Config::parse("[params]\nx = 1\n").unwrap_err();
        assert_eq!(e.line, Some(2));
    }

    #[test]
    fn battery_limit() {
        let mut c = Config::default();
        assert_eq!(c.fps_limit(false), 60);
        assert_eq!(c.fps_limit(true), BATTERY_FPS);
        c.playback.save_battery = false;
        assert_eq!(c.fps_limit(true), 60);
        c.playback.fps_cap = 5;
        c.playback.save_battery = true;
        assert_eq!(c.fps_limit(true), 5);
    }
}
