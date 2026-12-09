//! The sandbox against hand-written bad modules. The modules are tiny WAT
//! programs that follow the ABI just far enough to misbehave.

use std::time::{Duration, Instant};

use super::*;

/// A module that follows the ABI. `frame` is the body of `am_frame`.
fn module(frame: &str) -> Vec<u8> {
    let text = format!(
        r#"(module
            (memory (export "memory") 1)
            (global $cols (mut i32) (i32.const 0))
            (func (export "am_init") (param i64))
            (func (export "am_resize") (param i32 i32 f32) (result i32)
                (global.set $cols (local.get 0))
                (i32.const 1024))
            (func (export "am_event") (param i32 f32 f32 i32))
            (func (export "am_frame") (param $t f64)
                {frame}))"#
    );
    wat::parse_str(text).unwrap()
}

fn engine() -> Engine {
    Engine::new().unwrap()
}

fn fast() -> Limits {
    Limits {
        call_time: Duration::from_millis(50),
        ..Limits::default()
    }
}

#[test]
fn a_good_module_draws() {
    // Writes 'A' (65), white on black, into the first cell.
    let wasm = module(
        "(i32.store (i32.const 1024) (i32.const 65))
         (i32.store (i32.const 1028) (i32.const 0x00ffffff))",
    );
    let program = engine().compile(&wasm).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    inst.resize(3, 2, 0.5).unwrap();
    let grid = inst.frame(0.0).unwrap();
    assert_eq!(grid.to_lines(), ["A  ", "   "]);
    assert_eq!(grid.cells()[0].fg, Rgb::WHITE);
}

#[test]
fn bad_characters_become_question_marks() {
    // A control character and a wide character.
    let wasm = module(
        "(i32.store (i32.const 1024) (i32.const 7))
         (i32.store (i32.const 1036) (i32.const 0x4e2d))
         (i32.store (i32.const 1048) (i32.const 0x2588))",
    );
    let program = engine().compile(&wasm).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    inst.resize(3, 1, 0.5).unwrap();
    assert_eq!(inst.frame(0.0).unwrap().to_lines(), ["??█"]);
}

#[test]
fn an_endless_loop_is_stopped() {
    let wasm = module("(loop $forever (br $forever))");
    let program = engine().compile(&wasm).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    inst.resize(4, 4, 0.5).unwrap();
    let started = Instant::now();
    let err = inst.frame(0.0).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(err.message().contains("took longer than 50 ms"), "{err}");
    // Stopped for good, with the same message.
    assert_eq!(inst.frame(1.0).unwrap_err(), err);
    assert_eq!(inst.failed(), Some(&err));
}

#[test]
fn a_trap_is_reported() {
    let wasm = module("unreachable");
    let program = engine().compile(&wasm).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    inst.resize(1, 1, 0.5).unwrap();
    let err = inst.frame(0.0).unwrap_err();
    assert!(
        err.message()
            .starts_with("the script crashed while drawing"),
        "{err}"
    );
}

#[test]
fn too_much_memory_is_stopped() {
    // Tries to grow by 4096 pages (256 MiB).
    let wasm = module("(drop (memory.grow (i32.const 4096)))");
    let program = engine().compile(&wasm).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    inst.resize(1, 1, 0.5).unwrap();
    let err = inst.frame(0.0).unwrap_err();
    assert!(err.message().contains("more than 128 MiB"), "{err}");
}

#[test]
fn cells_outside_memory_are_refused() {
    // One page is 65,536 bytes; 10,000 cells from 1024 don't fit.
    let program = engine().compile(&module("")).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    let err = inst.resize(100, 100, 0.5).unwrap_err();
    assert!(err.message().contains("outside its memory"), "{err}");
}

#[test]
fn imports_are_refused() {
    let wasm = wat::parse_str(
        r#"(module (import "wasi_snapshot_preview1" "fd_write"
            (func (param i32 i32 i32 i32) (result i32))))"#,
    )
    .unwrap();
    let err = engine().compile(&wasm).unwrap_err();
    assert!(
        err.message()
            .contains("imports `wasi_snapshot_preview1.fd_write`"),
        "{err}"
    );
}

#[test]
fn missing_exports_are_explained() {
    let wasm = wat::parse_str(r#"(module (memory (export "memory") 1))"#).unwrap();
    let program = engine().compile(&wasm).unwrap();
    let err = Instance::start(&program, 1, fast()).unwrap_err();
    assert!(err.message().contains("no `am_init` export"), "{err}");
}

#[test]
fn garbage_is_not_webassembly() {
    let err = engine().compile(b"hello").unwrap_err();
    assert!(
        err.message()
            .starts_with("the script is not valid WebAssembly")
    );
}

#[test]
fn an_endless_start_is_stopped() {
    let wasm = wat::parse_str(
        r#"(module (memory (export "memory") 1)
            (func $start (loop $l (br $l)))
            (start $start))"#,
    )
    .unwrap();
    let program = engine().compile(&wasm).unwrap();
    let limits = Limits {
        setup_time: Duration::from_millis(50),
        ..fast()
    };
    let err = Instance::start(&program, 1, limits).unwrap_err();
    assert!(
        err.message()
            .contains("took longer than 50 ms while starting"),
        "{err}"
    );
}

#[test]
fn instance_keeps_its_engine_alive() {
    let program = engine().compile(&module("")).unwrap();
    let mut inst = Instance::start(&program, 1, fast()).unwrap();
    drop(program);
    inst.resize(1, 1, 0.5).unwrap();
    assert!(inst.frame(0.0).is_ok());
}

#[test]
fn one_bad_instance_does_not_affect_another() {
    let e = engine();
    let bad = e.compile(&module("(loop $l (br $l))")).unwrap();
    let good = e.compile(&module("")).unwrap();
    let mut b = Instance::start(&bad, 1, fast()).unwrap();
    let mut g = Instance::start(&good, 1, fast()).unwrap();
    b.resize(1, 1, 0.5).unwrap();
    g.resize(1, 1, 0.5).unwrap();
    assert!(b.frame(0.0).is_err());
    for t in 0..20 {
        g.frame(f64::from(t)).unwrap();
    }
}
