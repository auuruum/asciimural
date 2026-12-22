# 37. Wallpaper notifications: once, and once more if it gets worse

- Status: accepted
- Date: 2026-12-18
- Amends: [0024](0024-shader-wallpapers.md), its desktop notification line

## Context

ADR 0024 sends one desktop notification per wallpaper and session. A
shader over budget is first slowed down (a normal warning) and may then
be stopped (the wallpaper is gone from that screen). With one notification,
the stop was never told: the user still believed the wallpaper only ran
slower.

## Decision

Per wallpaper and daemon session, the daemon attempts at most one normal
notification and at most one critical one, in that order: a critical
notification after a normal one is sent, nothing after a critical one.
A failed delivery counts as an attempt. The app still shows every
screen's current problem and remedy.

## Consequences

A wallpaper that slows down and then stops warns twice; one that fails
outright warns once. Repeated failures, other screens and frames never add
notifications within a session.
