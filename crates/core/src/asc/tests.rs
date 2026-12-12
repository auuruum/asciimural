use super::*;
use crate::{Cell, Grid, Rgb};

fn parse(text: &str) -> Wallpaper {
    match Wallpaper::parse(text) {
        Ok(p) => p.wallpaper,
        Err(e) => panic!("parse failed: {e}\n---\n{text}"),
    }
}

fn err(text: &str) -> String {
    match Wallpaper::parse(text) {
        Ok(_) => panic!("expected an error for:\n{text}"),
        Err(e) => e.to_string(),
    }
}

fn round_trip(text: &str) {
    let wp = parse(text);
    let out = wp.to_asc().unwrap();
    assert_eq!(out, text, "canonical file changed when written again");
    assert_eq!(parse(&out), wp);
}

#[test]
fn static_with_colors() {
    let wp = parse(
        "asciimural 1\nkind = \"static\"\nname = \"Moon\"\n\n[palette]\nm = \"#e8d9a8\"\n---\n _\n(_)\n@fg\n m\nmmm\n",
    );
    assert_eq!(wp.kind(), Kind::Static);
    assert_eq!(wp.meta.name, "Moon");
    let g = &wp.frames()[0];
    assert_eq!((g.cols(), g.rows()), (3, 2));
    assert_eq!(g.to_lines(), [" _ ", "(_)"]);
    let moon = Rgb::new(0xe8, 0xd9, 0xa8);
    assert_eq!(g.get(1, 0).unwrap().fg, moon);
    assert_eq!(g.get(0, 0).unwrap().fg, DEFAULT_FG);
    assert_eq!(wp.accent(), moon);
    assert_eq!(wp.fps(), None);
}

#[test]
fn spec_examples_parse() {
    let doc = include_str!("../../../../docs/asc-format.md");
    let blocks: Vec<&str> = doc
        .split("```text\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap())
        .filter(|b| b.starts_with("asciimural 1\n"))
        .collect();
    assert!(blocks.len() >= 2, "examples not found in the spec");
    for b in blocks {
        if b.contains("kind = \"script\"") {
            // The spec's script example is abbreviated ("...").
            continue;
        }
        parse(b);
    }
}

#[test]
fn frames_are_padded_and_timed() {
    let wp = parse(
        "asciimural 1\nkind = \"frames\"\nname = \"Blink\"\nfps = 2\n---\n\n@frame\n(o)\n@frame\n(-) (-)\n\n",
    );
    let f = wp.frames();
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].to_lines(), ["(o)    "]);
    assert_eq!(f[1].to_lines(), ["(-) (-)"]);
    assert_eq!(wp.frame_index_at(0.0), 0);
    assert_eq!(wp.frame_index_at(0.49), 0);
    assert_eq!(wp.frame_index_at(0.5), 1);
    assert_eq!(wp.frame_index_at(1.0), 0);
    assert_eq!(wp.frame_index_at(-3.0), 0);
}

#[test]
fn crlf_bom_and_tabs() {
    let wp = parse("\u{feff}asciimural 1\r\nkind = \"static\"\r\nname = \"T\"\r\n---\r\na\tb\r\n");
    assert_eq!(wp.frames()[0].to_lines(), ["a       b"]);
}

#[test]
fn size_pads_and_limits() {
    let wp = parse("asciimural 1\nkind = \"static\"\nname = \"S\"\nsize = [4, 3]\n---\nab\n");
    assert_eq!(wp.art_size(), Some((4, 3)));
    let e = err("asciimural 1\nkind = \"static\"\nname = \"S\"\nsize = [1, 1]\n---\nab\n");
    assert!(e.contains("larger than `size`"), "{e}");
}

#[test]
fn escaped_markers_are_art() {
    let wp = parse(
        "asciimural 1\nkind = \"frames\"\nname = \"E\"\n---\n@frame\n@@frame\n@@@fg\n@@@@%%\n",
    );
    assert_eq!(wp.frames()[0].to_lines(), ["@frame", "@@fg  ", "@@@@%%"]);
}

#[test]
fn colored_spaces_extend_the_frame() {
    let wp = parse(
        "asciimural 1\nkind = \"static\"\nname = \"B\"\n[palette]\nb = \"#112233\"\n---\nx\n@bg\n bb\n",
    );
    let g = &wp.frames()[0];
    assert_eq!((g.cols(), g.rows()), (3, 1));
    assert_eq!(g.get(2, 0).unwrap().bg, Rgb::new(0x11, 0x22, 0x33));
}

#[test]
fn header_errors_have_line_numbers() {
    let cases = [
        ("hello\n", "line 1: not an asciimural wallpaper"),
        ("asciimural 2\n---\n", "format version 2 is not supported"),
        (
            "asciimural 1\nkind = \"static\"\nname = \"x\"\n",
            "no closing `---`",
        ),
        ("asciimural 1\nname = \"x\"\n---\n", "no `kind`"),
        ("asciimural 1\nkind = \"static\"\n---\n", "no `name`"),
        (
            "asciimural 1\nkind = \"gif\"\nname = \"x\"\n---\n",
            "line 2: unknown kind",
        ),
        (
            "asciimural 1\nkind = \"static\"\nname = \"x\"\naccent = \"red\"\n---\n",
            "line 4: accent must be a color",
        ),
        (
            "asciimural 1\nkind = \"frames\"\nname = \"x\"\nfps = 0\n---\n@frame\n",
            "line 4: `fps` must be greater than 0",
        ),
        (
            "asciimural 1\nkind = \"frames\"\nname = \"x\"\ninput = [\"keyboard\"]\n---\n@frame\n",
            "only script wallpapers",
        ),
        (
            "asciimural 1\nkind = \"static\"\nname = \"x\"\n[palette]\nab = \"#000000\"\n---\n",
            "must be one character",
        ),
        (
            "asciimural 1\nkind = \"static\"\nname = \"x\"\nname = \"y\"\n---\n",
            "line 4: bad header",
        ),
        (
            "asciimural 1\nkind = \"script\"\nname = \"x\"\n---\n@wasm\nAGFzbQ==\n",
            "need `abi`",
        ),
    ];
    for (text, want) in cases {
        let e = err(text);
        assert!(
            e.contains(want),
            "for {text:?}\n  got:  {e}\n  want: {want}"
        );
    }
}

#[test]
fn body_errors_have_line_numbers() {
    let h = "asciimural 1\nkind = \"static\"\nname = \"x\"\n---\n";
    let hf = "asciimural 1\nkind = \"frames\"\nname = \"x\"\n---\n";
    let cases = [
        (
            format!("{h}ok\n@fg\n q\n"),
            "line 7: palette key \"q\" is not defined",
        ),
        (
            format!("{h}@frame\n"),
            "line 5: `@frame` is not allowed in a static",
        ),
        (
            format!("{h}a\n@bg\n@fg\n"),
            "line 7: each frame has at most one",
        ),
        (format!("{h}e\u{301}\n"), "line 5: zero-width or combining"),
        (format!("{h}日\n"), "line 5: wide character"),
        (format!("{h}a\u{7}\n"), "line 5: control character U+0007"),
        (
            format!("{hf}junk\n@frame\n"),
            "line 5: a frames wallpaper must start",
        ),
        (hf.to_string(), "needs at least one `@frame`"),
        (
            format!("{hf}@frame\n@wasm\n"),
            "line 6: `@wasm` is not allowed in a frames",
        ),
    ];
    for (text, want) in cases {
        let e = err(&text);
        assert!(
            e.contains(want),
            "for {text:?}\n  got:  {e}\n  want: {want}"
        );
    }
}

#[test]
fn warnings_for_unknown_and_ignored_keys() {
    let p = Wallpaper::parse(
        "asciimural 1\nkind = \"static\"\nname = \"x\"\nfps = 5\nfuture = true\n---\nx\n",
    )
    .unwrap();
    let w: Vec<String> = p.warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(
        w,
        [
            "line 4: `fps` is ignored for static wallpapers",
            "line 5: unknown header key `future` is ignored"
        ]
    );
}

#[test]
fn canonical_files_round_trip() {
    round_trip(
        "asciimural 1\nkind = \"static\"\nname = \"Moon \\\"big\\\"\"\nauthor = \"auuruum\"\naccent = \"#e8d9a8\"\nsize = [3, 2]\n\n[palette]\nm = \"#e8d9a8\"\n---\n _\n(_)\n@fg\n m\nmmm\n",
    );
    round_trip(
        "asciimural 1\nkind = \"frames\"\nname = \"Blink\"\nfps = 2.5\ninput = [\"mouse\"]\nbg = \"#101010\"\nsize = [7, 1]\n---\n@frame\n(o) (o)\n@frame\n@@frame\n",
    );
}

#[test]
fn writer_assigns_palette_keys() {
    let fg = DEFAULT_FG;
    let red = Rgb::new(255, 0, 0);
    let mut g = Grid::new(2, 1, Cell::blank(fg, DEFAULT_BG));
    g.set(
        0,
        0,
        Cell {
            ch: 'a',
            fg: red,
            bg: DEFAULT_BG,
        },
    );
    g.set(
        1,
        0,
        Cell {
            ch: 'b',
            fg,
            bg: red,
        },
    );
    let wp = Wallpaper {
        meta: Meta::named("Gen"),
        content: Content::Static(g),
    };
    let text = wp.to_asc().unwrap();
    assert!(text.contains("[palette]\na = \"#ff0000\"\n"), "{text}");
    assert!(text.ends_with("---\nab\n@fg\na\n@bg\n a\n"), "{text}");
    assert_eq!(parse(&text).content, wp.content);
}

#[test]
fn writer_refuses_invalid_wallpapers() {
    let blank = Cell::blank(DEFAULT_FG, DEFAULT_BG);
    let wp = Wallpaper {
        meta: Meta::named("Bad"),
        content: Content::Frames(vec![Grid::new(2, 1, blank), Grid::new(3, 1, blank)]),
    };
    assert!(
        wp.to_asc()
            .unwrap_err()
            .message
            .contains("frame 2 is 3 × 1")
    );

    let mut g = Grid::new(1, 1, blank);
    g.set(0, 0, Cell { ch: '\t', ..blank });
    let wp = Wallpaper {
        meta: Meta::named("Tab"),
        content: Content::Static(g),
    };
    assert!(
        wp.to_asc()
            .unwrap_err()
            .message
            .contains("control character")
    );
}

#[test]
fn script_round_trip() {
    let wp = Wallpaper {
        meta: Meta {
            fps: Some(30.0),
            input: vec![Input::Mouse, Input::Keyboard],
            ..Meta::named("Planet")
        },
        content: Content::Script(Script {
            abi: 1,
            wasm: b"\0asm\x01\0\0\0".repeat(20),
            sources: vec![
                SourceFile {
                    path: "Cargo.toml".into(),
                    text: "[package]\nname = \"planet\"\n".into(),
                },
                SourceFile {
                    path: "src/lib.rs".into(),
                    text: "// tricky:\n@source x\n\nfn main() {}\n".into(),
                },
            ],
        }),
    };
    let text = wp.to_asc().unwrap();
    assert!(text.contains("\n@@source x\n"), "{text}");
    assert!(text.lines().all(|l| l.len() <= 76));
    assert_eq!(parse(&text), wp);
}

#[test]
fn script_errors() {
    let h = "asciimural 1\nkind = \"script\"\nname = \"x\"\nabi = 1\n---\n";
    let cases = [
        (format!("{h}@source a.rs\n"), "must start with `@wasm`"),
        (format!("{h}@wasm\n"), "is empty"),
        (format!("{h}@wasm\n!!!!\n"), "not valid base64"),
        (format!("{h}@wasm\naGVsbG8=\n"), "not a WebAssembly module"),
        (
            format!("{h}@wasm\nAGFzbQ==\n@source ../x\n"),
            "relative path",
        ),
        (
            format!("{h}@wasm\nAGFzbQ==\n@frame\n"),
            "only `@source` sections",
        ),
        (
            format!("{h}@wasm\nAGFzbQ==\n@source a\n@source a\n"),
            "appears twice",
        ),
    ];
    for (text, want) in cases {
        let e = err(&text);
        assert!(
            e.contains(want),
            "for {text:?}\n  got:  {e}\n  want: {want}"
        );
    }
    let e = err("asciimural 1\nkind = \"script\"\nname = \"x\"\nabi = 9\n---\n@wasm\nAGFzbQ==\n");
    assert!(e.contains("abi 9 is not supported"), "{e}");
}

#[test]
fn accent_falls_back_to_dominant_foreground() {
    let wp = parse(
        "asciimural 1\nkind = \"static\"\nname = \"x\"\n[palette]\nr = \"#ff0000\"\ng = \"#00ff00\"\n---\nabc\n@fg\nrrg\n",
    );
    assert_eq!(wp.accent(), Rgb::new(255, 0, 0));
    let wp = parse("asciimural 1\nkind = \"static\"\nname = \"x\"\n---\n");
    assert_eq!(wp.accent(), DEFAULT_FG);
}

const SHADER: &str = "asciimural 1\nkind = \"shader\"\nname = \"Rain\"\nfps = 24\ninput = [\"mouse\"]\nabi = 1\nramps = { rain = \" .:|\", blocks = \" ░▒▓█\" }\nmemory = true\n\n[params]\ndensity = { type = \"number\", default = 0.3, min = 0.05, max = 1.0, step = 0.05, label = \"Density\" }\ntint = { type = \"color\", default = \"#7fd4ff\", label = \"Color\" }\nstorm = { type = \"toggle\", default = false, label = \"Storm\" }\nmood = { type = \"choice\", default = \"calm\", options = [\"calm\", \"wild\"], label = \"Mood\" }\n---\n@wgsl\nfn cell(c: Cell) -> Out {\n@@frame\n    return draw(32u, vec3f(1.0), vec3f(0.0));\n}\n";

#[test]
fn shader_round_trip() {
    round_trip(SHADER);
    let wp = parse(SHADER);
    assert_eq!(wp.kind(), Kind::Shader);
    assert_eq!(wp.fps(), Some(24.0));
    let s = wp.shader().unwrap();
    assert!(s.memory);
    assert!(s.source.starts_with("fn cell"));
    assert!(s.source.contains("\n@frame\n"), "escape removed");
    let names: Vec<&str> = s.ramps.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["rain", "blocks"], "header order");
    assert_eq!(s.extra_chars(), ['█', '░', '▒', '▓']);
    let names: Vec<&str> = s.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["density", "tint", "storm", "mood"], "header order");
    assert_eq!(
        s.param("mood").unwrap().kind,
        ParamKind::Choice {
            default: 0,
            options: vec!["calm".into(), "wild".into()]
        }
    );
}

#[test]
fn shader_defaults_and_warnings() {
    let p = Wallpaper::parse(
        "asciimural 1\nkind = \"shader\"\nname = \"x\"\nabi = 1\nsize = [3, 3]\n---\n\n@wgsl\nfn cell(c: Cell) -> Out { return draw(32u, vec3f(0.0), vec3f(0.0)); }\n",
    )
    .unwrap();
    assert_eq!(p.wallpaper.fps(), Some(DEFAULT_SHADER_FPS));
    assert!(!p.wallpaper.shader().unwrap().memory);
    let w: Vec<String> = p.warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(w, ["line 5: `size` is ignored for shader wallpapers"]);

    let p = Wallpaper::parse(
        "asciimural 1\nkind = \"static\"\nname = \"x\"\nmemory = 1\nramps = { a = \"ab\" }\n---\nx\n",
    )
    .unwrap();
    let w: Vec<String> = p.warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(
        w,
        [
            "line 5: `ramps` is ignored for static wallpapers",
            "line 4: `memory` is ignored for static wallpapers"
        ]
    );
}

#[test]
fn shader_errors() {
    let head = "asciimural 1\nkind = \"shader\"\nname = \"x\"\n";
    let body =
        "---\n@wgsl\nfn cell(c: Cell) -> Out { return draw(32u, vec3f(0.0), vec3f(0.0)); }\n";
    let cases = [
        ("", body, "shader wallpapers need `abi`"),
        ("abi = 2\n", body, "shader abi 2 is not supported"),
        (
            "abi = 1\n",
            "---\nfn cell\n",
            "line 6: a shader body must start with `@wgsl`",
        ),
        (
            "abi = 1\n",
            "---\n@wgsl\n\n",
            "line 6: the `@wgsl` section is empty",
        ),
        (
            "abi = 1\n",
            "---\n@wgsl\n@frame\n",
            "line 7: markers are not allowed",
        ),
        (
            "abi = 1\ninput = [\"keyboard\"]\n",
            body,
            "only script wallpapers can use keyboard",
        ),
        (
            "abi = 1\nmemory = 1\n",
            body,
            "`memory` must be true or false",
        ),
        (
            "abi = 1\nramps = { Rain = \"ab\" }\n",
            body,
            "ramp \"Rain\" must be a lowercase name",
        ),
        (
            "abi = 1\nramps = { rain = \"\" }\n",
            body,
            "1 to 64 characters",
        ),
        (
            "abi = 1\nramps = { rain = \"a\u{301}\" }\n",
            body,
            "combining",
        ),
        (
            "abi = 1\n[params]\nx = { type = \"number\", default = 5, min = 0, max = 1, label = \"X\" }\n",
            body,
            "line 6: param `x`: `default` must be from `min` to `max`",
        ),
        (
            "abi = 1\n[params]\nx = { type = \"number\", default = 0, min = 0, max = 1 }\n",
            body,
            "needs a `label`",
        ),
        (
            "abi = 1\n[params]\nx = { type = \"slider\", default = 0, label = \"X\" }\n",
            body,
            "unknown type \"slider\"",
        ),
        (
            "abi = 1\n[params]\nx = { type = \"choice\", default = \"c\", options = [\"a\", \"b\"], label = \"X\" }\n",
            body,
            "must be one of \"a\", \"b\"",
        ),
        (
            "abi = 1\n[params]\nx = { type = \"choice\", default = \"a\", options = [\"a\", \"a\"], label = \"X\" }\n",
            body,
            "needs `options`",
        ),
        (
            "abi = 1\n[params]\nx = { type = \"color\", default = \"red\", label = \"X\" }\n",
            body,
            "must be a color",
        ),
        (
            "abi = 1\n[params]\n_x = { type = \"toggle\", default = true, label = \"X\" }\n",
            body,
            "param \"_x\" must be a lowercase name",
        ),
    ];
    for (header, body, expected) in cases {
        let e = err(&format!("{head}{header}{body}"));
        assert!(e.contains(expected), "{header:?}: {e}");
    }
    let big = format!("{head}abi = 1\n---\n@wgsl\n{}", "// x\n".repeat(60_000));
    assert!(err(&big).contains("larger than 256 KiB"));
}

#[test]
fn shader_writer_refuses_what_the_reader_rejects() {
    let base = parse(SHADER);
    let edit = |f: &dyn Fn(&mut Shader)| {
        let mut wp = base.clone();
        let Content::Shader(s) = &mut wp.content else {
            unreachable!()
        };
        f(s);
        wp.to_asc()
    };
    let number = |s: &mut Shader, min: f32, max: f32, default: f32, step: Option<f32>| {
        s.params[0].kind = ParamKind::Number {
            default,
            min,
            max,
            step,
        };
    };
    type Edit<'a> = &'a dyn Fn(&mut Shader);
    let bad: [(&str, Edit); 6] = [
        ("abi 0", &|s| s.abi = 0),
        ("infinite max", &|s| {
            number(s, 0.0, f32::INFINITY, 0.0, None)
        }),
        ("nan step", &|s| number(s, 0.0, 1.0, 0.0, Some(f32::NAN))),
        ("repeated options", &|s| {
            s.params[3].kind = ParamKind::Choice {
                default: 0,
                options: vec!["a".into(), "a".into()],
            }
        }),
        ("repeated ramps", &|s| s.ramps[1].name = "rain".into()),
        ("wide range step", &|s| {
            number(s, -3e38, 3e38, 0.0, Some(f32::INFINITY))
        }),
    ];
    for (what, f) in bad {
        assert!(edit(f).is_err(), "{what} was written");
    }

    let text = edit(&|s| {
        s.params[0].label = "a\n---\nb".into();
        s.params[3].kind = ParamKind::Choice {
            default: 0,
            options: vec!["x\n---".into(), "y".into()],
        };
    })
    .unwrap();
    let back = parse(&text);
    let s = back.shader().unwrap();
    assert_eq!(s.params[0].label, "a\n---\nb");
    assert!(
        matches!(&s.params[3].kind, ParamKind::Choice { options, .. } if options[0] == "x\n---")
    );
}

#[test]
fn param_values_from_the_config() {
    let wp = parse(SHADER);
    let params = &wp.shader().unwrap().params;
    let user: toml::Table =
        "density = 0.5\ntint = \"#010203\"\nstorm = 3\nmood = \"wild\"\nother = 1\n"
            .parse()
            .unwrap();
    let (values, warnings) = resolve_values(params, Some(&user));
    assert_eq!(
        values,
        [
            ParamValue::Number(0.5),
            ParamValue::Color(Rgb::new(1, 2, 3)),
            ParamValue::Toggle(false),
            ParamValue::Choice(1)
        ]
    );
    assert_eq!(
        warnings,
        [
            "`storm` must be true or false; using the default",
            "the wallpaper has no param `other`; ignored"
        ]
    );
    let user: toml::Table = "density = 2\n".parse().unwrap();
    let (values, warnings) = resolve_values(params, Some(&user));
    assert_eq!(values[0], ParamValue::Number(0.3));
    assert_eq!(warnings.len(), 1);
    let (defaults, _) = resolve_values(params, None);
    for (p, v) in params.iter().zip(&defaults) {
        assert_eq!(p.value_from_toml(&p.value_to_toml(v).unwrap()).unwrap(), *v);
    }
}
