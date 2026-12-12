//! The `.asc` wallpaper format, as specified in `docs/asc-format.md`.
//!
//! [`Wallpaper::parse`] reads a file, [`Wallpaper::to_asc`] writes one in
//! canonical form.

mod params;
mod read;
mod write;

pub use params::{
    MAX_LABEL, MAX_NAME, MAX_OPTIONS, MAX_PARAMS, MAX_RAMP_CHARS, MAX_RAMPS, Param, ParamKind,
    ParamValue, Ramp, check_name, resolve_values,
};

use std::fmt;

use crate::{Grid, Rgb};

/// Default foreground color when the header has no `fg`.
pub const DEFAULT_FG: Rgb = Rgb::new(0xd8, 0xd8, 0xd8);
/// Default background color when the header has no `bg`.
pub const DEFAULT_BG: Rgb = Rgb::new(0, 0, 0);
/// Default frames per second for `frames` wallpapers.
pub const DEFAULT_FRAMES_FPS: f32 = 10.0;
/// Default frames per second for `script` wallpapers.
pub const DEFAULT_SCRIPT_FPS: f32 = 30.0;
/// Default frames per second for `shader` wallpapers.
pub const DEFAULT_SHADER_FPS: f32 = 30.0;
/// Highest allowed `fps`.
pub const MAX_FPS: f32 = 240.0;
/// Largest width or height of a frame, in cells.
pub const MAX_CELLS: usize = 4096;
/// Most frames in a `frames` wallpaper.
pub const MAX_FRAMES: usize = 10_000;
/// Most palette entries.
pub const MAX_PALETTE: usize = 4096;
/// Largest WebAssembly module, in bytes.
pub const MAX_WASM_BYTES: usize = 16 * 1024 * 1024;
/// Largest `.asc` file, in bytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
/// The script host API version this build understands.
pub const SCRIPT_ABI: u32 = 1;
/// The shader API version this build understands (`docs/shader-api.md`).
pub const SHADER_ABI: u32 = 1;
/// Largest WGSL source of a shader wallpaper, in bytes.
pub const MAX_WGSL_BYTES: usize = 256 * 1024;

/// The four kinds of wallpaper.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Static,
    Frames,
    Script,
    Shader,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Static => "static",
            Kind::Frames => "frames",
            Kind::Script => "script",
            Kind::Shader => "shader",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Input a wallpaper asks for in its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    Mouse,
    Keyboard,
}

impl Input {
    pub fn as_str(self) -> &'static str {
        match self {
            Input::Mouse => "mouse",
            Input::Keyboard => "keyboard",
        }
    }
}

/// The header fields, except `kind` (see [`Wallpaper::kind`]) and `size`
/// (the frames carry their size).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Meta {
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub accent: Option<Rgb>,
    /// `None` means the default for the kind. Always `None` for `static`.
    pub fps: Option<f32>,
    pub input: Vec<Input>,
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    /// Palette keys read from the file. The writer reuses them for the
    /// colors it needs and picks new keys for other colors.
    pub palette: Vec<(char, Rgb)>,
}

impl Meta {
    /// A header with just a name.
    pub fn named(name: impl Into<String>) -> Meta {
        Meta {
            name: name.into(),
            ..Meta::default()
        }
    }

    /// The default foreground color.
    pub fn fg(&self) -> Rgb {
        self.fg.unwrap_or(DEFAULT_FG)
    }

    /// The default background color.
    pub fn bg(&self) -> Rgb {
        self.bg.unwrap_or(DEFAULT_BG)
    }
}

/// One source file carried by a script wallpaper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// Relative path with `/` separators.
    pub path: String,
    /// The text; every line ends with a newline.
    pub text: String,
}

/// A compiled script and, optionally, its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub abi: u32,
    pub wasm: Vec<u8>,
    pub sources: Vec<SourceFile>,
}

/// A WGSL function that computes each cell, with what the header adds for
/// it (`docs/shader-api.md`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Shader {
    pub abi: u32,
    /// The author's WGSL; every line ends with a newline.
    pub source: String,
    /// Keep four numbers per cell between frames.
    pub memory: bool,
    /// Named character ramps, in header order.
    pub ramps: Vec<Ramp>,
    /// Settings the user can change, in header order.
    pub params: Vec<Param>,
    /// The file line of the source's first line, for error messages; 0
    /// when the shader was not read from a file.
    pub first_line: usize,
}

impl Shader {
    /// Every character the shader can draw besides printable ASCII: the
    /// non-ASCII characters of its ramps, sorted, without duplicates.
    pub fn extra_chars(&self) -> Vec<char> {
        let mut chars: Vec<char> = self
            .ramps
            .iter()
            .flat_map(|r| r.chars.chars())
            .filter(|c| !(' '..='~').contains(c))
            .collect();
        chars.sort_unstable();
        chars.dedup();
        chars
    }

    /// The param called `name`.
    pub fn param(&self, name: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.name == name)
    }
}

/// What a wallpaper draws.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// One picture.
    Static(Grid),
    /// Pictures played in a loop. All have the same size; there is at least one.
    Frames(Vec<Grid>),
    /// A program that draws every frame.
    Script(Script),
    /// A function computed for every cell of every frame.
    Shader(Shader),
}

/// A wallpaper: header plus content.
#[derive(Clone, Debug, PartialEq)]
pub struct Wallpaper {
    pub meta: Meta,
    pub content: Content,
}

/// A problem in an `.asc` file: an error, or a warning that didn't stop it
/// from loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// 1-based line number, when the problem has one.
    pub line: Option<usize>,
    pub message: String,
}

impl Problem {
    pub(crate) fn at(line: usize, message: impl Into<String>) -> Problem {
        Problem {
            line: Some(line),
            message: message.into(),
        }
    }

    pub(crate) fn general(message: impl Into<String>) -> Problem {
        Problem {
            line: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Problem {}

/// A successfully read file and the warnings found while reading it.
#[derive(Clone, Debug)]
pub struct Parsed {
    pub wallpaper: Wallpaper,
    pub warnings: Vec<Problem>,
}

impl Wallpaper {
    /// Reads an `.asc` file.
    pub fn parse(text: &str) -> Result<Parsed, Problem> {
        read::parse(text)
    }

    /// Writes the wallpaper in canonical `.asc` form.
    pub fn to_asc(&self) -> Result<String, Problem> {
        write::write(self)
    }

    pub fn kind(&self) -> Kind {
        match self.content {
            Content::Static(_) => Kind::Static,
            Content::Frames(_) => Kind::Frames,
            Content::Script(_) => Kind::Script,
            Content::Shader(_) => Kind::Shader,
        }
    }

    /// The shader, for a shader wallpaper.
    pub fn shader(&self) -> Option<&Shader> {
        match &self.content {
            Content::Shader(s) => Some(s),
            _ => None,
        }
    }

    /// Frames per second, or `None` for a static wallpaper.
    pub fn fps(&self) -> Option<f32> {
        match self.kind() {
            Kind::Static => None,
            Kind::Frames => Some(self.meta.fps.unwrap_or(DEFAULT_FRAMES_FPS)),
            Kind::Script => Some(self.meta.fps.unwrap_or(DEFAULT_SCRIPT_FPS)),
            Kind::Shader => Some(self.meta.fps.unwrap_or(DEFAULT_SHADER_FPS)),
        }
    }

    /// The frames of a static or frames wallpaper; empty for scripts and
    /// shaders.
    pub fn frames(&self) -> &[Grid] {
        match &self.content {
            Content::Static(g) => std::slice::from_ref(g),
            Content::Frames(f) => f,
            Content::Script(_) | Content::Shader(_) => &[],
        }
    }

    /// Size of the art in cells (`cols`, `rows`), or `None` for scripts and
    /// shaders.
    pub fn art_size(&self) -> Option<(usize, usize)> {
        self.frames().first().map(|g| (g.cols(), g.rows()))
    }

    /// The index of the frame shown `t` seconds after the start.
    pub fn frame_index_at(&self, t: f64) -> usize {
        let n = self.frames().len();
        match self.fps() {
            Some(fps) if n > 1 => {
                let i = (t.max(0.0) * fps as f64).floor() as u64;
                (i % n as u64) as usize
            }
            _ => 0,
        }
    }

    /// The frame shown `t` seconds after the start, or `None` for scripts.
    pub fn frame_at(&self, t: f64) -> Option<&Grid> {
        self.frames().get(self.frame_index_at(t))
    }

    /// The app's accent color: the header's `accent`, else the most common
    /// foreground color of the first frame, else the default foreground.
    pub fn accent(&self) -> Rgb {
        if let Some(a) = self.meta.accent {
            return a;
        }
        let Some(first) = self.frames().first() else {
            return self.meta.fg();
        };
        let mut counts: std::collections::HashMap<Rgb, usize> = Default::default();
        for c in first.cells().iter().filter(|c| !c.is_blank()) {
            *counts.entry(c.fg).or_default() += 1;
        }
        counts
            .into_iter()
            // Most common first; ties go to the smaller color so the result
            // doesn't depend on hash order.
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|(c, _)| c)
            .unwrap_or(self.meta.fg())
    }
}

/// Checks that `c` can be a cell: one column wide and not a control
/// character.
pub fn check_cell_char(c: char) -> Result<(), String> {
    use unicode_width::UnicodeWidthChar;
    if c == ' ' {
        return Ok(());
    }
    let code = format!("U+{:04X}", c as u32);
    match c.width() {
        None => Err(format!("control character {code} is not allowed")),
        Some(1) if !c.is_control() => Ok(()),
        Some(0) => Err(format!(
            "zero-width or combining character {code} is not supported"
        )),
        Some(2) => Err(format!("wide character '{c}' ({code}) is not supported")),
        _ => Err(format!("character {code} is not allowed")),
    }
}

/// The body marker words (section 8 of the spec).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkerWord {
    Frame,
    Fg,
    Bg,
    Wasm,
    Source,
    Wgsl,
}

/// If `line` (without its trailing spaces and tabs) is some number of `@`
/// followed by a marker word, returns the number of `@`, the word and the
/// argument (the path for `source`).
pub(crate) fn marker_shape(line: &str) -> Option<(usize, MarkerWord, &str)> {
    let t = line.trim_end_matches([' ', '\t']);
    let rest = t.trim_start_matches('@');
    let ats = t.len() - rest.len();
    if ats == 0 {
        return None;
    }
    let (word, arg) = match rest {
        "frame" => (MarkerWord::Frame, ""),
        "fg" => (MarkerWord::Fg, ""),
        "bg" => (MarkerWord::Bg, ""),
        "wasm" => (MarkerWord::Wasm, ""),
        "source" => (MarkerWord::Source, ""),
        "wgsl" => (MarkerWord::Wgsl, ""),
        _ => (MarkerWord::Source, rest.strip_prefix("source ")?.trim()),
    };
    Some((ats, word, arg))
}

#[cfg(test)]
mod tests;
