//! Hyprland's IPC sockets: which monitors a fullscreen app covers, and where
//! the cursor is (for `mouse.mode = "everywhere"`).
//!
//! - `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`
//!   answers one request per connection (`j/monitors`, `cursorpos`).
//! - `.socket2.sock` streams events, one `name>>data` line each.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

/// How long a request may take before it is abandoned.
const TIMEOUT: Duration = Duration::from_millis(200);

/// Events after which the set of covered monitors may have changed.
const RELEVANT: &[&str] = &[
    "fullscreen",
    "workspace",
    "workspacev2",
    "focusedmon",
    "focusedmonv2",
    "openwindow",
    "closewindow",
    "movewindow",
    "movewindowv2",
    "activespecial",
    "activespecialv2",
    "monitoradded",
    "monitoraddedv2",
    "monitorremoved",
    "monitorremovedv2",
    "minimized",
];

pub struct Hyprland {
    dir: PathBuf,
}

impl Hyprland {
    /// Connects to the Hyprland instance this process runs under, if any.
    pub fn detect() -> Option<Hyprland> {
        let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let dir = PathBuf::from(runtime).join("hypr").join(sig);
        dir.join(".socket.sock")
            .exists()
            .then_some(Hyprland { dir })
    }

    fn request(&self, what: &str) -> io::Result<String> {
        let mut s = UnixStream::connect(self.dir.join(".socket.sock"))?;
        s.set_read_timeout(Some(TIMEOUT))?;
        s.set_write_timeout(Some(TIMEOUT))?;
        s.write_all(what.as_bytes())?;
        let mut out = String::new();
        s.read_to_string(&mut out)?;
        Ok(out)
    }

    fn json(&self, what: &str) -> io::Result<Value> {
        serde_json::from_str(&self.request(what)?).map_err(io::Error::other)
    }

    /// The cursor in layout coordinates.
    pub fn cursor(&self) -> Option<(f32, f32)> {
        let out = self.request("cursorpos").ok()?;
        let (x, y) = out.trim().split_once(',')?;
        Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
    }

    /// Names of the monitors a fullscreen window covers right now.
    pub fn covered_monitors(&self) -> io::Result<Vec<String>> {
        let monitors = self.json("j/monitors")?;
        let clients = self.json("j/clients")?;
        Ok(covered(&monitors, &clients))
    }

    /// The event stream, non-blocking.
    pub fn events(&self) -> io::Result<UnixStream> {
        let s = UnixStream::connect(self.dir.join(".socket2.sock"))?;
        s.set_nonblocking(true)?;
        Ok(s)
    }
}

/// Whether the event line `name>>data` can change what is covered.
pub fn relevant(line: &str) -> bool {
    let name = line.split_once(">>").map_or(line, |(n, _)| n);
    RELEVANT.contains(&name)
}

/// Monitors showing a workspace with a mapped, visible, fullscreen window.
/// `fullscreen` is a bit set: 1 = maximized, 2 = fullscreen.
fn covered(monitors: &Value, clients: &Value) -> Vec<String> {
    let (Some(monitors), Some(clients)) = (monitors.as_array(), clients.as_array()) else {
        return Vec::new();
    };
    let ws = |v: &Value| v.get("id").and_then(Value::as_i64).filter(|&id| id != 0);
    monitors
        .iter()
        .filter(|m| {
            let id = m.get("id").and_then(Value::as_i64);
            let shown: Vec<i64> = [m.get("activeWorkspace"), m.get("specialWorkspace")]
                .into_iter()
                .flatten()
                .filter_map(ws)
                .collect();
            clients.iter().any(|c| {
                let full = c.get("fullscreen").and_then(Value::as_i64).unwrap_or(0) & 2 != 0;
                let mapped = c.get("mapped").and_then(Value::as_bool).unwrap_or(true);
                let hidden = c.get("hidden").and_then(Value::as_bool).unwrap_or(false);
                let on_ws = c
                    .get("workspace")
                    .and_then(ws)
                    .is_some_and(|w| shown.contains(&w));
                let on_mon = c.get("monitor").and_then(Value::as_i64) == id;
                full && mapped && !hidden && on_ws && on_mon
            })
        })
        .filter_map(|m| m.get("name").and_then(Value::as_str).map(String::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn monitors() -> Value {
        json!([
            {"id": 0, "name": "DP-1", "activeWorkspace": {"id": 2}, "specialWorkspace": {"id": 0}},
            {"id": 1, "name": "DP-2", "activeWorkspace": {"id": 4}, "specialWorkspace": {"id": 0}},
            {"id": 2, "name": "HDMI-A-1", "activeWorkspace": {"id": 7}, "specialWorkspace": {"id": -98}}
        ])
    }

    fn client(mon: i64, ws: i64, fullscreen: i64) -> Value {
        json!({"monitor": mon, "workspace": {"id": ws}, "fullscreen": fullscreen,
               "mapped": true, "hidden": false})
    }

    #[test]
    fn only_fullscreen_on_a_shown_workspace_covers() {
        let clients = json!([
            client(0, 2, 2),   // fullscreen, shown: covers DP-1
            client(1, 3, 2),   // fullscreen on a hidden workspace
            client(1, 4, 1),   // maximized only
            client(2, -98, 3), // fullscreen + maximized in a shown special workspace
        ]);
        assert_eq!(covered(&monitors(), &clients), ["DP-1", "HDMI-A-1"]);
    }

    #[test]
    fn nothing_fullscreen_covers_nothing() {
        let clients = json!([client(0, 2, 0), client(1, 4, 0)]);
        assert!(covered(&monitors(), &clients).is_empty());
        assert!(covered(&json!({}), &json!(null)).is_empty());
    }

    #[test]
    fn relevant_events() {
        assert!(relevant("fullscreen>>1"));
        assert!(relevant("workspacev2>>2,2"));
        assert!(!relevant("activewindow>>kitty,~"));
        assert!(!relevant("garbage"));
    }
}
