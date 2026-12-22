//! Turns a shader wallpaper into one validated WGSL module: the prelude,
//! the generated parts (params, ramps, memory, bindings), the author's
//! source and the entry point.

use std::fmt::{self, Write as _};

use asciimural_core::Wallpaper;
use asciimural_core::asc::{Input, ParamKind, Shader};

/// A problem in the author's shader, with the line it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    /// Line in the `.asc` file (or in the WGSL, when the shader wasn't read
    /// from a file); `None` when the problem has no place in the source.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.column) {
            (Some(l), Some(c)) => write!(f, "line {l}, column {c}: {}", self.message),
            (Some(l), None) => write!(f, "line {l}: {}", self.message),
            _ => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for CompileError {}

const PRELUDE: &str = include_str!("prelude.wgsl");

/// Uniform bytes before the params: see `AmFrame` in [`generated`].
pub(crate) const FRAME_HEADER_BYTES: usize = 112;
/// One `vec4f` per param.
pub(crate) const PARAM_BYTES: usize = 16;
pub(crate) const UNIFORM_BYTES: usize =
    FRAME_HEADER_BYTES + PARAM_BYTES * asciimural_core::asc::MAX_PARAMS;

/// Words the author may not use as names: WGSL's keywords and reserved
/// words. They would break the generated `Params` struct or ramp functions.
fn reserved(name: &str) -> bool {
    naga::keywords::wgsl::RESERVED.contains(&name)
}

/// The generated module and where the author's source sits in it.
pub(crate) struct Module {
    pub wgsl: String,
    /// Byte offset of the author's source in `wgsl`.
    pub author_offset: usize,
    pub author_len: usize,
    /// Where the generated entry point starts.
    pub entry_offset: usize,
}

pub(crate) fn generate(wallpaper: &Wallpaper, shader: &Shader) -> Result<Module, CompileError> {
    let general = |message: String| CompileError {
        line: None,
        column: None,
        message,
    };
    for r in &shader.ramps {
        if reserved(&r.name) {
            return Err(general(format!(
                "ramp name `{}` is a WGSL keyword; pick another",
                r.name
            )));
        }
    }
    for p in &shader.params {
        if reserved(&p.name) {
            return Err(general(format!(
                "param name `{}` is a WGSL keyword; pick another",
                p.name
            )));
        }
    }
    check_rules(shader)?;

    let mut out = String::with_capacity(PRELUDE.len() + shader.source.len() + 4096);
    out.push_str(PRELUDE);
    out.push('\n');
    generated(&mut out, shader);
    out.push_str("\n// ---- the wallpaper's shader ----\n");
    let author_offset = out.len();
    out.push_str(&shader.source);
    if !shader.source.ends_with('\n') {
        out.push('\n');
    }
    let author_len = out.len() - author_offset;
    out.push_str("// ---- end ----\n\n");
    let entry_offset = out.len();
    entry(
        &mut out,
        shader,
        wallpaper.meta.input.contains(&Input::Mouse),
    );
    Ok(Module {
        wgsl: out,
        author_offset,
        author_len,
        entry_offset,
    })
}

/// The parts that depend on the header.
fn generated(out: &mut String, shader: &Shader) {
    // The uniform block. Layout (bytes): size 0, aspect 8, time 12, dt 16,
    // frame 20, seed 24, presence 28, mouse 32, clicks 48 (4 × 16), params
    // 112 (32 × 16).
    out.push_str(
        "struct AmFrame {
    size: vec2u,
    aspect: f32,
    time: f32,
    dt: f32,
    frame: u32,
    seed: u32,
    presence: f32,
    mouse: vec4f,
    clicks: array<vec4f, 4>,
    params: array<vec4f, 32>,
}

struct AmCell {
    ch: u32,
    fg: u32,
    bg: u32,
}

@group(0) @binding(0) var<uniform> am_frame: AmFrame;
@group(0) @binding(1) var<storage, read_write> am_cells: array<AmCell>;
",
    );
    if shader.memory {
        out.push_str(
            "@group(0) @binding(2) var<storage, read> am_prev: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> am_next: array<vec4f>;

fn prev(col: i32, row: i32) -> vec4f {
    let size = vec2i(am_frame.size);
    if col < 0 || row < 0 || col >= size.x || row >= size.y {
        return vec4f(0.0);
    }
    return am_prev[u32(row) * am_frame.size.x + u32(col)];
}
",
        );
    }

    out.push_str("\nstruct Params {\n");
    if shader.params.is_empty() {
        out.push_str("    am_none: u32,\n");
    }
    for p in &shader.params {
        let ty = match p.kind {
            ParamKind::Number { .. } => "f32",
            ParamKind::Color { .. } => "vec3f",
            ParamKind::Toggle { .. } => "bool",
            ParamKind::Choice { .. } => "u32",
        };
        let _ = writeln!(out, "    {}: {ty},", p.name);
    }
    out.push_str("}\n\nvar<private> params: Params;\n\n");

    for r in &shader.ramps {
        let codes: Vec<String> = r.chars.chars().map(|c| format!("{}u", c as u32)).collect();
        let n = codes.len();
        let _ = write!(
            out,
            "const AM_RAMP_{upper} = array<u32, {n}>({list});\n\nfn ramp_{name}(v: f32) -> u32 {{\n    return AM_RAMP_{upper}[am_ramp_index(v, {n}u)];\n}}\n\n",
            upper = r.name.to_uppercase(),
            name = r.name,
            list = codes.join(", "),
        );
    }

    // Characters the shader may draw besides printable ASCII, sorted for a
    // binary search.
    let mut extra = shader.extra_chars();
    out.push_str("fn am_allowed(ch: u32) -> u32 {\n    if ch >= 32u && ch <= 126u {\n        return ch;\n    }\n");
    // Long runs (all of braille, say) are cheaper as ranges.
    let runs: Vec<(u32, u32)> = extra
        .chunk_by(|&a, &b| a as u32 + 1 == b as u32)
        .filter(|run| run.len() >= 8)
        .map(|run| (run[0] as u32, run[run.len() - 1] as u32))
        .collect();
    for (first, last) in &runs {
        let _ = write!(
            out,
            "    if ch >= {first}u && ch <= {last}u {{\n        return ch;\n    }}\n"
        );
    }
    extra.retain(|&c| !runs.iter().any(|&(a, b)| (a..=b).contains(&(c as u32))));
    if !extra.is_empty() {
        let codes: Vec<String> = extra.iter().map(|&c| format!("{}u", c as u32)).collect();
        let _ = write!(
            out,
            "    let extra = array<u32, {n}>({list});
    var lo = 0u;
    var hi = {n}u;
    while lo < hi {{
        let mid = (lo + hi) / 2u;
        let v = extra[mid];
        if v == ch {{
            return ch;
        }}
        if v < ch {{
            lo = mid + 1u;
        }} else {{
            hi = mid;
        }}
    }}
",
            n = codes.len(),
            list = codes.join(", ")
        );
    }
    out.push_str("    return 63u;\n}\n\n");
    out.push_str(
        "fn am_pack(c: vec3f) -> u32 {
    let v = vec3u(clamp(c, vec3f(0.0), vec3f(1.0)) * 255.0 + 0.5);
    return v.x | (v.y << 8u) | (v.z << 16u);
}
",
    );
}

fn entry(out: &mut String, shader: &Shader, mouse: bool) {
    let mut fields = Vec::new();
    if shader.params.is_empty() {
        fields.push("0u".to_owned());
    }
    for (i, p) in shader.params.iter().enumerate() {
        fields.push(match p.kind {
            ParamKind::Number { .. } => format!("am_frame.params[{i}].x"),
            ParamKind::Color { .. } => format!("am_frame.params[{i}].xyz"),
            ParamKind::Toggle { .. } => format!("am_frame.params[{i}].x != 0.0"),
            ParamKind::Choice { .. } => format!("u32(am_frame.params[{i}].x)"),
        });
    }
    let _ = write!(
        out,
        "@compute @workgroup_size(8, 8)
fn am_main(@builtin(global_invocation_id) am_id: vec3u) {{
    let am_size = am_frame.size;
    if am_id.x >= am_size.x || am_id.y >= am_size.y {{
        return;
    }}
    params = Params({params});
",
        params = fields.join(", ")
    );
    if mouse {
        out.push_str(
            "    var am_clicks: array<Click, 4>;
    for (var i = 0u; i < 4u; i += 1u) {
        let k = am_frame.clicks[i];
        am_clicks[i] = Click(k.xy, k.z, u32(k.w));
    }
    mouse = Mouse(am_frame.mouse.xy, am_frame.presence, am_clicks);
",
        );
    } else {
        out.push_str(
            "    let am_none = Click(vec2f(0.0), 1e9, 0u);
    mouse = Mouse(vec2f(-1e4), 0.0, array<Click, 4>(am_none, am_none, am_none, am_none));
",
        );
    }
    out.push_str(
        "    let am_c = Cell(am_id.x, am_id.y, vec2f(am_id.xy) + 0.5, vec2f(am_size), am_frame.aspect, am_frame.time, am_frame.dt, am_frame.frame, am_frame.seed);
    let am_out = cell(am_c);
    let am_i = am_id.y * am_size.x + am_id.x;
    am_cells[am_i] = AmCell(am_allowed(am_out.ch), am_pack(am_out.fg), am_pack(am_out.bg));
",
    );
    if shader.memory {
        out.push_str("    am_next[am_i] = am_out.state;\n");
    }
    out.push_str("}\n");
}

/// The rules of `docs/shader-api.md` that naga doesn't check: no bindings,
/// no module-scope `var`, no entry points or `override`, no `am_` names.
fn check_rules(shader: &Shader) -> Result<(), CompileError> {
    let src = &shader.source;
    let file_line = |line: usize| {
        if shader.first_line > 0 {
            shader.first_line + line - 1
        } else {
            line
        }
    };
    let mut depth = 0i32;
    let mut line = 1usize;
    let mut cell_fn = false;
    let mut after_fn = false;
    let bytes = src.as_bytes();
    let mut i = 0;
    let fail = |line: usize, message: String| CompileError {
        line: Some(file_line(line)),
        column: None,
        message,
    };
    while i < bytes.len() {
        let b = bytes[i];
        // Comments: `//` to the end of the line, `/* */` nested.
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let mut nest = 0;
            while i < bytes.len() {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    nest += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    nest -= 1;
                    i += 2;
                    if nest == 0 {
                        break;
                    }
                } else {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
            continue;
        }
        match b {
            b'\n' => line += 1,
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'@' => {
                let word = ident_at(src, i + 1);
                if matches!(
                    word,
                    "group" | "binding" | "compute" | "vertex" | "fragment" | "workgroup_size"
                ) {
                    return Err(fail(
                        line,
                        format!(
                            "`@{word}` is not allowed: asciimural provides the entry point and \
                             the data; write `fn cell(c: Cell) -> Out`"
                        ),
                    ));
                }
                i += 1 + word.len();
                continue;
            }
            _ if is_ident_start(b) && (i == 0 || !is_ident_char(bytes[i - 1])) => {
                let word = ident_at(src, i);
                if depth == 0 {
                    cell_fn |= after_fn && word == "cell";
                    after_fn = word == "fn";
                }
                if word.starts_with("am_") || word.starts_with("AM_") {
                    return Err(fail(
                        line,
                        format!("names starting with `am_` are reserved for asciimural: `{word}`"),
                    ));
                }
                if depth == 0 && matches!(word, "var" | "override" | "enable" | "requires") {
                    let why = match word {
                        "var" => {
                            "module-scope `var` is not allowed; keep state in `memory` \
                                  (`draw_state` and `prev`) or use `const`"
                        }
                        "override" => "`override` is not allowed; use `[params]` for settings",
                        _ => "WGSL extensions are not available to shaders",
                    };
                    return Err(fail(line, why.to_owned()));
                }
                i += word.len();
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if !cell_fn {
        return Err(CompileError {
            line: None,
            column: None,
            message: "the shader needs a function `fn cell(c: Cell) -> Out`".into(),
        });
    }
    Ok(())
}

// WGSL identifiers may hold Unicode (XID) characters. Counting every
// non-ASCII byte as part of a name keeps `évar` one token; naga rejects the
// non-XID ones later.
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii()
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

fn ident_at(src: &str, at: usize) -> &str {
    let rest = &src[at.min(src.len())..];
    let end = rest
        .bytes()
        .position(|b| !is_ident_char(b))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// Parses and validates the module with naga. Errors in the author's part
/// point at the author's line; others mean a bad header.
pub(crate) fn validate(module: &Module, shader: &Shader) -> Result<naga::Module, CompileError> {
    let at = |offset: usize, message: String| -> CompileError {
        let inside =
            (module.author_offset..module.author_offset + module.author_len).contains(&offset);
        if !inside {
            return CompileError {
                line: None,
                column: None,
                message,
            };
        }
        let before = &module.wgsl[module.author_offset..offset];
        let line = before.matches('\n').count() + 1;
        let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
        let line = if shader.first_line > 0 {
            shader.first_line + line - 1
        } else {
            line
        };
        CompileError {
            line: Some(line),
            column: Some(column),
            message,
        }
    };
    let parse = |wgsl: &str| {
        naga::front::wgsl::parse_str(wgsl).map_err(|e| {
            let mut message = e.message().to_owned();
            for (_, label) in e.labels() {
                if !label.is_empty() && !message.contains(label) {
                    let _ = write!(message, " ({label})");
                }
            }
            add_hint(&mut message, shader);
            match e.location(wgsl) {
                Some(loc) => at(loc.offset as usize, message),
                None => CompileError {
                    line: None,
                    column: None,
                    message,
                },
            }
        })
    };
    // Without the entry point first: errors land in the author's code and
    // `cell` can be checked before anything calls it.
    let head = parse(&module.wgsl[..module.entry_offset])?;
    // WGSL accepts whitespace and comments after '@'. Check the parsed
    // entry point list too, independently of the line-oriented diagnostics.
    if !head.entry_points.is_empty() {
        return Err(CompileError {
            line: None,
            column: None,
            message: "entry points are not allowed; write fn cell(c: Cell) -> Out".into(),
        });
    }
    check_cell_fn(&head)?;
    let parsed = naga::front::wgsl::parse_str(&module.wgsl).map_err(|e| {
        let mut message = e.message().to_owned();
        for (_, label) in e.labels() {
            if !label.is_empty() && !message.contains(label) {
                let _ = write!(message, " ({label})");
            }
        }
        add_hint(&mut message, shader);
        match e.location(&module.wgsl) {
            Some(loc) => at(loc.offset as usize, message),
            None => CompileError {
                line: None,
                column: None,
                message,
            },
        }
    })?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    );
    validator.validate(&parsed).map_err(|e| {
        let mut message = error_chain(e.as_inner());
        add_hint(&mut message, shader);
        match e.location(&module.wgsl) {
            Some(loc) => at(loc.offset as usize, message),
            None => CompileError {
                line: None,
                column: None,
                message,
            },
        }
    })?;
    Ok(parsed)
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut message = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let _ = write!(message, ": {s}");
        source = s.source();
    }
    message
}

fn add_hint(message: &mut String, shader: &Shader) {
    if message.contains("`prev`") && !shader.memory {
        message.push_str("; `prev` needs `memory = true` in the header");
    }
    if message.contains("`draw_state`") || message.contains("`params`") {
        return;
    }
    let ramp = message
        .split('`')
        .nth(1)
        .and_then(|n| n.strip_prefix("ramp_"))
        .map(str::to_owned);
    if let Some(name) = ramp
        && !shader.ramps.iter().any(|r| r.name == name)
    {
        let _ = write!(
            message,
            "; declare it in the header: ramps = {{ {name} = \" .:*#\" }}"
        );
    }
}

/// The module must define `fn cell(c: Cell) -> Out`.
fn check_cell_fn(module: &naga::Module) -> Result<(), CompileError> {
    let general = |message: &str| CompileError {
        line: None,
        column: None,
        message: message.to_owned(),
    };
    let Some((_, f)) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("cell"))
    else {
        return Err(general(
            "the shader needs a function `fn cell(c: Cell) -> Out`",
        ));
    };
    let named =
        |ty: naga::Handle<naga::Type>, name: &str| module.types[ty].name.as_deref() == Some(name);
    let ok = f.arguments.len() == 1
        && named(f.arguments[0].ty, "Cell")
        && f.result.as_ref().is_some_and(|r| named(r.ty, "Out"));
    if ok {
        Ok(())
    } else {
        Err(general("`cell` must be `fn cell(c: Cell) -> Out`"))
    }
}
