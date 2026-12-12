//! The `.asc` writer. It produces the canonical form from section 10 of the
//! spec, and only files the reader accepts.

use std::collections::HashMap;
use std::fmt::Write as _;

use base64::Engine;

use super::*;
use crate::{Grid, Rgb};

pub(super) fn write(wp: &Wallpaper) -> Result<String, Problem> {
    let meta = &wp.meta;
    let kind = wp.kind();
    validate(wp)?;

    let mut out = String::from("asciimural 1\n");
    let _ = writeln!(out, "kind = \"{kind}\"");
    let _ = writeln!(out, "name = {}", toml_string(&meta.name));
    if let Some(a) = &meta.author {
        let _ = writeln!(out, "author = {}", toml_string(a));
    }
    if let Some(d) = &meta.description {
        let _ = writeln!(out, "description = {}", toml_string(d));
    }
    if let Some(a) = meta.accent {
        let _ = writeln!(out, "accent = \"{a}\"");
    }
    if let (Some(fps), false) = (meta.fps, kind == Kind::Static) {
        let _ = writeln!(out, "fps = {}", number(fps));
    }
    if !meta.input.is_empty() {
        let list: Vec<String> = meta
            .input
            .iter()
            .map(|i| format!("\"{}\"", i.as_str()))
            .collect();
        let _ = writeln!(out, "input = [{}]", list.join(", "));
    }
    if let Some(c) = meta.fg {
        let _ = writeln!(out, "fg = \"{c}\"");
    }
    if let Some(c) = meta.bg {
        let _ = writeln!(out, "bg = \"{c}\"");
    }
    if let Some((cols, rows)) = wp.art_size() {
        let _ = writeln!(out, "size = [{cols}, {rows}]");
    }
    if let Content::Script(s) = &wp.content {
        let _ = writeln!(out, "abi = {}", s.abi);
    }
    if let Content::Shader(s) = &wp.content {
        let _ = writeln!(out, "abi = {}", s.abi);
        if !s.ramps.is_empty() {
            let _ = writeln!(out, "ramps = {}", params::ramps_to_toml(&s.ramps));
        }
        if s.memory {
            out.push_str("memory = true\n");
        }
    }

    let palette = Palette::build(wp)?;
    if !palette.entries.is_empty() {
        out.push_str("\n[palette]\n");
        for (key, color) in &palette.entries {
            let _ = writeln!(out, "{} = \"{color}\"", toml_key(*key));
        }
    }
    if let Content::Shader(s) = &wp.content
        && !s.params.is_empty()
    {
        out.push_str("\n[params]\n");
        for p in &s.params {
            out.push_str(&p.to_toml_line());
            out.push('\n');
        }
    }
    out.push_str("---\n");

    match &wp.content {
        Content::Static(g) => write_frame(&mut out, g, meta, &palette),
        Content::Frames(frames) => {
            for g in frames {
                out.push_str("@frame\n");
                write_frame(&mut out, g, meta, &palette);
            }
        }
        Content::Script(s) => {
            out.push_str("@wasm\n");
            let b64 = base64::engine::general_purpose::STANDARD.encode(&s.wasm);
            for chunk in b64.as_bytes().chunks(76) {
                out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
                out.push('\n');
            }
            for src in &s.sources {
                let _ = writeln!(out, "@source {}", src.path);
                for line in src.text.lines() {
                    push_line(&mut out, line);
                }
            }
        }
        Content::Shader(s) => {
            out.push_str("@wgsl\n");
            for line in s.source.lines() {
                push_line(&mut out, line);
            }
        }
    }
    Ok(out)
}

/// Refuses wallpapers the reader would reject.
fn validate(wp: &Wallpaper) -> Result<(), Problem> {
    let meta = &wp.meta;
    let n = meta.name.chars().count();
    if meta.name.trim().is_empty() || n > 64 {
        return Err(Problem::general("`name` must be 1 to 64 characters"));
    }
    if let Some(fps) = meta.fps
        && !(fps > 0.0 && fps <= MAX_FPS)
    {
        return Err(Problem::general(format!(
            "`fps` must be greater than 0 and at most {MAX_FPS}"
        )));
    }
    if wp.kind() != Kind::Script && meta.input.contains(&Input::Keyboard) {
        return Err(Problem::general(
            "only script wallpapers can use keyboard input",
        ));
    }
    match &wp.content {
        Content::Static(_) => {}
        Content::Frames(f) if f.is_empty() => {
            return Err(Problem::general(
                "a frames wallpaper needs at least one frame",
            ));
        }
        Content::Frames(f) if f.len() > MAX_FRAMES => {
            return Err(Problem::general(format!("more than {MAX_FRAMES} frames")));
        }
        Content::Frames(_) => {}
        Content::Script(s) => {
            if s.abi != SCRIPT_ABI {
                return Err(Problem::general(format!(
                    "script abi {} is not supported (this build runs abi {SCRIPT_ABI})",
                    s.abi
                )));
            }
            if !s.wasm.starts_with(b"\0asm") {
                return Err(Problem::general("the script is not a WebAssembly module"));
            }
            if s.wasm.len() > MAX_WASM_BYTES {
                return Err(Problem::general("the WebAssembly module is too large"));
            }
        }
        Content::Shader(s) => {
            if s.abi != SHADER_ABI {
                return Err(Problem::general(format!(
                    "shader abi {} is not supported (this build runs abi {SHADER_ABI})",
                    s.abi
                )));
            }
            if s.source.trim().is_empty() || s.source.len() > MAX_WGSL_BYTES {
                return Err(Problem::general(format!(
                    "the WGSL source must be 1 byte to {} KiB",
                    MAX_WGSL_BYTES / 1024
                )));
            }
            if s.ramps.len() > MAX_RAMPS || s.params.len() > MAX_PARAMS {
                return Err(Problem::general("too many ramps or params"));
            }
            for (i, r) in s.ramps.iter().enumerate() {
                if s.ramps[..i].iter().any(|q| q.name == r.name) {
                    return Err(Problem::general(format!("ramp `{}` appears twice", r.name)));
                }
                check_name(&r.name).map_err(|e| Problem::general(format!("ramp {e}")))?;
                let n = r.chars.chars().count();
                if !(1..=MAX_RAMP_CHARS).contains(&n) {
                    return Err(Problem::general(format!(
                        "ramp `{}` must have 1 to {MAX_RAMP_CHARS} characters",
                        r.name
                    )));
                }
                for c in r.chars.chars() {
                    check_cell_char(c).map_err(Problem::general)?;
                }
            }
            for (i, p) in s.params.iter().enumerate() {
                p.validate().map_err(Problem::general)?;
                if s.params[..i].iter().any(|q| q.name == p.name) {
                    return Err(Problem::general(format!(
                        "param `{}` appears twice",
                        p.name
                    )));
                }
            }
        }
    }
    let frames = wp.frames();
    if let Some(first) = frames.first() {
        let (cols, rows) = (first.cols(), first.rows());
        if cols == 0 || rows == 0 || cols > MAX_CELLS || rows > MAX_CELLS {
            return Err(Problem::general(format!(
                "frames must be 1 to {MAX_CELLS} cells wide and tall"
            )));
        }
        for (i, g) in frames.iter().enumerate() {
            if g.cols() != cols || g.rows() != rows {
                return Err(Problem::general(format!(
                    "frame {} is {} × {}, but frame 1 is {cols} × {rows}",
                    i + 1,
                    g.cols(),
                    g.rows()
                )));
            }
            for c in g.cells() {
                check_cell_char(c.ch)
                    .map_err(|m| Problem::general(format!("frame {}: {m}", i + 1)))?;
            }
        }
    }
    Ok(())
}

/// The colors a wallpaper needs, with their keys.
struct Palette {
    /// Sorted by key.
    entries: Vec<(char, Rgb)>,
    by_color: HashMap<Rgb, char>,
}

impl Palette {
    fn build(wp: &Wallpaper) -> Result<Palette, Problem> {
        let (fg, bg) = (wp.meta.fg(), wp.meta.bg());
        // Colors in order of first appearance.
        let mut used: Vec<Rgb> = Vec::new();
        let mut seen: std::collections::HashSet<Rgb> = Default::default();
        for g in wp.frames() {
            for c in g.cells() {
                if !c.is_blank() && c.fg != fg && seen.insert(c.fg) {
                    used.push(c.fg);
                }
                if c.bg != bg && seen.insert(c.bg) {
                    used.push(c.bg);
                }
            }
        }
        if used.len() > MAX_PALETTE {
            return Err(Problem::general(format!(
                "the wallpaper uses {} colors; the most an .asc file can hold is {MAX_PALETTE}",
                used.len()
            )));
        }

        let mut preferred: HashMap<Rgb, char> = HashMap::new();
        for &(k, c) in &wp.meta.palette {
            preferred.entry(c).or_insert(k);
        }
        let mut by_color: HashMap<Rgb, char> = HashMap::new();
        let mut taken: std::collections::HashSet<char> = Default::default();
        for c in &used {
            if let Some(&k) = preferred.get(c)
                && check_key(k)
            {
                by_color.insert(*c, k);
                taken.insert(k);
            }
        }
        let mut fresh = key_candidates().filter(|k| !taken.contains(k));
        for c in &used {
            if !by_color.contains_key(c) {
                let k = fresh
                    .next()
                    .ok_or_else(|| Problem::general("ran out of palette keys"))?;
                by_color.insert(*c, k);
            }
        }
        let mut entries: Vec<(char, Rgb)> = by_color.iter().map(|(c, k)| (*k, *c)).collect();
        entries.sort();
        Ok(Palette { entries, by_color })
    }
}

fn check_key(k: char) -> bool {
    k != ' ' && k != '.' && check_cell_char(k).is_ok()
}

/// Keys handed out to new colors: ASCII letters and digits, some
/// punctuation, then more letters from Unicode.
fn key_candidates() -> impl Iterator<Item = char> {
    ('a'..='z')
        .chain('A'..='Z')
        .chain('0'..='9')
        .chain("!#$%&*+-/:;<=>?@^_~".chars())
        .chain(('\u{c0}'..='\u{ffff}').filter(|c| c.is_alphanumeric() && check_key(*c)))
}

fn write_frame(out: &mut String, g: &Grid, meta: &Meta, palette: &Palette) {
    let (fg, bg) = (meta.fg(), meta.bg());
    let art: Vec<String> = (0..g.rows())
        .map(|r| g.row(r).iter().map(|c| c.ch).collect::<String>())
        .collect();
    push_rows(out, &art);

    let key = |c: Rgb| palette.by_color[&c];
    let fg_rows: Vec<String> = (0..g.rows())
        .map(|r| {
            g.row(r)
                .iter()
                .map(|c| {
                    if c.is_blank() || c.fg == fg {
                        ' '
                    } else {
                        key(c.fg)
                    }
                })
                .collect()
        })
        .collect();
    let bg_rows: Vec<String> = (0..g.rows())
        .map(|r| {
            g.row(r)
                .iter()
                .map(|c| if c.bg == bg { ' ' } else { key(c.bg) })
                .collect()
        })
        .collect();
    for (marker, rows) in [("@fg\n", fg_rows), ("@bg\n", bg_rows)] {
        if rows.iter().any(|r| !r.trim_end().is_empty()) {
            out.push_str(marker);
            push_rows(out, &rows);
        }
    }
}

/// Writes rows with trailing spaces removed and trailing empty rows dropped.
fn push_rows(out: &mut String, rows: &[String]) {
    let trimmed: Vec<&str> = rows.iter().map(|r| r.trim_end_matches(' ')).collect();
    let n = trimmed
        .iter()
        .rposition(|r| !r.is_empty())
        .map_or(0, |i| i + 1);
    for r in &trimmed[..n] {
        push_line(out, r);
    }
}

/// Writes one body line, escaping it if it would read as a marker.
fn push_line(out: &mut String, line: &str) {
    if marker_shape(line).is_some() {
        out.push('@');
    }
    out.push_str(line);
    out.push('\n');
}

pub(super) fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_key(k: char) -> String {
    if k.is_ascii_alphanumeric() || k == '_' || k == '-' {
        k.to_string()
    } else {
        toml_string(&k.to_string())
    }
}

fn number(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}
