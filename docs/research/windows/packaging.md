# Test artifacts and Windows packaging — 2026-12-14

First pass from documentation and source only. No binary downloads, builds, CI runs or desktop tests.

## Confirmed constraints

- [ADR 0027](../../adr/0027-test-artifacts.md) supersedes the [previous checks-only rule](../../adr/0019-not-now.md) for test packages only.
- [CI](../../../.github/workflows/ci.yml) runs on PRs and pushes to `main` with `contents: read`, three `-latest` hosts and no artifact upload. The [roadmap](../../roadmap.md) keeps updates manual for Windows integration.
- GitHub lists these **standard** [hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) for public and private repos; private use consumes the account allowance, then incurs charges.

| Test target | Verified runner label | Target details |
| --- | --- | --- |
| Linux x64 | `ubuntu-24.04` | [Ubuntu x64 image](https://github.com/actions/runner-images#available-images) |
| Windows x64 | `windows-2025` | [Server 2025, not a Windows 10/11 client](https://github.com/actions/runner-images/blob/00b878c29362f4bd497f13841867aa430a5cfe67/images/windows/Windows2025-VS2026-Readme.md) |
| macOS Intel | `macos-26-intel` | [`x86_64-apple-darwin`, Rust tier 2](https://doc.rust-lang.org/rustc/platform-support/apple-darwin.html) |
| macOS ARM64 | `macos-26` | [`aarch64-apple-darwin`, Rust tier 1](https://doc.rust-lang.org/rustc/platform-support/apple-darwin.html); [`macos-latest` is also ARM64](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) |

- [PR workflows](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#pull_request) normally test the merge SHA. [Manual dispatch](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch) requires the workflow on the default branch, even to run another ref.
- Current releases: [checkout v7.0.1](https://github.com/actions/checkout/releases/tag/v7.0.1), [upload-artifact v7.0.2](https://github.com/actions/upload-artifact/releases/tag/v7.0.2). [Artifact downloads](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts) require sign-in and repo read access.
- [Upload v7](https://github.com/actions/upload-artifact/blob/v7.0.2/README.md) defaults to a ZIP, loses Unix execute bits and reports SHA-256 for the artifact, not each file inside. [Retention](https://docs.github.com/en/actions/how-tos/writing-workflows/choosing-what-your-workflow-does/storing-and-sharing-data-from-a-workflow) cannot exceed repository, organization or enterprise limits.
- [Inno Setup](https://jrsoftware.org/inno-setup/downloads) recommends 7.1.1 (6.7.4 also available; 7.2.0 preview). The [20261207.335.1 image](https://github.com/actions/runner-images/blob/00b878c29362f4bd497f13841867aa430a5cfe67/images/windows/Windows2025-VS2026-Readme.md) lists **6.7.1**, not 7.
- [Inno's 7.1.1 license](https://github.com/jrsoftware/issrc/blob/is-7_1_1/license.txt) permits commercial use; retain existing binary notices and URLs, identify modifications and do not misrepresent origin. Product acknowledgment is optional.
- [Vendor FAQ](https://jrsoftware.org/inno-setup/purchase): commercial purchase requested, not mandatory. Its USD 5,000 annual revenue threshold counts donations; concurrent unattended CI machines count as users, installer recipients do not.
- [Inno's install order](https://jrsoftware.org/ishelp/topic_installorder.htm) ends rollback before `[Run]`. [Replacement code](https://github.com/jrsoftware/issrc/blob/is-7_1_1/Projects/Src/Setup.Install.pas#L1139-L1185) deletes the old file before renaming the new one. Do not assume upgrade failure restores the old EXE.

## Proposed implementation

- Keep updates [manual](../../roadmap.md). The repository's [retention limit](https://api.github.com/repos/auuruum/asciimural/actions/permissions/artifact-and-log-retention) was 90 days at inspection, allowing the proposed 14 days.
- Extend [CI](../../../.github/workflows/ci.yml) with `workflow_dispatch`; build all four rows after checks on `pull_request`, pushes to `main` and manual runs. Use [pinned Rust](../../../rust-toolchain.toml), locked release builds and [macOS deployment target 13.0](https://doc.rust-lang.org/rustc/platform-support/apple-darwin.html).
- Keep PR builds unprivileged: read-only contents, no secrets, signing or `pull_request_target`. [Pin actions](https://docs.github.com/en/actions/reference/security/secure-use) to reviewed full SHAs from [checkout](https://api.github.com/repos/actions/checkout/git/ref/tags/v7.0.1) and [upload](https://api.github.com/repos/actions/upload-artifact/git/ref/tags/v7.0.2).
- Produce Unix `.tar.gz` archives and Windows portable `.zip` plus `-setup.exe` from the same Windows build. Include [MIT and both font OFLs](../../adr/0002-license.md) and audit dependency notices before distribution.
- One [upload](https://github.com/actions/upload-artifact/blob/v7.0.2/README.md) per OS–arch–tested SHA–run attempt, `retention-days: 14`, `if-no-files-found: error`. Include `SHA256SUMS` for every finished package inside the artifact; verify after extraction, e.g. [Get-FileHash](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.utility/get-filehash). Matching hashes do not establish PR trust.
- Pin the x64 Inno 7.1.1 compiler installer by [upstream asset SHA-256](https://api.github.com/repos/jrsoftware/issrc/releases/tags/is-7_1_1), verify before use and invoke its [ISCC](https://jrsoftware.org/ishelp/topic_compilercmdline.htm) explicitly, not the image's PATH copy.

### Windows lifecycle proposal

- Install [one EXE](../../adr/0004-one-binary.md) under [`{localappdata}\Programs\asciimural`](https://jrsoftware.org/ishelp/topic_consts.htm), [`PrivilegesRequired=lowest`](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm), no machine writes. Use a user Start menu shortcut and [automatic uninstaller](https://jrsoftware.org/ishelp/topic_setup_uninstallable.htm).
- Set [`MinVersion=10.0.17763`](https://jrsoftware.org/ishelp/topic_setup_minversion.htm) for [Windows 10 1809](https://learn.microsoft.com/en-us/windows/release-health/release-information) and newer, including 11. Use [`x64os`](https://jrsoftware.org/ishelp/topic_archidentifiers.htm) for this native x64 test matrix; `x64compatible` would also admit Windows 11 ARM emulation.
- **PATH opt-in:** read only [`HKCU\Environment\Path`](https://learn.microsoft.com/en-us/dotnet/api/system.environmentvariabletarget), [without expansion](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-reggetvaluew). Preserve type, tokens, order and empty segments. Never copy process PATH or use [`setx`](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/setx) (expansion and 1,024-character truncation).
- Compare whole entries case-insensitively, normalizing quotes and trailing separators for comparison only. Append once; record ownership only if added. Never use blanket [`uninsdeletevalue`](https://jrsoftware.org/ishelp/topic_registrysection.htm) on shared PATH.
- On removal, re-read PATH and remove only the unambiguous owned entry. Preserve later edits; restore absence if created and now empty. On conflict leave untouched and explain. Notify via [ChangesEnvironment](https://jrsoftware.org/ishelp/topic_setup_changesenvironment.htm) or [WM_SETTINGCHANGE](https://learn.microsoft.com/en-us/windows/win32/procthread/environment-variables); reopen terminals.
- **Login opt-in:** [Settings and Setup](../../autostart.md) should share one [HKCU Run](../../adr/0014-autostart-tray.md) value: `"<absolute path>\asciimural.exe" daemon`. Reject commands [over 260 characters](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys); preserve disabled state and never overwrite or remove another copy's command.
- **Manual update:** reuse [AppId](https://jrsoftware.org/ishelp/topic_setup_appid.htm), [directory](https://jrsoftware.org/ishelp/topic_setup_usepreviousappdir.htm) and prior choices. Close both [app and daemon](../../adr/0005-process-model.md) gracefully before update/uninstall; retry or abort on locks, never [force close](https://jrsoftware.org/ishelp/topic_setup_closeapplications.htm).
- **Updated for [#48](https://github.com/auuruum/asciimural/issues/48):** [verify the incoming payload, upgrade in place and rerun Setup to repair](../../testing/windows-installer.md#upgrade-or-repair). Do not replay integrations. No backup, journal, automatic rollback or crash recovery.
- **Portable:** ship `portable.flag` next to the executable. Isolate settings and library under `data/` and use a [separate IPC endpoint](app-cli.md). No automatic registration, PATH, login entry, shortcuts or uninstaller. Stop before replacing or deleting the directory.
- Installed mode preserves [roaming](https://docs.rs/crate/directories/6.0.0/source/src/win.rs) `asciimural\config\config.toml` and `asciimural\data\wallpapers` [used by the daemon](../../../crates/daemon/src/lib.rs#L106-L119). Keep settings and the managed library unless the user explicitly selects their removal; never delete external sources or portable profiles. Remove only owned integrations; [no recursive purge](https://jrsoftware.org/ishelp/topic_uninstalldeletesection.htm).

## Unresolved checks — not run

- Confirm [14-day policy](https://docs.github.com/en/actions/how-tos/writing-workflows/choosing-what-your-workflow-does/storing-and-sharing-data-from-a-workflow), four native builds, manual dispatch after landing, downloaded hashes, executable modes and [macOS 13 compatibility](../../adr/0016-platform-tiers.md). No runner result proves desktop behavior.
- Inspect runtime dependencies on clean Windows 10 1809 and 11 without developer tools. Do not bundle VC++ by assumption: [Microsoft restricts redistribution to licensed Visual Studio users](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170).
- On [both Windows clients](../../platforms.md), test standard users, Unicode/spaces, long and pre-existing PATHs, login once/off, portable coexistence, live locks, repeat upgrades, cancellation and fault injection before/after replacement. Verify retry, reinstall and uninstall preserve unrelated registry edits and user files.
