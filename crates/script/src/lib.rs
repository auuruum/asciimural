//! The wasmtime host that runs script wallpapers in a sandbox: no WASI, only
//! the host API, a memory cap and a per-frame time limit.
//!
//! Arrives in milestone 3 (`feat/scripts`).
