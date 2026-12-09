//! The wasmtime host that runs script wallpapers in a sandbox.
//!
//! - **No imports.** A module that imports anything (WASI, or any other
//!   function) is refused before it runs. Everything a script gets (time,
//!   grid size, input events, a random seed) arrives as arguments of the
//!   functions it exports. The interface is `docs/script-abi.md`.
//! - **Memory cap**: [`Limits::memory`]. Growing past it stops the script.
//! - **Time limit per call**: a watchdog thread interrupts a call that runs
//!   longer than [`Limits::call_time`] (epoch interruption). The thread
//!   sleeps while no script runs, so it costs nothing when idle.
//! - A script that traps, panics, runs too long or uses too much memory is
//!   stopped for good: every later call returns the same [`ScriptError`].
//!   The daemon then shows the error wallpaper; it never crashes.

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use asciimural_core::asc::check_cell_char;
use asciimural_core::{Cell, Grid, Rgb};
pub use asciimural_sdk::{Button, Event, Key};
use wasmtime::{Memory, ResourceLimiter, Store, Trap, TypedFunc};

/// Bytes per cell in the script's memory (see `asciimural_sdk::Cell`).
const CELL_BYTES: usize = 12;
/// Drawn instead of a character the host can't show.
const REPLACEMENT: char = '?';

/// The host's limits for one script instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most linear memory, in bytes.
    pub memory: usize,
    /// Longest a frame or event call may run.
    pub call_time: Duration,
    /// Longest starting up or resizing may run.
    pub setup_time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory: 128 * 1024 * 1024,
            call_time: Duration::from_millis(100),
            setup_time: Duration::from_secs(1),
        }
    }
}

/// Why a script can't run, in plain English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError(String);

impl ScriptError {
    fn new(msg: impl Into<String>) -> ScriptError {
        ScriptError(msg.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScriptError {}

/// Interrupts a running call when its time is up.
struct Watchdog {
    // One deadline per engine. Calls on stores sharing it must not overlap.
    call: Mutex<()>,
    state: Mutex<WatchState>,
    wake: Condvar,
}

#[derive(Default)]
struct WatchState {
    /// When the running call must stop; `None` while no script runs.
    deadline: Option<Instant>,
    shutdown: bool,
}

impl Watchdog {
    fn start(engine: wasmtime::Engine) -> Arc<Watchdog> {
        let dog = Arc::new(Watchdog {
            call: Mutex::new(()),
            state: Mutex::new(WatchState::default()),
            wake: Condvar::new(),
        });
        let d = dog.clone();
        let spawned = std::thread::Builder::new()
            .name("script-watchdog".into())
            .spawn(move || d.run(&engine));
        if let Err(e) = spawned {
            // Without the thread scripts could loop forever; refuse them.
            log::error!("can't start the script watchdog: {e}");
            dog.lock().shutdown = true;
        }
        dog
    }

    fn lock(&self) -> MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn run(&self, engine: &wasmtime::Engine) {
        let mut s = self.lock();
        loop {
            if s.shutdown {
                return;
            }
            match s.deadline {
                None => s = self.wake.wait(s).unwrap_or_else(|p| p.into_inner()),
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        engine.increment_epoch();
                        s.deadline = None;
                    } else {
                        s = self
                            .wake
                            .wait_timeout(s, d - now)
                            .unwrap_or_else(|p| p.into_inner())
                            .0;
                    }
                }
            }
        }
    }

    fn call<R>(
        &self,
        store: &mut Store<Data>,
        limit: Duration,
        f: impl FnOnce(&mut Store<Data>) -> wasmtime::Result<R>,
    ) -> Option<wasmtime::Result<R>> {
        let _call = self.call.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut s = self.lock();
            if s.shutdown {
                return None;
            }
            // Set the store's epoch before publishing the deadline so a
            // preempted caller can't miss its own interrupt.
            store.set_epoch_deadline(1);
            s.deadline = Some(Instant::now() + limit);
            self.wake.notify_one();
        }
        let result = f(store);
        self.lock().deadline = None;
        Some(result)
    }
}

struct EngineInner {
    engine: wasmtime::Engine,
    watchdog: Arc<Watchdog>,
}

impl Drop for EngineInner {
    fn drop(&mut self) {
        self.watchdog.lock().shutdown = true;
        self.watchdog.wake.notify_one();
    }
}

/// Compiles and runs scripts. Make one and share it; clones are cheap.
#[derive(Clone)]
pub struct Engine(Arc<EngineInner>);

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Engine")
    }
}

impl Engine {
    pub fn new() -> Result<Engine, ScriptError> {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        let engine = wasmtime::Engine::new(&config)
            .map_err(|e| ScriptError::new(format!("can't start the script engine: {e}")))?;
        let watchdog = Watchdog::start(engine.clone());
        Ok(Engine(Arc::new(EngineInner { engine, watchdog })))
    }

    /// Compiles a module and checks that it imports nothing.
    pub fn compile(&self, wasm: &[u8]) -> Result<Program, ScriptError> {
        let module = wasmtime::Module::new(&self.0.engine, wasm)
            .map_err(|e| ScriptError::new(format!("the script is not valid WebAssembly: {e}")))?;
        if let Some(import) = module.imports().next() {
            return Err(ScriptError::new(format!(
                "the script imports `{}.{}`, but scripts may not import anything \
                 (no files, no network, no WASI); build it with asciimural-sdk",
                import.module(),
                import.name()
            )));
        }
        Ok(Program {
            engine: self.clone(),
            module,
        })
    }
}

/// A compiled script, ready to start any number of times.
#[derive(Clone)]
pub struct Program {
    engine: Engine,
    module: wasmtime::Module,
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Program")
    }
}

/// Store data: the memory limit.
struct Data {
    max_memory: usize,
    hit_memory_limit: bool,
}

impl ResourceLimiter for Data {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        if desired > self.max_memory {
            self.hit_memory_limit = true;
            return Ok(false);
        }
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= 100_000)
    }

    fn instances(&self) -> usize {
        1
    }

    fn tables(&self) -> usize {
        4
    }

    fn memories(&self) -> usize {
        1
    }
}

/// The functions a script exports.
struct Exports {
    memory: Memory,
    resize: TypedFunc<(u32, u32, f32), u32>,
    event: TypedFunc<(u32, f32, f32, u32), ()>,
    frame: TypedFunc<f64, ()>,
    panic_message: Option<TypedFunc<(), u32>>,
}

/// One running copy of a script, drawing one grid.
pub struct Instance {
    store: Store<Data>,
    exports: Option<Exports>,
    engine: Engine,
    limits: Limits,
    /// Where the cells are in the script's memory.
    cells_at: usize,
    grid: Grid,
    aspect: f32,
    /// Set when the script failed; it never runs again.
    failed: Option<ScriptError>,
}

impl fmt::Debug for Instance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Instance")
            .field("cols", &self.grid.cols())
            .field("rows", &self.grid.rows())
            .field("failed", &self.failed)
            .finish()
    }
}

impl Instance {
    /// Starts the script with a random `seed`.
    pub fn start(program: &Program, seed: u64, limits: Limits) -> Result<Instance, ScriptError> {
        let engine = &program.engine.0;
        let mut store = Store::new(
            &engine.engine,
            Data {
                max_memory: limits.memory,
                hit_memory_limit: false,
            },
        );
        store.limiter(|d| d);
        store.epoch_deadline_trap();
        let mut inst = Instance {
            store,
            exports: None,
            engine: program.engine.clone(),
            limits,
            cells_at: 0,
            grid: Grid::new(0, 0, Cell::blank(Rgb::BLACK, Rgb::BLACK)),
            aspect: 0.5,
            failed: None,
        };
        let module = program.module.clone();
        let instance = inst.guarded(limits.setup_time, "starting", |store| {
            wasmtime::Instance::new(store, &module, &[])
        })?;
        let missing = |name: &str, why: String| {
            ScriptError::new(format!(
                "the script has no `{name}` export of the right type ({why}); \
                 build it with asciimural-sdk and its `wallpaper!` macro"
            ))
        };
        let store = &mut inst.store;
        let memory = instance
            .get_memory(&mut *store, "memory")
            .ok_or_else(|| missing("memory", "not found".into()))?;
        let init = instance
            .get_typed_func::<u64, ()>(&mut *store, "am_init")
            .map_err(|e| missing("am_init", e.to_string()))?;
        let exports = Exports {
            memory,
            resize: instance
                .get_typed_func(&mut *store, "am_resize")
                .map_err(|e| missing("am_resize", e.to_string()))?,
            event: instance
                .get_typed_func(&mut *store, "am_event")
                .map_err(|e| missing("am_event", e.to_string()))?,
            frame: instance
                .get_typed_func(&mut *store, "am_frame")
                .map_err(|e| missing("am_frame", e.to_string()))?,
            panic_message: instance
                .get_typed_func(&mut *store, "am_panic_message")
                .ok(),
        };
        inst.exports = Some(exports);
        inst.guarded(limits.setup_time, "starting", |store| {
            init.call(store, seed)
        })?;
        Ok(inst)
    }

    /// The error that stopped the script, if it was stopped.
    pub fn failed(&self) -> Option<&ScriptError> {
        self.failed.as_ref()
    }

    /// The grid size, as last set by [`Instance::resize`].
    pub fn size(&self) -> (usize, usize) {
        (self.grid.cols(), self.grid.rows())
    }

    /// Sets the grid size. `aspect` is cell width divided by cell height.
    pub fn resize(&mut self, cols: usize, rows: usize, aspect: f32) -> Result<(), ScriptError> {
        if (cols, rows) == self.size() && aspect == self.aspect && self.cells_at != 0 {
            return self.exports().map(|_| ());
        }
        let resize = self.exports()?.resize.clone();
        let fits = cols
            .checked_mul(rows)
            .and_then(|n| n.checked_mul(CELL_BYTES))
            .is_some_and(|n| cols > 0 && rows > 0 && n <= self.limits.memory);
        if !fits || cols > u32::MAX as usize || rows > u32::MAX as usize {
            return Err(self.fail(ScriptError::new(
                "the screen's grid is too large for a script",
            )));
        }
        let (c, r) = (cols as u32, rows as u32);
        let at = self.guarded(self.limits.setup_time, "resizing", |store| {
            resize.call(store, (c, r, aspect))
        })?;
        self.cells_at = at as usize;
        self.aspect = aspect;
        self.grid = Grid::new(cols, rows, Cell::blank(Rgb::BLACK, Rgb::BLACK));
        self.copy_cells()
    }

    /// Passes an input event to the script.
    pub fn event(&mut self, event: Event) -> Result<(), ScriptError> {
        let f = self.exports()?.event.clone();
        let args = asciimural_sdk::abi::encode(event);
        self.guarded(self.limits.call_time, "handling input", |store| {
            f.call(store, args)
        })
    }

    /// Draws the frame for `t` seconds and returns it.
    pub fn frame(&mut self, t: f64) -> Result<&Grid, ScriptError> {
        let f = self.exports()?.frame.clone();
        self.guarded(self.limits.call_time, "drawing a frame", |store| {
            f.call(store, t)
        })?;
        self.copy_cells()?;
        Ok(&self.grid)
    }

    /// The last frame drawn.
    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    fn exports(&self) -> Result<&Exports, ScriptError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        self.exports
            .as_ref()
            .ok_or_else(|| ScriptError::new("the script did not start"))
    }

    /// Copies the cells out of the script's memory into the grid.
    fn copy_cells(&mut self) -> Result<(), ScriptError> {
        let memory = self.exports()?.memory;
        let n = self.grid.cols() * self.grid.rows();
        let data = memory.data(&self.store);
        let bytes = self
            .cells_at
            .checked_add(n * CELL_BYTES)
            .and_then(|end| data.get(self.cells_at..end));
        let Some(bytes) = bytes else {
            return Err(self.fail(ScriptError::new(
                "the script's cells are outside its memory (was it built with asciimural-sdk?)",
            )));
        };
        let (chunks, _) = bytes.as_chunks::<CELL_BYTES>();
        for (cell, b) in self.grid.cells_mut().iter_mut().zip(chunks) {
            cell.ch = to_char(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            cell.fg = Rgb::new(b[4], b[5], b[6]);
            cell.bg = Rgb::new(b[8], b[9], b[10]);
        }
        Ok(())
    }

    /// Runs `f` with the time limit, turning failures into a [`ScriptError`]
    /// that stops the script for good.
    fn guarded<R>(
        &mut self,
        limit: Duration,
        doing: &str,
        f: impl FnOnce(&mut Store<Data>) -> wasmtime::Result<R>,
    ) -> Result<R, ScriptError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let Some(result) = self.engine.0.watchdog.call(&mut self.store, limit, f) else {
            return Err(self.fail(ScriptError::new(
                "scripts can't run: the time-limit watchdog did not start",
            )));
        };
        if self.store.data().hit_memory_limit {
            let err = ScriptError::new(format!(
                "the script used more than {} MiB of memory while {doing}",
                self.limits.memory / (1024 * 1024)
            ));
            return Err(self.fail(err));
        }
        result.map_err(|e| {
            let err = self.explain(&e, limit, doing);
            self.fail(err)
        })
    }

    fn fail(&mut self, e: ScriptError) -> ScriptError {
        self.failed = Some(e.clone());
        e
    }

    fn explain(&mut self, e: &wasmtime::Error, limit: Duration, doing: &str) -> ScriptError {
        match e.downcast_ref::<Trap>() {
            Some(Trap::Interrupt) => ScriptError::new(format!(
                "the script took longer than {} ms while {doing}",
                limit.as_millis()
            )),
            Some(Trap::StackOverflow) => {
                ScriptError::new(format!("the script ran out of stack while {doing}"))
            }
            Some(trap) => match self.panic_message() {
                Some(msg) => ScriptError::new(format!("the script panicked while {doing}: {msg}")),
                None => ScriptError::new(format!("the script crashed while {doing}: {trap}")),
            },
            None => ScriptError::new(format!("the script failed while {doing}: {e}")),
        }
    }

    /// The SDK's panic message, if the script left one.
    fn panic_message(&mut self) -> Option<String> {
        let exports = self.exports.as_ref()?;
        let f = exports.panic_message.clone()?;
        let memory = exports.memory;
        let at = self
            .engine
            .0
            .watchdog
            .call(&mut self.store, self.limits.call_time, |store| {
                f.call(store, ())
            })?
            .ok()? as usize;
        if at == 0 {
            return None;
        }
        let data = memory.data(&self.store);
        let (len, rest) = data.get(at..)?.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        let text = rest.get(..len.min(1000))?;
        Some(String::from_utf8_lossy(text).into_owned())
    }
}

/// A script's character code as a cell character. 0 (memory never
/// written) is a blank cell.
fn to_char(code: u32) -> char {
    if code == 0 {
        return ' ';
    }
    if (0x20..0x7f).contains(&code) {
        return code as u8 as char;
    }
    match char::from_u32(code) {
        Some(c) if check_cell_char(c).is_ok() => c,
        _ => REPLACEMENT,
    }
}

#[cfg(test)]
mod tests;
