//! Messages between the daemon and its clients (the app and the CLI).
//!
//! Transport: a Unix socket on Linux and macOS, a named pipe on Windows.
//! Encoding: one JSON object per line, each carrying the protocol version.
//! The messages arrive in milestone 5 (`feat/ipc-cli`).

/// Version of the IPC protocol. Bumped on every incompatible change.
pub const PROTOCOL_VERSION: u32 = 1;
