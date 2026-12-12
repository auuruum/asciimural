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
        if b.contains("kind = \"shader\"") {
            // Planned (ADR 0024). When the reader supports shaders, parse
            // this example like the others.
            assert!(err(b).contains("unknown kind \"shader\""));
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
