# Per-user Windows installation and upgrades (#47, #48)

For Windows 10 1809+ and Windows 11 **x64**. Use a disposable standard
account. These are unsigned test builds; checksums do not establish trust.
Do not bypass Windows protections.

## Build from a trusted checkout

In PowerShell 7 on Windows, from the repository root:

```powershell
$revision = git rev-parse HEAD
cargo build --locked --release -p asciimural
if ($LASTEXITCODE) { throw 'Build failed' }
$binary = 'target/release/asciimural.exe'
./dist/windows/build-installer.ps1 $binary $revision artifacts
$setup = "artifacts/asciimural-windows-x86_64-$revision-setup.exe"
Get-FileHash $setup -Algorithm SHA256
```

The script verifies the x64 PE header, downloads the
[Inno Setup 7.1.1 x64 compiler installer](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1)
and checks its pinned [asset SHA-256](https://api.github.com/repos/jrsoftware/issrc/releases/tags/is-7_1_1)
**before execution**. It uses upstream
[portable compiler mode](https://github.com/jrsoftware/issrc/blob/is-7_1_1/isportable.iss)
in a fresh temporary directory, not ISCC from PATH. Setup uses
[MinVersion](https://jrsoftware.org/ishelp/topic_setup_minversion.htm)
`10.0.17763`, [x64os](https://jrsoftware.org/ishelp/topic_archidentifiers.htm)
and [PrivilegesRequired=lowest](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm).
These gates are not native compatibility evidence.

## What Setup changes

- Choose a new or empty destination (default
  `%LOCALAPPDATA%\Programs\asciimural`). The executable is the supplied
  build, unchanged, alongside `REVISION`, MIT and both font licenses.
  Never install into a portable folder. Run a newer Setup directly to
  upgrade; do not uninstall first.
- Start menu and [user PATH](../cli-path.md) are preselected. Desktop
  shortcut and [login startup](../autostart.md#windows) are off. No login,
  daemon or manager launch is needed to install. If an integration fails,
  the committed app stays installed; review the conflict in Settings.
- Uninstall from Windows Settings → Apps. Setup checks the executable hash
  and portable marker before running its private commands. A session-local
  event named for the canonical executable wakes that manager and daemon,
  not every client of the installed profile. No process enumeration, force
  close or profile-wide `quit`. If files are busy, close the indicated
  handles and retry or cancel; silent uninstall aborts instead of prompting.
- Uninstall never runs or removes an `asciimural.exe` that isn't this
  build (another build, a folder or a link): Inno's log, also one kept
  from an older build, would delete that name whatever it holds. It stops
  and asks you to move the file out to keep it, or to repair with Setup.
- If `asciimural.exe` is missing (not merely unreadable, and in an
  ordinary, not redirected, folder), uninstall asks first and runs
  nothing. It applies the executable's own ownership rules under the same
  session mutexes as Settings and the CLI: owned shortcuts, this copy's
  exact Run command, and its recorded PATH entry only if it is listed
  exactly once and nothing else expands to it (type and other entries
  kept). Ambiguous entries and installed data stay;
  `/REMOVEINSTALLEDDATA=1` is refused. A file that appears meanwhile stops
  it before Inno removes the name. Repair with Setup first to remove
  everything.
- Uninstall checks its receipts under the per-user Inno uninstall key, the
  current PATH ownership record, the exact Run command and shortcut hashes.
  Pre-existing and edited shortcuts, other commands and unrelated PATH
  entries stay. Open a new terminal to see PATH changes.
- Settings and library are **kept by default**. Explicit deletion (Yes in
  the separate prompt, or `/REMOVEINSTALLEDDATA=1` on the uninstaller)
  targets only `config\config.toml` and recognized top-level `.asc` files
  in `data\wallpapers` under the installed roaming `asciimural` folder.
  No recursion, linked directories, config overrides, external sources,
  project folders or portable data. Unknown files and the import lock stay.

## Upgrade or repair

Run the trusted new Setup as the same user. It reuses the per-user
`asciimural.windows.x64` registration and folder, including a custom
location chosen with the original installer. Don't pass `/DIR` to move it.
Upgrade skips task selection and never reapplies tasks, even with `/TASKS`.
The original choices, ownership receipts, current PATH, Run and shortcuts
(including later changes or deletions) stay as they are. Change login or
PATH in Settings. Setup does not migrate or replace config or library files.

Before replacing anything, Setup extracts all five incoming files to its
private temporary directory with Inno's checksum verification and checks
the incoming executable against the build hash. Only that verified helper
requests shutdown, using the registered executable's canonical path and
the existing cooperative stop event. It does not execute the old binary;
a missing or damaged executable is repairable. Setup refuses a mismatched
registration, redirected installation path or portable marker. Stop copies
running in another session yourself. Close open handles and retry from
Setup or rerun it. Don't choose **Skip** for a required file.

**There is no automatic rollback.** Cancel before replacement to keep
the old files. Once copying starts, cancellation or failure can leave
missing or mixed files. Close the app and any file locks, check free space,
then **rerun the same trusted Setup** without uninstalling. A silent run
returns nonzero on failure; use `/LOG="path-to-log"` for the reason. A
failed final verification returns 9 even though Inno finished copying.
After success, launch the manager again. If the Windows uninstall entry
itself was removed or redirected, stop and inspect it rather than pointing
Setup at a nonempty directory. This is not a crash-recovery mechanism.

Why the upgrade path differs from a fresh install (pinned Inno 7.1.1):

- [Temporary extraction](https://github.com/jrsoftware/issrc/blob/is-7_1_1/Projects/Src/Setup.ExtractFileFunc.pas)
  checks embedded data before the normal
  [file replacement](https://github.com/jrsoftware/issrc/blob/is-7_1_1/Projects/Src/Setup.Install.pas#L1139-L1185),
  which can delete the old file before renaming the new one.
- [Re-registration](https://github.com/jrsoftware/issrc/blob/is-7_1_1/Projects/Src/Setup.Install.pas#L246-L263)
  would delete the whole key. Upgrade retains it and updates the version,
  using Inno's normal uninstall log append and
  [latest uninstall script](https://github.com/jrsoftware/issrc/blob/is-7_1_1/Projects/Src/Setup.Uninstall.pas#L619-L625).
  If Inno creates a new log instead, Setup points Apps at that uninstaller.
  It does not try to clean up unknown old logs.
- [Post-install exceptions are nonfatal](https://github.com/jrsoftware/issrc/blob/is-7_1_1/Projects/Src/Setup.MainForm.pas#L220-L242);
  Setup checks the installed files and reports failure explicitly.

## Evidence to collect

The Windows CI smoke job exercises that built installer, not a mock. To
repeat **only in a fresh disposable VM/account** (the script temporarily
changes the account's real PATH, Run, Start menu, desktop and profile):

```powershell
# Use a separate trusted checkout of the original #47 commit.
$legacy = 'aa21a85b297b3a69895e44390f54d0affc95923e'
git worktree add --detach ../legacy47 $legacy
cargo build --manifest-path ../legacy47/Cargo.toml --locked --release -p asciimural
if ($LASTEXITCODE) { throw 'Legacy build failed' }
../legacy47/dist/windows/build-installer.ps1 ../legacy47/target/release/asciimural.exe $legacy test-only
./dist/windows/build-installer.ps1 $binary $revision test-only -TestFailures
./dist/tests/windows-installer.ps1 $setup $binary $revision -DisposableAccount `
    -LegacySetup "test-only/asciimural-windows-x86_64-$legacy-setup.exe" `
    -FaultSetup test-only/upgrade-faults.exe
```

It checks binary identity, defaults and opt-ins, Unicode paths, an exclusive
lock, a portable destination, import, existing and edited integrations,
and retention versus explicit deletion. It upgrades a real #47 installation,
checks the stop events without a desktop, repeats Setup and invokes the
registered uninstaller. Only the separate test build simulates corrupt
input, cancellation at the start of installation and a sharing violation
after executable replacement. Never distribute it. Rust tests cover data boundaries,
PATH ownership and Windows event isolation. Windows Server may already be
elevated: this does **not** verify non-admin installation or a real desktop.

Repeat on Windows 10 1809 and 11 separately. Record build SHA, OS/build,
account type, logs and observed outcomes; no screenshots. Use downloaded
packages (#50), checking their hashes and comparing the installed
executable to the extracted portable one.

1. With no developer tools or admin rights, verify no elevation or machine
   writes, destination selection, both shortcut targets and terminal use
   from a new shell. Check [login once/off](windows-login.md) after sign-in.
2. Run the installed app and daemon with an offline portable manager open.
   Uninstall. Check only the installed roles exit cleanly. Repeat with
   another build using the installed profile and with a CLI file lock.
   Retry after releasing it; separately cancel and verify a later uninstall.
3. Test pre-existing matching and foreign Run commands, duplicated PATH,
   changed shortcuts, later Settings toggles, a locked, changed or
   missing executable. Check
   that no unrelated entry changes. Reinstall after keeping data and verify
   the same wallpaper and settings.
4. Repeat with explicit data deletion and with a directory junction to a
   scratch external project. Refuse redirected cleanup; retry keeping data.
   Verify the external source and [portable copies](portable-profiles.md)
   remain intact.
5. Upgrade #47 with its manager and daemon running. Keep an unrelated
   copy open. Verify only the installed roles exit; relaunch and check
   the same wallpaper, settings, PATH, login and edited shortcuts. Repeat
   with the same Setup. Check the Apps version and uninstall from there.
6. In a separate run, cancel on Ready, then cancel during copying. Hold
   the executable open exclusively and retry after releasing it. Check the
   error guidance, rerun Setup after an interruption, launch, uninstall
   keeping data and reinstall. Do not expect the old EXE to survive.

## Portable ZIP (#50)

`dist/windows/package.ps1` builds the portable ZIP from the same locked
`$binary` passed to `build-installer.ps1`, so both test packages always
carry the same executable. Unlike `build-installer.ps1`, it does plain file
I/O (no Inno Setup, no `$IsWindows` check) and runs on any OS with
PowerShell 7:

```powershell
./dist/windows/package.ps1 $binary $revision artifacts
```

The ZIP contains `asciimural.exe`, `REVISION`, `LICENSE`, both font OFL
notices and an empty `portable.flag` (see
[portable profiles](../adr/0029-portable-profiles.md)); the installed copy
never carries that marker. The script appends a `SHA256SUMS` line for its
own output, and `build-installer.ps1` does the same for the setup EXE, so
one `SHA256SUMS` in the output directory covers both packages.

`dist/tests/windows-package.ps1` exercises the script against a crafted
minimal PE header (valid and non-x64), without a real Windows build, and
can run locally:

```powershell
pwsh -File dist/tests/windows-package.ps1
```

The `windows-installer` CI job builds the release executable once, calls
`build-installer.ps1` then `package.ps1` on it, and verifies the uploaded
ZIP's extracted executable and REVISION match that same build before
uploading the setup EXE, ZIP and `SHA256SUMS` with 14-day retention (see
[test artifacts](../test-artifacts.md)). Packaging success is not a native
Windows desktop check.
