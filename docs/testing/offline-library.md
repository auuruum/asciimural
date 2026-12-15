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

Native checks still required: Windows 10/11 and macOS import/drop from Unicode
paths, a read-only portable directory (ACL on Windows), and preview rendering
on their native graphics backends. Linux permissions do not prove Windows ACL
behavior. No desktop screenshots; inspect offscreen snapshots only.
