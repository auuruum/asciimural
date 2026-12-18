# Offline diagnostics

Run `asciimural doctor` for a readable report, or
`asciimural doctor --json` for automation. Run the executable for the copy
you want to check: an installed copy inspects the installed profile, and a
copy with `portable.flag` inspects its own profile, not the current working
directory.

In the app, open **Settings → Run diagnostics** even if playback is offline
or `config.toml` is broken. Use **Show native checks** to expand desktop,
graphics and login details. Use **Copy report** to paste the sanitized text
into a bug report, or **Export report** to save and attach it. Export asks
for the full path to a new file in an existing folder; it does not overwrite.
Copy and export contain the same readable report as `asciimural doctor`,
including the collapsed checks, not other messages shown in Settings.

Doctor does not start the app or daemon, create missing files or
directories, try writing to test permissions, fix settings, or make
Internet requests. It reads local profile metadata and settings and, if
the daemon is available, sends one read-only status request over
[local IPC](ipc.md). Connection and reply share a two-second budget. The
settings read is capped at 128 KiB plus one byte to detect oversized
files; system filesystem calls are subject to OS and filesystem latency.
It does not load wallpapers. A successful read does not prove that the
profile can be written.

Doctor also runs short-lived **read-only probes of the same executable** for
native desktop/display evidence, graphics enumeration and installed login
registration. They run concurrently, each with a two-second reply budget;
raw native stdout is not forwarded, and stderr is discarded. A stalled probe
is terminated without canceling the other checks. These are not daemon
processes. They don't acquire desktop ownership, prepare an Explorer host,
create wallpaper surfaces, prompt for permissions or change login settings.

- **Wayland:** the local registry confirms `wlr-layer-shell`, `wl_compositor`
  and `wl_shm`. Doctor checks `wl_output` for a current mode. Compositor names
  are allowlisted hints from the session environment, not conclusions from
  arbitrary environment values. Doctor never reuses `WAYLAND_SOCKET`.
- **X11:** doctor checks a local Unix X11 connection, EWMH window manager and
  active RandR 1.5 monitors where available. Nonlocal/forwarded displays are
  not contacted, and a working X server does not make live X11 wallpapers
  supported. An X11 connection can also be to Xwayland.
- **Windows:** doctor checks the window station, session state, read access to
  the input desktop, and active display paths. It only inspects the existing
  classic or raised Explorer layout. A missing slot is not proof of an
  unsupported shell: Explorer may not have prepared it yet.
- **macOS:** doctor looks for a WindowServer session and active Core Graphics
  displays, without capturing the screen or asking for Accessibility or
  Screen Recording access. Live wallpaper and managed start at login are
  not implemented. Run from a GUI-session Terminal if checking over SSH
  yields no session evidence.

GPU enumeration is headless (Vulkan/OpenGL on Linux, DirectX 12/Vulkan on
Windows, Metal on macOS) and respects `WGPU_BACKEND`. It can wake a GPU.
Adapter and compute-capability evidence does not establish that device
creation, WGSL execution, or presentation to any display works. Doctor checks
whether enumeration can find a saved named GPU, without exporting the name. Ordinary CPU offline rendering needs no GPU; a software
compute adapter is a separate capability. No display names or topology,
adapter names, driver errors, or login commands appear in a report.

Login detection checks Windows's owned Run value and Startup approval, or the
Linux user's XDG entry and graphical-session systemd enable link. Finding a
registration does not prove it will execute. Doctor does not inspect manual
shell/compositor launch hooks, check service state or inspect an installed
copy's login registration from portable mode.

## Report format (version 1)

The JSON object contains only `version` (integer), `os` and `arch` (Rust
target names, such as `windows` and `x86_64`), and `checks` (array). Each
check has `id`, `state`, `severity` and `summary` strings, and a
`suggestion` string or `null`. Summaries and suggestions are fixed guidance,
not interpolated diagnostics. Reports omit paths, usernames, command
lines, settings values and contents, wallpaper names and sources, raw
errors, and the daemon's status payload.

| Stable check ID | What it checks | Possible states |
|---|---|---|
| `profile` | Resolves installed or portable settings, library and endpoint together | `ok`, `unavailable` |
| `config` | Reads the bounded UTF-8 settings file and validates it with the daemon's parser | `ok`, `missing`, `invalid`, `unavailable` |
| `library` | Checks whether the wallpaper directory can be read, not whether its wallpapers load | `ok`, `missing`, `unavailable` |
| `ipc` | Checks whether the local peer answers a compatible status request | `ok`, `offline`, `incompatible`, `unavailable` |
| `session` | Local Wayland, X11, Windows or macOS session evidence | `ok`, `missing`, `unavailable`, `failed`, `denied`, `timed_out` |
| `compositor`, `desktop_host` | Compositor/shell identification and existing wallpaper host capability | `ok`, `missing`, `unsupported`, `unavailable`, `failed`, `denied`, `timed_out` |
| `displays`, `desktop_access` | Active displays and read-only access to the desktop session | `ok`, `missing`, `unavailable`, `failed`, `denied`, `timed_out` |
| `renderer_cpu` | Built-in offline grid rendering | `ok` |
| `renderer_gpu`, `renderer_shader` | Hardware candidate for GPU presentation, or adapter advertising shader compute | `ok` (compute evidence only), `missing`, `unavailable`, `failed`, `denied`, `timed_out` |
| `adapter_hardware`, `adapter_software` | Enumerated adapter classes across the checked APIs | `ok`, `missing`, `unavailable`, `failed`, `denied`, `timed_out` |
| `adapter_preferred` | Whether an enumerated hardware adapter matches a saved named GPU, if configured | `ok`, `missing`, `unavailable`, `failed`, `denied`, `timed_out` |
| `adapter_vulkan`, `adapter_gl`, `adapter_dx12`, `adapter_metal` | Adapter classes found per API, when that API is checked on this OS and the probe answers | `ok`, `missing`, `unavailable` |
| `login` | Start-at-login registration, support and permissions | `ok`, `missing`, `unsupported`, `unavailable`, `failed`, `denied`, `timed_out` |

`unsupported` means a feature is known not to be available with this backend
or copy. `missing` records an absent prerequisite or registration;
`unavailable` means the probe cannot establish the result. `failed` records
an actual query error, `denied` an access or approval problem, and `timed_out`
an expired probe budget. The human report shows the same state and guidance.

- `info`: a successful or informational observation, a fresh profile with
  missing settings or library, or an offline daemon. Offline is normal for
  authoring. State and severity are independent; `unavailable` is not a pass.
- `warning`: missing desktop prerequisites, an unsupported live backend,
  limited evidence, permission issues, or failed or stalled probes.
- `error`: the profile could not be resolved, settings are invalid, or the
  daemon speaks an incompatible IPC version.

Exit status is **0** when the report has no error checks (warnings alone
do not fail), **1** when a check has severity `error` or the command cannot
produce a report, and **2** for invalid CLI usage. These rules apply to
both formats.

Use `version`, `id`, `state` and `severity` in tools rather than the
wording or check order. Version 1 accepts additive fields, check IDs and states;
consumers should treat unfamiliar states as unknown, not as success. Breaking
schema or exit semantics require a new report version, independent of the
daemon IPC version.
