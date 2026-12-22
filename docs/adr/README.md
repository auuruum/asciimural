# Architecture decision records

One file per decision: Context, Decision, Consequences. To change a decision,
add a new ADR that supersedes the old one and mark the old one
"superseded by NNNN". Don't rewrite history.

| # | Decision |
|---|---|
| [0001](0001-name.md) | Name: asciimural |
| [0002](0002-license.md) | License: MIT only |
| [0003](0003-language.md) | Language: Rust stable, edition 2024 |
| [0004](0004-one-binary.md) | One binary |
| [0005](0005-process-model.md) | Process model: daemon plus clients over local IPC |
| [0006](0006-workspace-crates.md) | Workspace crates |
| [0007](0007-asc-format.md) | One wallpaper format: .asc |
| [0008](0008-wasm-scripts.md) | Scripts are Rust compiled to WebAssembly, run by wasmtime |
| [0009](0009-script-sandbox.md) | Script sandbox |
| [0010](0010-input.md) | Input for scripts and effects; keyboard off by default |
| [0011](0011-rendering.md) | Rendering: wgpu, with a CPU fallback |
| [0012](0012-saving-resources.md) | Saving resources |
| [0013](0013-config.md) | Config: one TOML file, applied live |
| [0014](0014-autostart-tray.md) | Autostart and tray |
| [0015](0015-ui-egui.md) | UI: egui, following docs/design.md |
| [0016](0016-platform-tiers.md) | Platforms and tiers |
| [0017](0017-picture-tests.md) | Picture tests |
| [0018](0018-git-workflow.md) | Git workflow (superseded by 0026) |
| [0019](0019-not-now.md) | Not now: publishing and releases (superseded by 0027) |
| [0020](0020-fullscreen-detection.md) | Fullscreen detection on layer-shell compositors |
| [0021](0021-auto-renderer-by-cost.md) | `auto` renderer: CPU first, GPU only when it pays off |
| [0022](0022-tray-in-daemon.md) | The tray icon lives in the daemon |
| [0023](0023-previews-use-daemon-scenes.md) | App previews run the daemon's scene code |
| [0024](0024-shader-wallpapers.md) | Shader wallpapers: one WGSL file, computed on the GPU or the CPU |
| [0025](0025-ai-first-authoring.md) | Wallpaper authoring is AI-first: `new`, `check`, the skill |
| [0026](0026-milestone-integration.md) | Integrate ticket branches within one milestone PR |
| [0027](0027-test-artifacts.md) | Test packages in Actions, not releases |
| [0028](0028-close-tickets-on-integration.md) | Close tickets when their work is pushed to the milestone branch |
| [0029](0029-portable-profiles.md) | Profiles isolate data and IPC, not desktop ownership |
| [0030](0030-windows-gpu-windows.md) | Windows GPU presentation: one window per API, swapchains on the Host thread |
| [0031](0031-graphics-recovery.md) | Graphics failures: recover by what failed, a bounded number of times |
| [0032](0032-gpu-preference.md) | Which GPU draws: one preference, apart from the renderer |
| [0033](0033-gpu-memory.md) | GPU memory: each process measures itself, per adapter |
| [0034](0034-windows-fullscreen-detection.md) | Fullscreen detection on Windows: pause only on proof |
| [0035](0035-terminal-command.md) | The terminal command: recorded, reversible and never assumed |
| [0036](0036-windows-tray.md) | Windows tray: a native notification icon owned by the daemon |
| [0037](0037-notification-escalation.md) | Wallpaper notifications: once, and once more if it gets worse |
| [0038](0038-default-wallpaper.md) | The default wallpaper is Ouranos |
