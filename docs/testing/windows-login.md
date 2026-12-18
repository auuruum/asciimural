# Windows login startup (#31)

## Approved seams and limits

Per #19 Testing Decisions and #31 acceptance criteria, before tests:

- Shared login API over a simulated native registry boundary: enable, repeat,
  disable, stale/foreign entries, quoted Unicode/spaced paths, portable refusal,
  and native read/write failures. Does not verify Windows sign-in scheduling,
  registry ACLs, native value decoding/StartupApproved layout, or actual console
  behavior. Malformed-value tests cover policy, not the Win32 adapter's decoding.
- Existing fixed-state App / frozen preview / offscreen harness: Settings
  off/on, portable, conflict and failure presentation. No real user registry,
  startup or settings are modified. Does not verify native focus or sign-in.
- Binary/console integration and Windows MSVC lint: preserve CLI dispatch and
  console policy. Compilation is not a Windows client desktop test.

Linux's existing systemd/XDG behavior and macOS's explicit unsupported state
must remain unchanged. No rendering hot path is changed, so no renderer/FPS
benchmark is applicable to this ticket. Windows rechecks login state at most
once per second while Settings is visible, not during wallpaper playback.

## Native checklist (not yet run)

Use a disposable standard-user account/VM, not a real user's registry, startup
or settings. Run separately on Windows 10 1809+ and Windows 11 (before and after
24H2 where available); identify the tested SHA/build. No desktop screenshots.

1. Install the tested non-portable executable in a spaced, Unicode directory.
   Open Settings: Start at login is off. Close/reopen; no registration appears.
2. Enable, enable again from another manager/tray/installer using the shared API:
   exactly one per-user Run value; no machine writes, UAC, immediate daemon
   start or manager launch. Inspect the literal quoted command, then sign out/in.
3. Confirm one daemon, correct profile/wallpapers, no manager and no lingering
   console. Check logs/process counts, including delayed startup. Older Windows
   may briefly flash a newly allocated console before it is released.
4. Open the manager while playback runs: no duplicate daemon. Quit does not
   change login registration. Disable: playback is unaffected; after re-login
   neither manager nor daemon starts. Repeat disable is harmless.
5. In this disposable account only, seed a stale/foreign command or malformed
   value under the same name and unrelated values next to it. Settings explains
   the conflict; both enabling and disabling preserve all foreign data. Restore
   the account after testing. Read/write denial is surfaced, not shown as success.
6. Disable the entry using Windows Startup Apps/Task Manager. Settings must not
   claim effective startup is on or silently bypass that choice. Re-enable there
   and verify Settings refreshes. Repeat with manager open/offline/invalid config.
7. Place a portable copy beside the installation: its switch is disabled, it
   never reads/changes installed startup, and offline authoring remains isolated.
8. Check ordinary terminal `daemon`/CLI still waits and retains its shell console,
   output and exit codes. A second `daemon --login` cannot acquire the existing
   endpoint or desktop ownership. Use bounded scratch runs, never another profile's
   production daemon. #21's console/shell tests cover the existing contracts.
9. Linux regression: systemd/XDG startup selection remains unchanged; macOS still
   gives its explicit unsupported result. Existing per-platform CI remains required.

## API contract and reusable integration

`asciimural_platform::login::WindowsStartup` owns the command/ownership policy;
`system_state` is read-only and `set_system` is the explicit Windows mutation.
Both Settings and future tray/installer callers must pass the centrally resolved
profile's portable flag and the absolute executable path. The stable native
value is `RUN_VALUE` under `RUN_KEY`; never copy a foreign command or enumerate
and delete other values. Cooperating mutations are serialized and bounded.
The adapter never rewrites Windows' StartupApproved data. A blocked registration
remains removable: Settings shows its registration switch on with an explicit
Windows-disabled hint, not a claim that execution will succeed.

API sources consulted: Microsoft's [Run/RunOnce contract and 260-character
limit](https://learn.microsoft.com/windows/win32/setupapi/run-and-runonce-registry-keys),
[RegQueryValueExW string termination warning](https://learn.microsoft.com/windows/win32/api/winreg/nf-winreg-regqueryvalueexw),
[RegSetValueExW UTF-16 byte-count contract](https://learn.microsoft.com/windows/win32/api/winreg/nf-winreg-regsetvalueexw),
plus the installed windows-sys 0.61 and egui/egui_kittest 0.38 sources.

## Automated evidence

Checked on Linux against integration base `2c73954` (isolated target, default
Cargo settings, exclusive shared build lock):

- `cargo fmt --all --check`: passed.
- `cargo test -p asciimural-platform -p asciimural-ui -p asciimural-cli`:
  passed (76 tests, including six login policy tests and all 18 screen tests).
- `cargo test -p asciimural --test portable --test shells`: passed (9 tests),
  preserving #20 profile isolation and #21 shell/console dispatch contracts.
  Windows-only console tests are not counted as executed on this Linux host.
- Targeted `cargo clippy` for platform, UI, CLI and binary, `--all-targets`
  with `-D warnings`: passed on Linux and `x86_64-pc-windows-msvc`.
- `cargo clippy -p asciimural-platform --all-targets --target aarch64-apple-darwin
  -- -D warnings`: passed. The wider UI/CLI/binary macOS check is blocked in
  wasmtime's C build: the host `cc` does not understand `-arch` or
  `-mmacosx-version-min`. No Cargo resource/toolchain settings were changed.
- Added and visually inspected six intentional 1280×800 offscreen snapshots:
  login off/on, portable, foreign/stale, Windows-disabled and native read failure.
  Existing screen goldens were not changed. The System section is scrolled into
  view; offline/broken-config playback controls stay disabled, while safe login
  changes remain available.

No real user registry/startup/settings were used. Native Windows client sign-in,
registry ACLs and decoding, Task Manager behavior, and real-console observations
are outstanding. Linux/macOS desktop login was not exercised. Native OS-matrix
CI and the full prepush suite belong to the coordinator; MSVC compilation is
not a Windows desktop verification.

Post-merge: merged local `feat/windows` through `611baac` (#44 and #26) into
this ticket branch at `a6f3e48`. `w31-final` exited 0 after rerunning formatting,
the three targeted package suites (78 tests), portable/shell integration (9
tests), all-target Linux and Windows MSVC lint for platform/UI/CLI/binary, and
all-target macOS platform lint. All 18 screen snapshots matched, including the
six new login states. Only documentation changed after this successful run.
