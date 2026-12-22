# Test artifacts

CI builds unsigned, optimized test archives for Linux x86-64, macOS Intel,
macOS Apple Silicon and Windows x64 after the checks pass on pull requests,
pushes to `main` and manual workflow dispatch. They are GitHub Actions
artifacts, not releases, and are retained for 14 days (subject to repository
limits). A manual workflow must exist on the default branch before it can
be dispatched. The Windows x64 package is a portable ZIP and a per-user
setup EXE (#50), built from the one locked release executable also used for
the [installer smoke test](testing/windows-installer.md#portable-zip-50).

1. Sign in with repository read access, open the relevant **Actions → CI**
   run, and download the artifact for your OS and architecture. The artifact
   name includes the tested commit, run ID and attempt. For a pull request,
   the tested commit is normally GitHub's synthetic merge commit, not the PR
   head. Check the run's commit before testing.
2. Extract GitHub's downloaded ZIP. In a terminal, change into the extracted
   directory and run `shasum -a 256 -c SHA256SUMS` (or, in PowerShell,
   compare each file's `Get-FileHash -Algorithm SHA256` against the matching
   line). Do not use a package if verification fails. This checks the
   package inside the download, not only GitHub's wrapper digest.
3. Extract the `.tar.gz` with `tar -xzf asciimural-<platform>-<commit>.tar.gz`.
   The archive preserves executable permissions. Its `REVISION` identifies
   the tested commit; run `./asciimural-<platform>-<commit>/asciimural --version`.
   The package includes the project MIT license and both bundled font licenses.
4. For Windows x64, extract the portable ZIP (`Expand-Archive`) or run the
   setup EXE; both come from the same tested commit and carry the same
   `asciimural.exe`, `REVISION` and license notices. The ZIP also carries
   `portable.flag` (see [portable profiles](adr/0029-portable-profiles.md));
   the installed copy never does. Run `.\asciimural.exe --version` from the
   extracted folder. Setup is unsigned: Windows may warn via SmartScreen.
   Do not bypass that warning to trust the file; verify its checksum instead
   and see [the installer test](testing/windows-installer.md) for what Setup
   changes and how to test an upgrade.

Checksums detect corruption, **not publisher identity or trustworthy code**.
A pull request may contain untrusted code, including changes to the checksum
and workflow. These builds are not signed or notarized; macOS or other OS
protections may warn or refuse to open them. Do not bypass those protections.
No signing credentials, release tags or GitHub Releases are involved.

The [Windows installer smoke test](testing/windows-installer.md) builds
and exercises a per-user installer on a disposable Windows Server runner,
and also builds and verifies the portable ZIP from the same locked binary
(#50) before both are uploaded.

Successful packaging and a command-line smoke test do not verify live desktop
support. In particular, a native macOS wallpaper backend is not implemented.
Verify actual desktop behavior separately on the target hardware and OS; see
[platforms](platforms.md). CI does not establish that a Linux compositor or
Mac desktop has been tested. Linux packages are built on Ubuntu 24.04 and may
require compatible system libraries on other distributions; macOS builds target
macOS 13 or later.
