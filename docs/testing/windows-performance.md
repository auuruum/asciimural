# Wallpaper performance and power (#51)

Use a release build, not a debug build or an open manager. **Native results
are pending on both Windows 10 1809+ and Windows 11.** The [Linux comparison
and automated evidence](../performance.md#milestone-19-linux-regression-check)
do not measure the Windows desktop.

## Set up one scratch profile

On each test PC, extract the x64 portable artifact for the SHA under test to
an empty writable directory. For a local release build, copy the executable
there and create an empty `portable.flag` beside it. Keep the marker beside
`asciimural.exe` for the whole run.
Compare two builds by using two fresh copies, never both daemons at once.
Stop any existing wallpaper daemon by choice before starting; portable mode
isolates data and IPC but cannot take over desktop ownership. Do not change
login startup, PATH, the Windows wallpaper or OS security settings. Record
the SHA and package hash, Windows build, classic/raised Explorer layout (if
known), CPU, GPUs and driver versions, power plan and each display's
resolution, scaling and refresh rate. Use extended (not mirrored) displays.

In each PowerShell terminal set `$exe` to the **absolute path of this
portable executable**; do not resolve it via PATH. In the first terminal
make a new results directory outside the package, set `$run` to its absolute
path, and save the following as `config.toml` there (UTF-8 without a BOM).

```toml
renderer = "auto"
gpu = "auto"

[playback]
fps_cap = 60
save_battery = true
pause_behind_fullscreen = true

[mouse]
mode = "off"

[system]
tray = false

[screens.default]
wallpaper = "moon"
fit = "fill"
character_size = 12
effects = []
```

```powershell
$env:RUST_LOG = 'asciimural_daemon=debug,asciimural_platform=info'
& $exe daemon --config (Join-Path $run 'config.toml') 2> (Join-Path $run 'daemon.log')
```

Use the second terminal for `& $exe status` and `& $exe resources --json`.
Check that the reported outputs and wallpaper match the case and that no
manager is running. Save the actual config for each run. For steady-state
comparisons, restart the scratch daemon between cases (using `& $exe quit`
and waiting for it to exit), or explicitly note when measuring a live
switch. Do not start a build or change settings during the sample. Minimize
terminals before sampling fullscreen, and keep the pointer still unless the
case says otherwise. Stop the daemon with `& $exe quit` when done. Restore
any changed display/power setup and resume the original profile if needed.

## Release workloads

Run the steady cases on a single 1920×1080 display and on a single
3840×2160 display at the same refresh rate if possible. Repeat on two
extended displays, ideally one of each. Use the actual pixel dimensions
from `status` and do not call a scaled 1080p output 4K. Record untested
combinations. For each stable phase give it 15 s to settle, then collect a
minute of data. Repeat three times on the same hardware; report the median
and range, not a single lucky run. When comparing revisions, alternate the
order. The previous Windows build must have a live backend; `main` before
#19 is not a native Windows baseline.

| Phase | Change from scratch config | Expected observation |
| --- | --- | --- |
| Static startup/idle | `moon`, `auto`; repeat `cpu` and `gpu` | One initial picture per view, then 0 FPS once settled. No hardware adapter in `cpu`, and `auto` doesn't need one for Moon. Explicit `gpu` can keep its allocation while idle. Resize once: repaint, then idle. |
| Light frame animation | `fire`, native 12 FPS; try `auto`, `cpu`, `gpu` | Per-screen submissions are paced and no faster than 12 FPS on average. Record whether `auto` stayed on CPU; do not assume it on slower machines. |
| Script grid | `wallpaper` is the absolute path to the matching checkout's `examples/scripts/planet.asc` (use a TOML single-quoted string for a Windows path); test at 12 px/30 FPS and 6 px/60 FPS, with `cpu`, `auto`, `gpu` | Compare cost and submitted FPS at both densities. Only if CPU draw cost exceeds 2% of one core over 3 s should `auto` promote. If promoted, pause all screens for at least 40 s, confirm the last idle GPU view releases its device, then resume; record the transitions. |
| Shader grid | Built-in `planet`, at 12 px/30 FPS and 6 px/30 FPS; try `auto`, `gpu`, `cpu` | Record hardware/API or WARP, target and actual rates, frame timings and any heavy/slow/error warnings. `cpu` requires software compute, `gpu` requires hardware. Do not compare a fallback or error wallpaper to successful hardware playback. |
| Independent outputs | On two screens use `[screens."NAME"]` with the exact key shown by `status`. 1080p: `fire` on CPU; 4K: `planet` on GPU. Then make the 1080p screen `moon` | The active screen keeps its own rate/adapter while the static one settles to zero. Do not use a temporary name with an assignment warning. |

Use `fit = "fill"` for the fixed-size art. The `character_size` values
specify glyph size for script/shader grids, not the number of columns or
rows of fixed art. Record actual resolution and the selected size. Use a
repeatable window arrangement and note any terminal that partially obscures
the desktop.

### Battery, coverage and recovery (owner desktop checks)

- **Battery/caps:** on two screens use `fire`, `fps = 30`, `renderer = "cpu"`,
  and give the second screen `fps = 6`. Capture AC, unplugged, then AC
  again, allowing the 10 s power poll plus the sampling settle time. Look
  for the logged power change. The fast screen caps at 10 FPS on battery;
  the 6 FPS screen must not speed up. Repeat with `fps_cap = 8`, then with
  `save_battery = false` and `fps_cap = 60` as a control. Compare actual
  rates with bounds, not exact one-second readings. On a hybrid laptop
  repeat light CPU/auto idle on battery without the manager, diagnostics or
  GPU probes; separately use the machine's non-waking power-state telemetry
  if available. An empty daemon adapter or 0% GPU load doesn't prove the
  discrete GPU slept. If the machine can't report this safely, mark unknown.
- **Coverage:** hold the same animation on both outputs. Measure uncovered,
  then fullscreen a known opaque game/video on just one output. After
  detection, the covered view should show 0 FPS while the other continues.
  Record whether `status` says covered, the fullscreen mode, and which
  output had focus. Leave fullscreen; expect paced resume, not catch-up.
  A maximized or transparent window alone must not trigger coverage. Repeat
  with `pause_behind_fullscreen = false` and document any compositor-driven
  throttling separately. See [coverage limits](../adr/0034-windows-fullscreen-detection.md).
- **Lock, sleep and display-off:** repeat each transition with one static
  and one animated output. Record event times and daemon logs, not wall-clock
  CPU averages across sleep. There must be no continuous submissions on a
  suspended session. On unlock/wake verify the display assignments and
  renderer, one static repaint as needed, and no animation burst. Repeat
  with manual pause already on; it must survive. If a remaining window
  covers a screen, that screen still must not resume. Do not infer a
  per-panel state from a session-wide power event.
- **Explorer and topology:** run `moon` on one display and a hardware
  `planet` on the other. Follow the [Explorer recovery checklist](../platforms.md#explorer-recovery-25-native-verification-pending),
  then repeat during monitor replug or resize. Record steady state before,
  time of the event, any `desktop_error` from `status`, recovery time and
  after-state. Verify IPC and unchanged daemon PID, no duplicate windows,
  correct adapters/assignments and no spin during an outage. If the owner
  also observes a graphics-driver reset, record bounded retries, fallback
  and unaffected outputs separately per [graphics recovery](../adr/0031-graphics-recovery.md).
  Don't force a GPU hang or change driver timeout settings to induce one.
- **Adapter preference:** on hybrid hardware run the same shader on each
  output with `gpu = "auto"`, `"power-saving"`, `"high-performance"`, and
  `"EXACT GPU NAME"` (no prefix). Check the selected adapter/API/kind *per screen*,
  not only the configured choice. `auto` and power saving favor compatible
  low-power hardware; high performance favors discrete. A named missing or
  incompatible adapter must be explained (explicit `gpu`: no class switch;
  `auto`: per-screen fallback). An external output wired to a discrete GPU
  can prevent a low-power path; record topology and the diagnostic. Run
  DirectX 12 and, if compatible, Vulkan as separate observations. `WGPU_BACKEND`
  can filter the APIs for an additional run; leave it unset for defaults.

### Shader budgets (offscreen, run separately)

Using the sources at the artifact’s SHA, stop the daemon and run
`check` on `examples/shaders/fire.asc` and `examples/shaders/planet.asc`. Write outputs
to the scratch folder. Record the JSON cost verdict and exit status; e.g.

```powershell
& $exe check $planetSource --adapter software --json --out (Join-Path $run 'planet-warp')
$LASTEXITCODE
& $exe check $planetSource --adapter gpu --json --out (Join-Path $run 'planet-gpu')
$LASTEXITCODE
```

Use the absolute `.asc` path for `$planetSource`, and repeat with Fire.
The reference is 1920×1080 at 12 px and the wallpaper's FPS: **2 ms/frame**
GPU and **5% of one core** on software. `--adapter software` avoids hardware;
`--adapter gpu` requires a hardware adapter for the previews but can still
report the software cost. Read the actual measured entries; an unavailable
counter or adapter is not a pass. Exit 2 means over budget, exit 1 is an
invalid or failed check. Do not force any over-budget shader onto a user's
desktop. Runtime guard escalation and isolation use the automated Host test
with injected costs, not a deliberately hostile shader. Only look at the
produced offscreen PNGs, never a screenshot of the desktop.

## Capture and report

In the second PowerShell terminal, set `$run` to the same results directory.
This sample code writes six timestamped snapshots, ten seconds apart plus
query time. Choose a new, simple file stem for each stable phase. For
transitions, timestamp the action and use `status` and the daemon log to
capture short events; polling can miss them.

```powershell
function Save-Phase([string]$name) {
    $dest = Join-Path $run "$name.jsonl"
    if (Test-Path -LiteralPath $dest) { throw "Already exists: $dest" }
    for ($i = 0; $i -lt 6; $i++) {
        $now = [DateTimeOffset]::UtcNow.ToString('o')
        $json = & $exe resources --json
        if ($LASTEXITCODE -ne 0) { throw "resources failed: $LASTEXITCODE" }
        $sample = ($json -join "`n") | ConvertFrom-Json
        $daemonPid = $sample.daemon.daemon.pid
        $engines = @()
        $engineState = 'unavailable'
        try {
            $engines = @(Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine `
                -ErrorAction Stop | Where-Object { $_.Name -like "pid_${daemonPid}_*" } |
                Select-Object Name, UtilizationPercentage)
            $engineState = if ($engines.Count) { 'measured' } else { 'no PID instances' }
        } catch { Write-Warning 'Windows GPU engine counters unavailable' }
        @{utc = $now; resources = $sample; gpu_engine_state = $engineState; gpu_engines = $engines} |
            ConvertTo-Json -Depth 20 -Compress | Add-Content -LiteralPath $dest -Encoding UTF8
        if ($i -lt 5) { Start-Sleep -Seconds 10 }
    }
}
Save-Phase '1080p-moon-auto-ac-1'
```

- Report `resources.daemon.daemon.cpu_percent` (**one core**, all daemon
  threads; can exceed 100), `memory_bytes` (working set, convert to MiB),
  `video` (DXGI local/non-local measured bytes by adapter), and for each
  `resources.daemon.screens[]` report `renderer`, `adapter`, `fps`,
  `fps_target`, `frame_cpu_ms`, `frame_gpu_ms` and any `heavy`/warning.
  Take `status` as well for dimensions, coverage and failures. Don't add
  estimates to driver totals. Initial or missing samples are not zero.
- FPS is successful **submissions** in a short rolling window (~2 s), not
  actual scan-out or unique images displayed. A sustained 0 FPS plus no
  damage/recovery indicates idle; exact suppression is verified by Host
  submission-count tests. A transient 0 or a single sample over a cap
  doesn't prove idle or a pacing problem. Record missed frames/jitter
  separately from the cap.
- GPU engine percentages are Windows' sampled GPU activity for the daemon
  PID, per engine/adapter instance. Keep the instances separate (don't sum
  engines to obtain a GPU-wide percentage); they don't include DWM, the
  game, and GPU work attributed to other processes. If they're absent, mark
  unavailable, or use Task Manager's **Details** GPU/GPU engine columns
  filtered to the daemon PID and record the changed method. WARP may be
  busy on CPU without a corresponding hardware engine. Memory and shader
  frame time do not measure utilization or energy.
- Probes, logging, a visible manager, the power plan and other programs can
  change the result. For a quiet idle control take before/after process CPU
  time with `Get-Process -Id <daemon-pid>` and a stopwatch over 60 s without
  `resources`, the manager or GPU counter polling. Divide the increase in
  `CPU` seconds by elapsed wall seconds and multiply by 100. Do not use
  Task Manager's machine-wide CPU percentage as one-core utilization.
- Record each phase as `SHA / OS+driver / screens / config / phase / actual
  renderer+adapter / median and range FPS, CPU, RSS, local/non-local GPU
  memory, per-engine GPU utilization / warnings / limitations`. Mark
  skipped, failed and unavailable explicitly. Keep raw samples locally;
  review logs and settings for private paths before sharing. Send numbers
  and timestamps, not screenshots.

## Remaining checks by platform

- **Windows x64:** run `cargo test --locked --release -p asciimural-platform
  windows::native::tests -- --nocapture` for the simulated Host cases,
  including exact idle submission counts, independently paced displays,
  preference/fallback, and retry bounds. Record actual WARP and hardware
  cases separately from fakes or skips. Run the workload matrix above on
  Windows 11 and separately on Windows 10 1809+ when available. Neither a
  headless Linux run nor Windows CI verifies an Explorer desktop.
- **Linux:** see the [real-desktop procedure](../performance.md#how-to-measure)
  for the Wayland comparison, including the native Vulkan adapter. Do not
  treat its results as X11 results; there is no live X11 backend yet.
- **macOS:** run the shared tests on a native runner with Metal, including
  `ASCIIMURAL_REQUIRE_GPU_TEST=hardware WGPU_BACKEND=metal cargo test --locked
  --release -p asciimural-render-gpu -p asciimural-shader -- --nocapture`.
  There is no live macOS backend or software shader adapter to measure.
