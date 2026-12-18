# Per-user Windows installer (#47)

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
  Never install into a portable folder. Until #48 handles replacement and
  rollback, Setup refuses a second installation. Uninstall keeping data
  before reinstalling.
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

## Evidence to collect

The Windows CI smoke job exercises that built installer, not a mock. To
repeat **only in a fresh disposable VM/account** (the script temporarily
changes the account's real PATH, Run, Start menu, desktop and profile):

```powershell
./dist/tests/windows-installer.ps1 $setup $binary $revision -DisposableAccount
```

It checks binary identity, defaults and opt-ins, Unicode paths, an exclusive
lock, a portable destination, import, existing and edited integrations,
and retention versus explicit deletion. Rust tests cover data boundaries,
PATH ownership and Windows event isolation. Windows Server may already be
elevated: this does **not** verify non-admin installation or a real desktop.

Repeat on Windows 10 1809 and 11 separately. Record build SHA, OS/build,
account type, logs and observed outcomes; no screenshots. Use downloaded
packages when available (#50), checking their hashes and comparing the
installed executable to the extracted portable one.

1. With no developer tools or admin rights, verify no elevation or machine
   writes, destination selection, both shortcut targets and terminal use
   from a new shell. Check [login once/off](windows-login.md) after sign-in.
2. Run the installed app and daemon with an offline portable manager open.
   Uninstall. Check only the installed roles exit cleanly. Repeat with
   another build using the installed profile and with a CLI file lock.
   Retry after releasing it; separately cancel and verify a later uninstall.
3. Test pre-existing matching and foreign Run commands, duplicated PATH,
   changed shortcuts, later Settings toggles and a locked executable. Check
   that no unrelated entry changes. Reinstall after keeping data and verify
   the same wallpaper and settings.
4. Repeat with explicit data deletion and with a directory junction to a
   scratch external project. Refuse redirected cleanup; retry keeping data.
   Verify the external source and [portable copies](portable-profiles.md)
   remain intact. Manual upgrades and rollback tests belong to #48.
