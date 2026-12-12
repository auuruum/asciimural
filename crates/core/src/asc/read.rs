//! The `.asc` reader.

use std::collections::HashMap;

use base64::Engine;
use toml::{Table, Value};

use super::*;
use crate::{Cell, Grid, Rgb};

/// One body line with its 1-based line number in the file.
type Line<'a> = (usize, &'a str);

pub(super) fn parse(text: &str) -> Result<Parsed, Problem> {
    if text.len() > MAX_FILE_BYTES {
        return Err(Problem::general(format!(
            "the file is larger than {} MiB",
            MAX_FILE_BYTES / 1024 / 1024
        )));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    for l in &mut lines {
        *l = l.strip_suffix('\r').unwrap_or(l);
    }

    check_magic(lines.first().copied().unwrap_or(""))?;

    let end = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end_matches([' ', '\t']) == "---")
        .map(|i| i + 1)
        .ok_or_else(|| Problem::general("the header has no closing `---` line"))?;

    let header_lines = &lines[1..end];
    let mut warnings = Vec::new();
    let header = Header::parse(header_lines, &mut warnings)?;

    let body: Vec<Line> = lines[end + 1..]
        .iter()
        .enumerate()
        .map(|(i, l)| (end + 2 + i, *l))
        .collect();

    let content = match header.kind {
        Kind::Static => {
            let frame = parse_frame(&body, &header, false)?;
            Content::Static(finish_frames(vec![frame], &header)?.remove(0))
        }
        Kind::Frames => Content::Frames(parse_frames(&body, &header)?),
        Kind::Script => Content::Script(parse_script(&body, &header)?),
        Kind::Shader => Content::Shader(parse_shader(&body, header.shader.clone())?),
    };

    let wallpaper = Wallpaper {
        meta: header.meta,
        content,
    };
    Ok(Parsed {
        wallpaper,
        warnings,
    })
}

fn check_magic(first: &str) -> Result<(), Problem> {
    let first = first.trim_end_matches([' ', '\t']);
    if first == "asciimural 1" {
        return Ok(());
    }
    match first.strip_prefix("asciimural ") {
        Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => Err(Problem::at(
            1,
            format!("format version {v} is not supported (this build reads version 1)"),
        )),
        _ => Err(Problem::at(
            1,
            "not an asciimural wallpaper (the first line must be `asciimural 1`)",
        )),
    }
}

/// The parsed header.
struct Header {
    kind: Kind,
    meta: Meta,
    size: Option<(usize, usize)>,
    abi: Option<u32>,
    palette: HashMap<char, Rgb>,
    /// Header parts of a shader; the source is filled in from the body.
    shader: Shader,
}

impl Header {
    fn parse(lines: &[&str], warnings: &mut Vec<Problem>) -> Result<Header, Problem> {
        let text = lines.join("\n");
        // The header starts on line 2 of the file.
        let key_line = |key: &str| -> usize {
            lines
                .iter()
                .position(|l| {
                    let l = l.trim_start();
                    l.strip_prefix(key)
                        .is_some_and(|r| r.trim_start().starts_with('='))
                        || l.trim_end() == format!("[{key}]")
                })
                .map_or(2, |i| i + 2)
        };

        let mut table: Table = text.parse().map_err(|e: toml::de::Error| {
            let line = e
                .span()
                .map_or(2, |s| text[..s.start].matches('\n').count() + 2);
            Problem::at(line, format!("bad header: {}", e.message().trim()))
        })?;

        let mut take = |key: &str| table.remove(key).map(|v| (key_line(key), v));

        let kind = match take("kind") {
            None => return Err(Problem::at(2, "the header has no `kind`")),
            Some((l, Value::String(s))) => match s.as_str() {
                "static" => Kind::Static,
                "frames" => Kind::Frames,
                "script" => Kind::Script,
                "shader" => Kind::Shader,
                _ => {
                    return Err(Problem::at(
                        l,
                        format!("unknown kind \"{s}\" (expected static, frames, script or shader)"),
                    ));
                }
            },
            Some((l, _)) => return Err(Problem::at(l, "`kind` must be a string")),
        };

        let name = match take("name") {
            None => return Err(Problem::at(2, "the header has no `name`")),
            Some((l, v)) => {
                let s = string(l, "name", v)?;
                let n = s.chars().count();
                if s.trim().is_empty() || n > 64 {
                    return Err(Problem::at(l, "`name` must be 1 to 64 characters"));
                }
                s
            }
        };
        let author = take("author")
            .map(|(l, v)| string(l, "author", v))
            .transpose()?;
        let description = take("description")
            .map(|(l, v)| string(l, "description", v))
            .transpose()?;
        let accent = take("accent")
            .map(|(l, v)| color(l, "accent", v))
            .transpose()?;
        let fg = take("fg").map(|(l, v)| color(l, "fg", v)).transpose()?;
        let bg = take("bg").map(|(l, v)| color(l, "bg", v)).transpose()?;

        let fps = match take("fps") {
            None => None,
            Some((l, v)) => {
                let f = match v {
                    Value::Integer(i) => i as f64,
                    Value::Float(f) => f,
                    _ => return Err(Problem::at(l, "`fps` must be a number")),
                };
                if !(f > 0.0 && f <= MAX_FPS as f64) {
                    return Err(Problem::at(
                        l,
                        format!("`fps` must be greater than 0 and at most {MAX_FPS}"),
                    ));
                }
                if kind == Kind::Static {
                    warnings.push(Problem::at(l, "`fps` is ignored for static wallpapers"));
                    None
                } else {
                    Some(f as f32)
                }
            }
        };

        let mut input = Vec::new();
        if let Some((l, v)) = take("input") {
            let Value::Array(items) = v else {
                return Err(Problem::at(l, "`input` must be a list of strings"));
            };
            for item in items {
                let i = match item.as_str() {
                    Some("mouse") => Input::Mouse,
                    Some("keyboard") => Input::Keyboard,
                    Some(other) => {
                        return Err(Problem::at(
                            l,
                            format!("unknown input \"{other}\" (expected mouse or keyboard)"),
                        ));
                    }
                    None => return Err(Problem::at(l, "`input` must be a list of strings")),
                };
                if i == Input::Keyboard && kind != Kind::Script {
                    return Err(Problem::at(
                        l,
                        "only script wallpapers can use keyboard input",
                    ));
                }
                if !input.contains(&i) {
                    input.push(i);
                }
            }
        }

        let size = match take("size") {
            None => None,
            Some((l, v)) => {
                let bad = || {
                    Problem::at(
                        l,
                        format!("`size` must be [columns, rows], each 1 to {MAX_CELLS}"),
                    )
                };
                let Value::Array(a) = v else {
                    return Err(bad());
                };
                let dims: Vec<usize> = a
                    .iter()
                    .map(|v| match v {
                        Value::Integer(i) if (1..=MAX_CELLS as i64).contains(i) => Ok(*i as usize),
                        _ => Err(bad()),
                    })
                    .collect::<Result<_, _>>()?;
                let [c, r] = dims[..] else { return Err(bad()) };
                if matches!(kind, Kind::Script | Kind::Shader) {
                    warnings.push(Problem::at(
                        l,
                        format!("`size` is ignored for {kind} wallpapers"),
                    ));
                    None
                } else {
                    Some((c, r))
                }
            }
        };

        let abi = if let Some(supported) = match kind {
            Kind::Script => Some(SCRIPT_ABI),
            Kind::Shader => Some(SHADER_ABI),
            _ => None,
        } {
            match take("abi") {
                None => {
                    return Err(Problem::at(
                        2,
                        format!("{kind} wallpapers need `abi` in the header"),
                    ));
                }
                Some((l, Value::Integer(i))) if i >= 1 && i <= u32::MAX as i64 => {
                    if i as u32 != supported {
                        return Err(Problem::at(
                            l,
                            format!(
                                "{kind} abi {i} is not supported (this build runs abi {supported})"
                            ),
                        ));
                    }
                    Some(i as u32)
                }
                Some((l, _)) => return Err(Problem::at(l, "`abi` must be a positive integer")),
            }
        } else {
            if let Some((l, _)) = take("abi") {
                warnings.push(Problem::at(
                    l,
                    format!("`abi` is ignored for {kind} wallpapers"),
                ));
            }
            None
        };

        let mut shader = Shader {
            abi: abi.unwrap_or(SHADER_ABI),
            ..Shader::default()
        };
        let shader_only = |l: usize, key: &str, warnings: &mut Vec<Problem>| {
            warnings.push(Problem::at(
                l,
                format!("`{key}` is ignored for {kind} wallpapers"),
            ));
        };
        if let Some((l, v)) = take("ramps") {
            if kind == Kind::Shader {
                shader.ramps = super::params::parse_ramps(v, l)?;
            } else {
                shader_only(l, "ramps", warnings);
            }
        }
        if let Some((l, v)) = take("memory") {
            if kind == Kind::Shader {
                let Value::Boolean(b) = v else {
                    return Err(Problem::at(l, "`memory` must be true or false"));
                };
                shader.memory = b;
            } else {
                shader_only(l, "memory", warnings);
            }
        }
        if let Some((l, v)) = take("params") {
            if kind != Kind::Shader {
                shader_only(l, "params", warnings);
            } else {
                let Value::Table(t) = v else {
                    return Err(Problem::at(l, "`params` must be a table"));
                };
                if t.len() > MAX_PARAMS {
                    return Err(Problem::at(l, format!("at most {MAX_PARAMS} params")));
                }
                for (name, v) in t {
                    let pl = lines
                        .iter()
                        .position(|line| {
                            let line = line.trim_start();
                            line.strip_prefix(name.as_str())
                                .is_some_and(|r| r.trim_start().starts_with('='))
                        })
                        .map_or(l, |i| i + 2);
                    shader.params.push(Param::parse(&name, v, pl, warnings)?);
                }
            }
        }

        let mut palette = HashMap::new();
        let mut palette_list = Vec::new();
        if let Some((l, v)) = take("palette") {
            let Value::Table(t) = v else {
                return Err(Problem::at(l, "`palette` must be a table"));
            };
            if t.len() > MAX_PALETTE {
                return Err(Problem::at(
                    l,
                    format!("the palette has more than {MAX_PALETTE} entries"),
                ));
            }
            for (k, v) in t {
                let kl = lines
                    .iter()
                    .position(|line| {
                        let line = line.trim_start();
                        line.starts_with(k.as_str()) || line.starts_with(&format!("\"{k}\""))
                    })
                    .map_or(l, |i| i + 2);
                let mut chars = k.chars();
                let key = match (chars.next(), chars.next()) {
                    (Some(c), None) if c != ' ' && c != '.' && check_cell_char(c).is_ok() => c,
                    _ => {
                        return Err(Problem::at(
                            kl,
                            format!(
                                "palette key \"{k}\" must be one character, not a space or `.`"
                            ),
                        ));
                    }
                };
                let c = color(kl, &format!("palette key \"{k}\""), v)?;
                palette.insert(key, c);
                palette_list.push((key, c));
            }
        }

        for key in table.keys() {
            warnings.push(Problem::at(
                key_line(key),
                format!("unknown header key `{key}` is ignored"),
            ));
        }

        Ok(Header {
            kind,
            meta: Meta {
                name,
                author,
                description,
                accent,
                fps,
                input,
                fg,
                bg,
                palette: palette_list,
            },
            size,
            abi,
            palette,
            shader,
        })
    }
}

fn string(line: usize, key: &str, v: Value) -> Result<String, Problem> {
    match v {
        Value::String(s) => Ok(s),
        _ => Err(Problem::at(line, format!("`{key}` must be a string"))),
    }
}

fn color(line: usize, key: &str, v: Value) -> Result<Rgb, Problem> {
    v.as_str()
        .and_then(Rgb::from_hex)
        .ok_or_else(|| Problem::at(line, format!("{key} must be a color like \"#ff8800\"")))
}

/// What a body line is.
enum BodyLine<'a> {
    Marker(MarkerWord, &'a str),
    Text(&'a str),
}

fn classify(line: &str) -> BodyLine<'_> {
    match marker_shape(line) {
        Some((1, word, arg)) => BodyLine::Marker(word, arg),
        // `@@frame` etc.: a normal line with its first `@` removed.
        Some(_) => BodyLine::Text(&line[1..]),
        None => BodyLine::Text(line),
    }
}

/// A frame as read: rows of characters plus optional color layers, before
/// padding.
struct RawFrame {
    art: Vec<(usize, Vec<char>)>,
    fg: Vec<(usize, Vec<char>)>,
    bg: Vec<(usize, Vec<char>)>,
}

/// Reads one frame (art, then optional `@fg` and `@bg`). With `framed`, the
/// lines come after an `@frame` marker; `@frame` itself never appears here.
fn parse_frame(lines: &[Line], header: &Header, framed: bool) -> Result<RawFrame, Problem> {
    #[derive(PartialEq, PartialOrd)]
    enum Section {
        Art,
        Fg,
        Bg,
    }
    let mut section = Section::Art;
    let mut art = Vec::new();
    let mut fg = Vec::new();
    let mut bg = Vec::new();
    for &(n, line) in lines {
        match classify(line) {
            BodyLine::Marker(MarkerWord::Fg, _) if section < Section::Fg => section = Section::Fg,
            BodyLine::Marker(MarkerWord::Bg, _) if section < Section::Bg => section = Section::Bg,
            BodyLine::Marker(MarkerWord::Fg | MarkerWord::Bg, _) => {
                return Err(Problem::at(
                    n,
                    "each frame has at most one `@fg` then one `@bg`, in that order",
                ));
            }
            BodyLine::Marker(MarkerWord::Frame, _) if !framed => {
                return Err(Problem::at(
                    n,
                    "`@frame` is not allowed in a static wallpaper",
                ));
            }
            BodyLine::Marker(w, _) => {
                let what = match w {
                    MarkerWord::Wasm => "@wasm",
                    MarkerWord::Source => "@source",
                    MarkerWord::Wgsl => "@wgsl",
                    _ => "@frame",
                };
                return Err(Problem::at(
                    n,
                    format!("`{what}` is not allowed in a {} wallpaper", header.kind),
                ));
            }
            BodyLine::Text(t) => {
                let row = expand(n, t)?;
                match section {
                    Section::Art => art.push((n, row)),
                    Section::Fg => fg.push((n, row)),
                    Section::Bg => bg.push((n, row)),
                }
            }
        }
    }
    for rows in [&mut art, &mut fg, &mut bg] {
        while rows.last().is_some_and(|(_, r)| r.is_empty()) {
            rows.pop();
        }
    }
    Ok(RawFrame { art, fg, bg })
}

/// Expands tabs and checks every character.
fn expand(line: usize, text: &str) -> Result<Vec<char>, Problem> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        if c == '\t' {
            out.push(' ');
            while out.len() % 8 != 0 {
                out.push(' ');
            }
            continue;
        }
        check_cell_char(c).map_err(|m| Problem::at(line, m))?;
        out.push(c);
    }
    if out.len() > MAX_CELLS {
        return Err(Problem::at(
            line,
            format!("the row is wider than {MAX_CELLS} cells"),
        ));
    }
    Ok(out)
}

fn parse_frames(body: &[Line], header: &Header) -> Result<Vec<Grid>, Problem> {
    let mut starts = Vec::new();
    for (i, &(n, line)) in body.iter().enumerate() {
        if let BodyLine::Marker(MarkerWord::Frame, _) = classify(line) {
            starts.push(i);
        } else if starts.is_empty() && !line.trim().is_empty() {
            return Err(Problem::at(
                n,
                "a frames wallpaper must start with an `@frame` line",
            ));
        }
    }
    if starts.is_empty() {
        return Err(Problem::general(
            "a frames wallpaper needs at least one `@frame`",
        ));
    }
    if starts.len() > MAX_FRAMES {
        return Err(Problem::general(format!("more than {MAX_FRAMES} frames")));
    }
    let mut frames = Vec::with_capacity(starts.len());
    for (k, &s) in starts.iter().enumerate() {
        let e = starts.get(k + 1).copied().unwrap_or(body.len());
        frames.push(parse_frame(&body[s + 1..e], header, true)?);
    }
    finish_frames(frames, header)
}

/// Turns raw frames into grids of the same size, resolving colors.
fn finish_frames(frames: Vec<RawFrame>, header: &Header) -> Result<Vec<Grid>, Problem> {
    let longest =
        |rows: &[(usize, Vec<char>)]| rows.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
    let mut cols = 0;
    let mut rows = 0;
    for f in &frames {
        cols = cols
            .max(longest(&f.art))
            .max(longest(&f.fg))
            .max(longest(&f.bg));
        rows = rows.max(f.art.len()).max(f.fg.len()).max(f.bg.len());
    }
    if rows > MAX_CELLS {
        return Err(Problem::general(format!(
            "the art is taller than {MAX_CELLS} rows"
        )));
    }
    if let Some((c, r)) = header.size {
        if cols > c || rows > r {
            return Err(Problem::general(format!(
                "the art is {cols} × {rows} cells, larger than `size` [{c}, {r}]"
            )));
        }
        (cols, rows) = (c, r);
    }
    // An empty picture is still one cell, so it can be drawn and laid out.
    let (cols, rows) = (cols.max(1), rows.max(1));

    let fg = header.meta.fg();
    let bg = header.meta.bg();
    let blank = Cell::blank(fg, bg);
    let resolve = |n: usize, key: char| -> Result<Option<Rgb>, Problem> {
        if key == ' ' || key == '.' {
            return Ok(None);
        }
        header
            .palette
            .get(&key)
            .copied()
            .map(Some)
            .ok_or_else(|| Problem::at(n, format!("palette key \"{key}\" is not defined")))
    };

    frames
        .into_iter()
        .map(|f| {
            let mut g = Grid::new(cols, rows, blank);
            for (r, (_, row)) in f.art.iter().enumerate() {
                for (c, &ch) in row.iter().enumerate() {
                    if let Some(cell) = g.get_mut(c, r) {
                        cell.ch = ch;
                    }
                }
            }
            for (r, (n, row)) in f.fg.iter().enumerate() {
                for (c, &key) in row.iter().enumerate() {
                    if let (Some(color), Some(cell)) = (resolve(*n, key)?, g.get_mut(c, r)) {
                        cell.fg = color;
                    }
                }
            }
            for (r, (n, row)) in f.bg.iter().enumerate() {
                for (c, &key) in row.iter().enumerate() {
                    if let (Some(color), Some(cell)) = (resolve(*n, key)?, g.get_mut(c, r)) {
                        cell.bg = color;
                    }
                }
            }
            Ok(g)
        })
        .collect()
}

fn parse_script(body: &[Line], header: &Header) -> Result<Script, Problem> {
    let mut i = 0;
    while i < body.len() && body[i].1.trim().is_empty() {
        i += 1;
    }
    match body.get(i) {
        Some(&(_, l)) if matches!(classify(l), BodyLine::Marker(MarkerWord::Wasm, _)) => i += 1,
        Some(&(n, _)) => {
            return Err(Problem::at(n, "a script body must start with `@wasm`"));
        }
        None => return Err(Problem::general("a script body must start with `@wasm`")),
    }

    let wasm_start = body.get(i).map_or(0, |l| l.0);
    let mut b64 = String::new();
    let mut sources: Vec<SourceFile> = Vec::new();
    let mut in_source = false;
    for &(n, line) in &body[i..] {
        match classify(line) {
            BodyLine::Marker(MarkerWord::Source, path) => {
                check_source_path(n, path)?;
                if sources.iter().any(|s| s.path == path) {
                    return Err(Problem::at(n, format!("`{path}` appears twice")));
                }
                sources.push(SourceFile {
                    path: path.to_string(),
                    text: String::new(),
                });
                in_source = true;
            }
            BodyLine::Marker(_, _) => {
                return Err(Problem::at(
                    n,
                    "only `@source` sections may follow `@wasm` in a script",
                ));
            }
            BodyLine::Text(t) if in_source => {
                let s = sources.last_mut().expect("in a source section");
                s.text.push_str(t);
                s.text.push('\n');
            }
            BodyLine::Text(t) => b64.extend(t.chars().filter(|c| !c.is_whitespace())),
        }
    }

    if b64.is_empty() {
        return Err(Problem::at(wasm_start, "the `@wasm` section is empty"));
    }
    if b64.len() / 4 * 3 > MAX_WASM_BYTES + 3 {
        return Err(Problem::at(
            wasm_start,
            format!(
                "the WebAssembly module is larger than {} MiB",
                MAX_WASM_BYTES / 1024 / 1024
            ),
        ));
    }
    let wasm = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| {
            Problem::at(
                wasm_start,
                format!("the `@wasm` section is not valid base64: {e}"),
            )
        })?;
    if !wasm.starts_with(b"\0asm") {
        return Err(Problem::at(
            wasm_start,
            "the `@wasm` section is not a WebAssembly module",
        ));
    }
    Ok(Script {
        abi: header.abi.unwrap_or(SCRIPT_ABI),
        wasm,
        sources,
    })
}

fn parse_shader(body: &[Line], mut shader: Shader) -> Result<Shader, Problem> {
    let mut i = 0;
    while i < body.len() && body[i].1.trim().is_empty() {
        i += 1;
    }
    match body.get(i) {
        Some(&(_, l)) if matches!(classify(l), BodyLine::Marker(MarkerWord::Wgsl, _)) => i += 1,
        Some(&(n, _)) => return Err(Problem::at(n, "a shader body must start with `@wgsl`")),
        None => return Err(Problem::general("a shader body must start with `@wgsl`")),
    }
    let start = body.get(i - 1).map_or(0, |l| l.0);
    let mut source = String::new();
    for &(n, line) in &body[i..] {
        match classify(line) {
            BodyLine::Marker(..) => {
                return Err(Problem::at(
                    n,
                    "markers are not allowed after `@wgsl`; write `@@` to keep this line",
                ));
            }
            BodyLine::Text(t) => {
                source.push_str(t);
                source.push('\n');
            }
        }
    }
    if source.len() > MAX_WGSL_BYTES {
        return Err(Problem::at(
            start,
            format!(
                "the WGSL source is larger than {} KiB",
                MAX_WGSL_BYTES / 1024
            ),
        ));
    }
    if source.trim().is_empty() {
        return Err(Problem::at(start, "the `@wgsl` section is empty"));
    }
    shader.source = source;
    shader.first_line = start + 1;
    Ok(shader)
}

fn check_source_path(line: usize, path: &str) -> Result<(), Problem> {
    let ok = !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..");
    if ok {
        Ok(())
    } else {
        Err(Problem::at(
            line,
            format!("`{path}` must be a relative path with `/` separators and no `..`"),
        ))
    }
}
