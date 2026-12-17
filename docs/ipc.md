# Local IPC protocol (version 3)

The CLI and app use `asciimural-ipc`. The daemon owns the screens and
writes settings; closing a client never stops the wallpaper.

## Endpoint and framing

- Linux and macOS: `ipc.sock` in `$XDG_RUNTIME_DIR/asciimural` when the OS
  provides a runtime directory, otherwise `/tmp/asciimural-<effective uid>`.
  The directory must be owned by the daemon user with mode `0700`. Both
  ends check peer credentials. The daemon locks the directory's `daemon.lock`
  and reclaims a socket only if its owner matches and connection is refused.
- Windows: a local-only named pipe whose name includes the current user SID
  and a hash of the runtime path. Only that SID can open the pipe. Windows
  releases the endpoint when the last instance closes. The transport is
  implemented and tested independently of the Windows wallpaper backend.
- The GUI holds a separate `app.lock` in the same runtime directory. It does
  not need the daemon to be running. Do not remove the lock file; the OS
  releases the lock when the GUI exits. Tray Quit writes an empty `app.quit`
  file in the private directory before it broadcasts `quit`, so the current
  window can observe it even between subscriptions, after the listener
  closes or the daemon restarts. Nothing writes it later, so a window opened
  after that one exits isn't closed by it. Only a new window that acquires
  `app.lock` clears the file; an entry that isn't a file is ignored.
  The additive `quit` request uses the same marker/event ordering even when
  no tray is available. The CLI also marks Quit for an offline manager if the
  daemon is genuinely absent; busy/denied/incompatible endpoints remain errors.
- Repeated no-argument launches queue a coalesced `app.activate` request in
  this private directory rather than contacting the daemon. A native file
  watcher restores the existing viewport without periodic wakeups. The
  bounded launcher token is forwarded to xdg-activation on Wayland; Windows
  grants the owning process foreground permission where allowed. OS focus
  policy can decline activation. These signals never cross profiles.
- These are the installed endpoints. A portable copy uses a separate
  private runtime directory under the OS runtime location, keyed to its
  executable directory. The state that travels with the copy is in its
  own `data/` folder; socket and app lock paths need not travel with it.
- For tests set `ASCIIMURAL_RUNTIME_DIR` to the same **absolute** scratch
  path for clients and daemon. Installed mode uses it directly; portable
  mode derives a private sibling from the override and the copy's path.
  If a Unix socket path would be too long, the same portable key selects a
  short private directory under `/tmp` instead. Use `daemon --config` with
  a scratch config too. The IPC override does not bypass desktop ownership.
- Each message is one UTF-8 JSON object, terminated by LF (CRLF is accepted).
  A line is at most 1 MiB, excluding LF. Requests carry a `version`, an
  unsigned 64-bit `id`, and a `request` string. Every reply carries the
  daemon's `version`. The reply `id` echoes the request, or is `null` for
  events and errors that couldn't be matched to a request. Version mismatch
  is rejected even when the request name isn't known to this daemon.
- Send one request at a time per connection. Incomplete/idle request reads,
  blocked writes, and outstanding commands have deadlines. The server bounds
  connections and pending work; try again later on `busy`. If a write request
  times out, check the current state before retrying: it may have committed.

```jsonl
{"version":3,"id":1,"request":"set","wallpaper":"moon","screen":"DP-1"}
{"version":3,"id":1,"message":"response","response":{"kind":"ok"}}
{"version":3,"id":2,"request":"set","wallpaper":"moon","screen":"DP-99"}
{"version":3,"id":2,"message":"error","error":{"code":"unknown_screen","detail":"no connected screen named \"DP-99\"; use `asciimural status`"}}
```

Application errors don't close the request connection. Invalid framing,
invalid messages, incompatible versions, or a full listener may produce a
terminal error and close it. Machine-readable codes are `protocol`,
`version`, `busy`, `invalid_wallpaper`, `unknown_screen`, `invalid_settings`,
`settings_conflict`, `io`, and `unavailable`.

## Requests

| `request` | Additional fields | Successful `response.kind` |
|---|---|---|
| `set` | `wallpaper`: built-in name, unique library title, or absolute/`~/` path; `screen`: connected name, omitted or `null` for all screens; `checked` (optional): the revision of the file the client checked; refused with `invalid_wallpaper` if the file changed since | `ok` |
| `next` | — | `ok` |
| `pause`, `resume` | — | `ok` |
| `quit` | — | `ok`, then `quit` on subscribers; stops the owning manager/daemon, leaves settings and login preferences unchanged (additive in v3) |
| `list` | — | `library`, with `wallpapers`: array of `{name, wallpaper, builtin}`; `wallpaper` is the unambiguous selection |
| `status` | — | `status`, with `status`: current snapshot |
| `resources` | — | `resources`, with `resources`: [usage snapshot](#resources) |
| `get_settings` | — | `settings`, with `toml`: last good config text; `disk_error`: `null` or a diagnostic |
| `set_settings` | `expected`: exact text from `get_settings`; `toml`: complete replacement document | `ok` |
| `subscribe` | — | `status`, then pushed events on that connection |
| `source` | `wallpaper`: a selection on screen | `source`, with `text`: the file text of the version the daemon shows (the last one that loaded); `unavailable` for built-ins, other selections and files too large to send |

A revision is the 64-bit FNV-1a hash of the file's bytes as 16 lowercase
hex digits (`asciimural_daemon::revision`).

See [settings](config.md) for what persists. `set_settings` uses the config
parser and refuses to overwrite a changed or invalid file. Fetch settings
again and reconcile a `settings_conflict`; if the file is broken, fix it on
disk first. TOML documents are limited to 128 KiB. An acknowledged change
has been applied to the daemon (and written, for a persistent command); a
covered or paused screen may not show it until it draws again.

A status snapshot has `paused` and `screens`. An optional `desktop_error`
string explains why the daemon could not attach to part or all of the desktop.
During Explorer recovery, connected outputs can retain their assignments but
show no active renderer and zero FPS. The diagnostic clears once attachment
recovers. `desktop_error` is additive in v3; request a fresh snapshot for
changes without screen events.
A screen contains `id` (unique
until disconnect), `name`, `description`, `width` and `height` in pixels,
`area` (its place in the desktop's layout in logical coordinates, `{x, y,
width, height}`, or `null` when the desktop doesn't say), `refresh_mhz`
(refresh rate in millihertz, or `null`), `covered`, `renderer` (`cpu`, `gpu`, or `null` while no path is selected),
`fps`, and `wallpaper`. The latter is `null` before any frame is shown;
otherwise it has `selection` (the setting behind the displayed wallpaper),
`name` (the displayed wallpaper's title, or `error`), and `error` (boolean).
The configured `auto` preference is not a renderer. FPS counts successful
submissions over the last 2 to 2.25 seconds, in steps of 0.5;
skipped duplicate frames don't count. FPS reads zero while drawing is
paused and drops to zero when a static/idle screen stops presenting.

Two additive screen fields in v3 also travel in screen events. `primary`
(default false) designates the OS primary screen, first in a snapshot.
Clients following events should prefer it over insertion order. If absent
on all screens, use the first connected screen. An `assignment_warning`
string (default absent) means `name` is a temporary label, not a settings
key. Use defaults, show the warning, and do not target the label with
`set` (returns `unknown_screen`). Global `set` and `next` retain disconnected
Windows output assignments, including those hidden by mirroring.

Two more additive v3 fields say which GPU presents a screen. `gpu` is its
name with API and kind, as in `resources`. `gpu_problem` is why the screen
can't use the GPU it was set to use, and is kept while the screen draws on
the CPU instead. Either is absent when it doesn't apply, and from older
daemons. Changes arrive as `screen_changed`.

Version 2 adds `wallpaper.kind` (`static`, `frames`, `script`, `shader`, or
`null` on error), `wallpaper.warning` (diagnostic string or `null`), and
`screen.heavy` (`null` or `{reason, detail}`). Reasons: `software_no_gpu`,
`software_chosen`, `slow_shader`, `busy`. Changes arrive as
`wallpaper_changed` and `screen_changed`, respectively. Upgrade the daemon
and clients together. A successful file reload sends `wallpaper_changed`
even if the title and other public fields are unchanged; refresh the preview.
A rejected one sends it with `warning` set while the last working version
stays on screen, and `source` keeps returning the text of that version.
`next` skips library files that can't be shown.

## Resources

```jsonl
{"version":3,"id":3,"request":"resources"}
```

The `response.resources` object contains:

- `daemon`: `{pid, cpu_percent, memory_bytes, video_driver_bytes, video}`. CPU is a
  percentage of **one core** over roughly ten seconds (shorter at startup).
  CPU is null until a usable delta exists or when sampling fails; zero means
  measured idle. Memory is RSS (working set on Windows), or null when the
  OS does not provide it. `video_driver_bytes` is the local video memory
  that the OS or driver counts for this process (the sum over
  `video.adapters[].local`): 0 is measured, null means that any part of it
  is unknown.
  Version 3 changes CPU and memory from numbers to nullable values; version 2
  clients and daemons must be upgraded together.
- `daemon.video` (additive in v3, absent from older daemons): the
  measurement in detail, taken by the daemon about itself.
  - `state`: `measured`; `unsupported` (can't be measured from here, now or
    later); or `unavailable` (failed this time, or the driver lacks the
    counter). `detail` says why, for people, unless it is `measured`.
  - `adapters`: one entry per adapter the process holds memory on, however
    many devices, APIs and screens share it; empty with `measured` means
    none. Each has `id` (stable until the computer restarts; not for
    settings), `name`, `source` (`dxgi`, `drm`, `nvml` or `metal`), `local`
    and `non_local`. Those are null when that counter is missing, else
    `{used_bytes, budget_bytes}`; the budget is null where the OS has none.
  - `local` is the adapter's own memory, or system memory on one without
    any; `non_local` is other system memory it uses.
- `gpu`, `software`: names of the open adapters, null when not open.
  `video_bytes`: the renderer's own **estimate**, including shared buffers
  once. It is part of what `daemon` measures; do not add the two.
- `screens`: entries with `id`, `name`, `wallpaper`, `renderer`, `heavy` as
  in status, plus `adapter`, `software` (boolean), `fps_target`, `fps`, `cpu_percent`,
  `frame_cpu_ms`, `frame_gpu_ms` (nullable; shader timestamps, or a timed
  frame per second on a GPU without them) and
  `video_bytes` (per-screen estimate, not the shared atlas; 0 on the GPU
  means nothing was drawn there yet). `adapter` (additive in v3) is what
  really draws the screen: `name`, `backend` (`dx12`, `vulkan`, `metal`,
  `gl`) and `kind` (`integrated`, `discrete`, `virtual`, `software`,
  `other`). It is absent when the CPU draws without one, while no path is
  selected, and from older daemons. Per-screen
  timings exclude the first draw after a wallpaper or renderer change, so
  adapter setup and pipeline compilation don't affect the runtime budget.
  They cover only drawing since the screen last stopped (paused, or nothing
  moving); a screen that isn't drawing reports no CPU.

The CLI's separate `resources --json` format has `resources: 2` (version 1
used non-null process CPU and memory),
`daemon_running`, `daemon` (the IPC resources object), `app` (array of
process measurements, like `daemon.daemon`), and `total` (`cpu_percent`,
`memory_bytes`, `video_bytes`, `video_partial`, `video_local_bytes`,
`video_non_local_bytes`). `video_bytes` falls back to the daemon's estimate
and leaves out an app without a measurement; `video_partial` is then true.
The last two are measurements only, null if any process lacks one. They,
`video` and `adapter` were added without a new version: ignore fields you
don't know. With no daemon, `daemon` and `total` are
null and the command exits 1. In snapshot mode a running app adds a ten
second CPU sample; `--watch` instead builds a rolling average. Total CPU or
memory is null if any included process lacks that sample.

The app is found through the identity it publishes while holding the app
lock (`app.pid` in the runtime directory: PID and OS start time), never by
scanning other processes. `app_state` is `none` (no app), `running`,
`exited` (the recorded process is gone, or its PID now belongs to another
process) or `unavailable` (it exists but the OS won't report it; `app` then
holds one entry with null CPU and memory). Windows and macOS tell only a
process itself about its video memory, so there the CLI reports the app's as
`unsupported` or `unavailable`, never its own; the app's Settings show it. `app_pid` is the recorded PID or
null. An exited app is absent from `app` rather than reported as idle.

## Subscription

`subscribe` switches that connection to a read-only event stream, starting
with a status snapshot from the same point as the event subscription. Use a
separate connection to send further requests. Every event looks like:

```jsonl
{"version":3,"id":null,"message":"event","event":{"kind":"fps","id":1,"fps":12.0}}
```

| `event.kind` | Other fields |
|---|---|
| `screen_added`, `screen_changed` | `screen` (screen description/state; use the `fps` events for the running rate) |
| `screen_removed` | `id` |
| `wallpaper_changed` | `id`, `wallpaper` |
| `renderer_changed` | `id`, `renderer` |
| `playback_changed` | `paused` |
| `quit` | none; the user chose Quit in the tray. Close the app instead of reconnecting. |
| `settings_changed` | `disk_error` (`null` on success); fetch updated text with `get_settings` |
| `fps` | `id`, `fps` (sampled once a second and only sent when it changes) |

Events aren't a log. The daemon drops a slow subscriber rather than queuing
unbounded events. On tray Quit, `quit` takes priority over queued updates
and the usual `busy` error for missed events. The daemon gives all accepted
sessions **two seconds total** to finish, including clients still sending
`subscribe`. Reconnect and subscribe again after other disconnects; the new
snapshot replaces prior state. Status reads and subscription sampling never
wake a sleeping compositor.
