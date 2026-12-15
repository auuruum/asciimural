# 29. Profiles isolate data and IPC, not desktop ownership

- Status: accepted; amends [0013](0013-config.md)
- Date: 2026-12-14

## Context

A test copy must not connect to an installed daemon or touch its library.
Separate endpoints alone would let both daemons draw on the same desktop.

## Decision

Resolve the profile from the executable directory before opening settings,
the library or IPC. Keep the existing OS paths for an installed copy.
A `portable.flag` file selects adjacent `data/` and a private runtime
namespace for that directory, without changing login or other registration.

Reserve desktop ownership separately from the app and daemon endpoints.
The desktop backend holds that reservation until teardown; it never
contacts or stops the existing owner. The competing profile can still
browse its library and author wallpapers offline.

## Consequences

Moving a portable directory moves its settings and library and gives it a
new endpoint; stop the old copy before doing so. A config override selects
a settings file, not a desktop or another profile. The write error on
read-only media must not select the installed profile as a fallback.
