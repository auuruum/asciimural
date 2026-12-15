# Offline authoring workflow (#35)

## Owner-approved seams (recorded before tests)

The seams are the shipped binary and real shells from #19 Testing Decisions
and #35 acceptance criteria, building on the #21 console contract.

- `new` followed immediately by file access, `check`, and `render`: catches
  an unusable unchanged shader, incomplete local instructions/embedded skill,
  missing or invalid PNGs, missing cost verdicts, and incorrect exit/JSON
  contracts. Uses space/Unicode paths, a clean portable profile and an isolated
  offline endpoint. Asserts authoring does not initialize settings/library data.
  Misses installed-profile home resolution, live presentation, hardware
  accuracy and shell waiting.
- Real cmd, Windows PowerShell, optional PowerShell 7, and POSIX sh: catches
  ordering, path quoting, redirected JSON, stderr separation and exit status.
  Misses visible Explorer behavior and manual keyboard Ctrl+C delivery.
- Watch binary with actual file saves and native process interruption: catches
  invalid-to-valid-to-invalid iteration and cancellation without an orphan.
  Misses editor-specific save strategies and desktop interactions.
- Script `build` followed by portable-file inspection and `render`: catches
  embedded SDK/compiler invocation, source inclusion/omission, Unicode paths,
  and usable packaged Wasm without a daemon. Misses a missing Rust toolchain
  on end-user systems and live sandbox/performance behavior (existing tests).
- `skill install --dir` and `--print`: catches installed embedded assets and
  preservation/refusal of unrelated content without modifying the user's home.
  Misses default OS home-directory resolution (profile work is #20).

No product UI, format, shader API or rendering hot path changes are intended;
UI snapshots and live performance measurements are not applicable. Inspect
only offscreen PNGs, never the desktop. Native checks are reported separately.

## Prerequisites

- Build/test with the repository's pinned Rust toolchain. Script packaging
  additionally requires Cargo/rustc on PATH and
  `rustup target add wasm32-unknown-unknown`; it compiles trusted local source.
  Running/checking a packaged script needs no compiler.
- Shader previews require a working compute adapter: DX12/WARP on Windows,
  Vulkan/lavapipe on Linux (`mesa-vulkan-drivers` on Debian/Ubuntu), or Metal
  hardware on macOS (which has no software adapter). Cost can legitimately be
  over budget (exit 2); missing/invalid input is exit 1, not a budget verdict.
- Windows shell tests require cmd and Windows PowerShell. PowerShell 7 is
  exercised when installed. Windows PowerShell 5.1 writes UTF-16 with `>`;
  read redirected JSON with `Get-Content -Raw ... | ConvertFrom-Json`, or
  explicitly select UTF-8. Do not treat its encoding as malformed CLI JSON.
- No running daemon, live desktop backend, network, AI provider or user profile
  registration is needed for the shader/skill workflow. Cargo may need its
  normal installed toolchain components for script compilation.

## Local automated evidence

On the Linux implementation host, using default Cargo settings, the worktree's
local target directory and the milestone's shared `flock` build lock:

- Passed `cargo test -p asciimural-cli` (12 unit tests), and the binary
  `authoring`, `shells` and `script_build` tests (5 tests). After integrating
  profiles, these passed again alongside all 6 `portable` tests. The unchanged
  generated shader is checked before any edit; it is never replaced by a
  static fixture. Script coverage includes both source packaging modes,
  removal of the author's source, PNG decoding and offline script cost checks.
- Passed `cargo fmt --all --check` and
  `cargo clippy -p asciimural-cli -p asciimural --all-targets -- -D warnings`,
  plus the same targeted lint with `--target x86_64-pc-windows-msvc`.
  This compiles Windows shell and console-driver test sources; it does not
  execute cmd, PowerShell or Windows console control events.
- Watch coverage uses a real generated shader, then malformed WGSL, then a
  restored valid save. Unix cancellation uses SIGINT. Windows coverage uses
  CTRL_BREAK in an isolated driver's console and a dedicated child process
  group, per Microsoft's [GenerateConsoleCtrlEvent contract](https://learn.microsoft.com/windows/console/generateconsolectrlevent).
  Manual keyboard Ctrl+C remains a separate native check.
- Separately generated and inspected all five offscreen 1280×720 PNGs (t0,
  t2, t5, mouse, click). They show blue ASCII waves, a quiet center and the
  center mouse glow. This run measured an NVIDIA GeForce RTX 4060 and
  llvmpipe; both were within budget. These debug/offscreen measurements are
  not Windows adapter, release-performance or desktop-support evidence.
- Test-first additions exercised existing working production behavior, one
  slice at a time; no production defect was demonstrated. The first run's
  `12` versus JSON `12.0` assertion was a test mistake, corrected without a
  product change. No genuine product red/green claim is made. The shell
  adapter request now allows Metal on macOS instead of requiring a nonexistent
  macOS software adapter; native macOS execution remains pending.
- The macOS targeted Clippy attempt is blocked by the Linux C compiler in a
  dependency build (`-arch` and `-mmacosx-version-min` unsupported). A native
  macOS runner with Metal is still needed. No Windows machine is connected
  to this implementation host, so no Windows native or client-desktop result
  is claimed. The tests require usable compute; they do not silently skip it.

The ticket branch also incorporates local `feat/windows` through `2ffbe54`
(#20 profiles, the #23 process-lookup cfg follow-up and #24 displays).
Authoring, real-shell,
watch and script profile isolation are checked using copied shipped executables
with `portable.flag`, not platform-dependent HOME overrides. Each flow asserts
that no profile data directory was initialized. This exercises the shared #20
contract without modifying profile or display implementation.

Full workspace/prepush validation belongs to the milestone coordinator.

## Native verification (pending unless explicitly recorded above)

Run `cargo test -p asciimural --test authoring --test shells --test script_build`
on Windows 10 1809+ and Windows 11, Linux and macOS. Do not count compiled
Windows tests or a skipped shell/adapter as native evidence. Check both cmd
and Windows PowerShell; repeat in PowerShell 7 when installed.

In a scratch directory with spaces and Unicode, run `new`, immediately enter
its directory, and check its unchanged `.asc`. Confirm AGENTS.md, CLAUDE.md,
both local skill copies, all five preview PNGs and a populated cost verdict.
Render a standalone PNG. Run `check --watch --json`, save a valid change, save
malformed WGSL, restore it, then press Ctrl+C: the prompt must return and the
next command must work. Repeat JSON redirection and inspect `$LASTEXITCODE`
or `%ERRORLEVEL%`. Use only the produced offscreen images and logs.
