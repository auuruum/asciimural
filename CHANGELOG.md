# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project will adhere to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
once it has releases.

## [Unreleased]

### Added

- `asciimural-core`: grid and cells, the `.asc` reader and canonical writer
  (all three kinds; scripts are stored but not run yet), fill/fit layout,
  and the glow, ripple and lens effects.
- `asciimural-render-cpu`: CPU renderer with the bundled JetBrains Mono,
  PNG output.
- `asciimural render`: render one frame of a wallpaper to PNG, with optional
  simulated cursor, click and effects.
- Example wallpapers: `moon` (static), `fire` and `donut` (frames).
- Golden-image tests for the CPU renderer.

- Repository skeleton: workspace with all crates, CLI with subcommand stubs,
  bundled fonts, CI on Linux, Windows and macOS, and the project docs
  (architecture, `.asc` format, platforms, design, ADRs, roadmap).
