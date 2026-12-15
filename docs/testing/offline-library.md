# Offline library (#34)

Owner-approved seams: #19 Testing Decisions and #34 acceptance criteria.

- Shipped binary in isolated portable profiles: catches CLI import/list
  disagreement, Unicode and spaced paths, conflicts, invalid input, source and
  settings preservation, profile leakage and accidental daemon startup. It
  misses native file-picker/drop delivery and real desktop playback.
- Fixed-state app through `eframe::App`, frozen previews at 1280×800: catches
  offline browsing/selection and visual scene regressions without IPC. Injected
  drop events exercise the app's production importer, not native drag delivery.
  It misses compositor/window-system behavior and live animation timing.
- Shared public app batch-import interface: catches invalid-file isolation and
  agreement with the daemon's public library listing. It misses native access
  control; read-only evidence must be exercised on each OS.

## Automated checks

```sh
cargo test -p asciimural --test import --test portable
cargo test -p asciimural-ui
cargo fmt --all --check
cargo clippy -p asciimural-ui -p asciimural --all-targets -- -D warnings
cargo clippy -p asciimural-ui -p asciimural --all-targets --target x86_64-pc-windows-msvc -- -D warnings
cargo clippy -p asciimural-ui -p asciimural --all-targets --target aarch64-apple-darwin -- -D warnings
```

The binary import suite now runs on all three OSes. Only the Linux filename
limit failure and Unix permission test remain platform-gated. Windows uses a
real deny-add-file/add-directory ACL for the read-only library test, restoring
it on exit. SID discovery avoids account-name encoding and localization issues.
Command syntax follows Microsoft's [icacls](https://learn.microsoft.com/windows-server/administration/windows-commands/icacls)
and [whoami](https://learn.microsoft.com/windows-server/administration/windows-commands/whoami)
references. The portable write-failure test also runs on privileged accounts,
using a non-directory at the library location; it is not ACL evidence.

Local Linux results after merging `feat/windows` at `d44b5d7`: 9 binary import
and 6 portable tests passed; 21 UI unit tests and 19 UI screen tests passed.
Targeted all-targets Clippy passed for Linux and Windows MSVC. macOS cross-lint
was attempted but blocked in wasmtime's C build: this Linux host's `cc` rejects
`-arch arm64` and `-mmacosx-version-min=11.0`. Native macOS checks remain required.
No Windows or macOS execution is claimed from those lint results.

The bad-drop regression failed before the production fix and passed afterward.
The new `offline_imported_library.png` snapshot intentionally adds an offline
imported Moon preview, with Start available and playback assignment disabled.
It was generated offscreen and visually inspected. Existing snapshots were not
changed. No renderer or playback hot path changed; no new performance claim.

## Native checklist (not yet verified)

On Windows 10, Windows 11 and macOS, using a scratch portable copy:

1. Run the automated checks above on that OS; the cross-target lint is not a
   native test. Confirm the Windows ACL test restores permissions.
2. Import an `.asc` from a spaced Unicode project path. List it without a
   daemon. Repeat the import, then import different contents with the same
   filename: expect reuse, then a numbered copy. Source files stay unchanged.
3. Open the manager without desktop ownership; browse the imported file and
   compare its preview with `asciimural render`. Verify browsing never changes
   the saved wallpaper selection.
4. Drop a malformed file followed by a valid file. Expect the valid import
   plus an error explaining the failed file and successful count. Repeat a
   drop of an existing file; expect no duplicate.
5. Deny writes to the scratch library using native permissions. Listing and
   duplicate import still work; a new import fails visibly. Restore permissions.
6. Repeat in a second portable copy. Its library/settings and installed data
   must remain untouched. Remove only the scratch copies after testing.

Native drag delivery, read-only media and native graphics preview checks remain
outstanding on Windows/macOS. Linux permissions do not prove Windows ACL
behavior. No desktop screenshots; inspect offscreen images and logs only.
