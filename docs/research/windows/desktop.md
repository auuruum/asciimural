# Windows desktop hosting: behind Explorer’s icons

Source review only; no builds or desktop tests. [ADR 0016](../../adr/0016-platform-tiers.md) targets live
wallpapers on Windows 10 1809+ and Windows 11; the [Windows backend](../../../crates/platform/src/windows.rs) now implements the first static CPU slice (see the [native checklist](../../platforms.md#static-cpu-desktop-check-22)).

## Confirmed in documentation and source

### Two Explorer layouts, not an OS-version switch

- [IDesktopWallpaper](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-idesktopwallpaper) manages images and slideshows. It exposes no live HWND slot.
  The following message, classes and hierarchy are [Lively’s implementation](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L149-L230), not a documented shell contract.
- Lively [finds Progman](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively.Common/Helpers/Shell/DesktopUtil.cs#L26-L29) and [sends 0x052C](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L173-L186) with parameters `0xD, 1` and a 1 s timeout.
  **Classic:** find the top-level window containing `SHELLDLL_DefView` (icons), then the next top-level
  `WorkerW` below it in Z order. Parent the wallpaper to **that WorkerW**, not the icon host
  ([search](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L189-L217), [attachment](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L1069-L1074), [FindWindowEx](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-findwindowexw)).
- **Raised:** Lively tests `WS_EX_NOREDIRECTIONBITMAP` on `Progman` and looks for a **child** `WorkerW`
  ([detection](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L154-L175), [lookup](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L219-L230)). Its [default](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively.Models/SettingsModel.cs#L231-L237) parents the wallpaper to **Progman**.
  Front to back: layered `SHELLDLL_DefView` → layered wallpaper child (alpha 255) → shell `WorkerW`.
  Lively can also push the shell worker to the bottom or opt into WorkerW parenting
  ([placement](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L1046-L1098), [alpha helper](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively.Common/Helpers/WindowUtil.cs#L300-L309), [Win32 opacity](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setlayeredwindowattributes)).
- [Lively’s 24H2 release notes](https://github.com/lively-community/lively/releases/tag/v2.2.0.0) report a restart-loop fix.
  [Microsoft](https://support.microsoft.com/en-us/help/5054156) confirms 24H2 and 25H2 share a core, not that Explorer’s private layout is invariant.

### Shell loss and presentation

- [TaskbarCreated](https://learn.microsoft.com/en-us/windows/win32/shell/taskbar) is a registered top-level broadcast, also sent on Windows 10 primary DPI changes.
  [Message-only windows](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features) miss broadcasts. Lively [checks the taskbar PID](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L1100-L1125) before resetting.
- Lively also [watches WorkerW destruction](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L123-L138): it [rediscovers and reorders](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L249-L280) surviving raised siblings
  or [rebuilds wallpapers](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L581-L610). Windows [destroys children before their parent](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features); [HWNDs can be recycled](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-iswindow).
- [SetParent](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setparent) does not change `WS_POPUP`/`WS_CHILD`. Mismatched cross-process DPI awareness
  can force a reset of the **child process’s** awareness. [GetDpiForWindow on a per-monitor child](https://learn.microsoft.com/en-us/windows/win32/hidpi/high-dpi-improvements-for-desktop-applications) reports
  its top-level parent’s DPI, not necessarily the DPI of the monitor under that child.
- Lively’s [raised-layout comment](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/WinDesktopCore.cs#L168-L172) discusses blit presents. [Locked wgpu-hal](../../../Cargo.lock#L4887-L4889)
  [uses flip-discard for DX12 HWNDs](https://github.com/gfx-rs/wgpu/blob/v30.0.2/wgpu-hal/src/dx12/mod.rs#L1535-L1580). [DXGI](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/ne-dxgi-dxgi_swap_effect) says GDI stops working on that HWND
  after a successful flip present, even after swap-chain destruction. This matters for [GPU → CPU transitions](../../adr/0021-auto-renderer-by-cost.md).

### Monitors and hotplug

- Lively [refreshes on WM_DISPLAYCHANGE](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/Display/DisplayManager.cs#L62-L68), matches by [display name](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/Display/DisplayManager.cs#L162-L190) and can [hash bounds for a missing ID](https://github.com/lively-community/lively/blob/bbffe033a85e5b4b6f65e127bd01efef72ffa703/src/Lively/Lively/Core/Display/DisplayManager.cs#L234-L269).
  [WM_DISPLAYCHANGE](https://learn.microsoft.com/en-us/windows/win32/gdi/wm-displaychange) documents resolution changes; [HMONITOR](https://learn.microsoft.com/en-us/windows/win32/gdi/hmonitor-and-the-device-context) can become invalid. Neither is a persistent identity.
- [QueryDisplayConfig](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-querydisplayconfig) with `QDC_ONLY_ACTIVE_PATHS` gives active paths without DPI virtualization.
  Retry sizing on `ERROR_INSUFFICIENT_BUFFER`; remote sessions can return `ERROR_ACCESS_DENIED`.
  [Source names](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_source_device_name) identify GDI views; [target info](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_device_name) supplies a monitor path, connector instance and
  possibly empty friendly name. The latter API promises no portable, permanent physical-monitor key.
- [ScreenId](../../../crates/platform/src/lib.rs#L81-L109) lasts one connection. [Settings](../../config.md#L136-L141) follow connector names, not monitor models.

## Proposal for asciimural (not verified)

1. Keep a hidden **top-level** [daemon](../../adr/0005-process-model.md) listener independent of wallpaper children and the [optional tray](../../adr/0022-tray-in-daemon.md).
   Probe the actual tree with a [bounded send](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendmessagetimeoutw); validate [shell PID](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid), classes, parentage and Z order.
   [Clear `WS_POPUP` and set `WS_CHILD`](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setparent) before attachment; position only our windows [without activation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos). If ambiguous, stay hidden and report why.
2. On [destruction events](https://learn.microsoft.com/en-us/windows/win32/winauto/event-constants), taskbar broadcast or unlock, revalidate even if the PID is unchanged.
   Stop presenting to lost HWNDs, clear [input focus](../../adr/0010-input.md), retry with capped backoff and rebind the
   [out-of-context hook](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook) to the new shell. Recreate lost surfaces and redraw static scenes; retain [screen state](../../../ARCHITECTURE.md#L69-L94).
3. Request [Per-Monitor V2](https://learn.microsoft.com/en-us/windows/win32/hidpi/high-dpi-desktop-application-development-on-windows) by [manifest](https://learn.microsoft.com/en-us/windows/win32/hidpi/setting-the-default-dpi-awareness-for-a-process); compare [awareness contexts](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowdpiawarenesscontext) before parenting.
   Map both corners of signed [rcMonitor, not rcWork](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-monitorinfo) from screen to the **actual parent** via [MapWindowPoints](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-mapwindowpoints).
   Use [source pixels](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_source_mode) for rendering and local pointer coordinates; keep [logical layout](../../../crates/platform/src/lib.rs#L90-L109) separate.
4. Coalesce display, [monitor interface](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/guid-devinterface-monitor) [notifications](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerdevicenotificationw) and [child DPI changes](https://learn.microsoft.com/en-us/windows/win32/hidpi/wm-dpichanged-afterparent); rescan and diff via [Host](../../../crates/platform/src/lib.rs#L234-L242).
   [Enumerate monitors](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaymonitors) (exclude mirror-driver pseudo-monitors); use [DisplayConfigGetDeviceInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-displayconfiggetdeviceinfo) for active paths.
   Join [MONITORINFOEX.szDevice](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-monitorinfoexw) to the GDI source; render once per shared clone view. Test a connector key
   from [adapter path](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_adapter_name) + [output type and instance](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_device_name). On collision or missing data, warn and use defaults, not guessed overrides.
   If a [topology query](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-querydisplayconfig) fails, retry rather than interpreting it as removal of every screen.

## Implementation for #24 (native verification pending)

- The [shared executable manifest](../../../crates/asciimural/asciimural.manifest)
  declares Windows 10/11 compatibility for [layered child windows](https://learn.microsoft.com/en-us/windows/win32/winmsg/using-windows)
  and PerMonitorV2 alongside the detached console policy. The wallpaper
  thread also requests PMv2 before creating any windows.
- [Active paths](../../../crates/platform/src/windows/native/shell/displays.rs)
  supply source positions and dimensions directly. GDI sources can't
  overlap, so equal source rectangles are one view. No enumeration-order
  join or driver pseudo-monitors. A short-lived hidden top-level PMv2
  window on the source reports [effective DPI](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdpiforwindow).
  Project the UI diagram in DIPs; always place and draw in source pixels.
- [Output keys](../../../crates/platform/src/windows/native/topology.rs)
  follow the OS monitor device path, not adapter LUID, primary role, or
  connector type/instance (which can be zero or renumbered). For a view
  hash its sorted, ASCII-uppercased paths separated by NUL, using the
  first 64 bits of SHA-256. A changed path is a **new output**, not a
  reason to guess by model. Duplicate or missing paths and simultaneous
  key collisions disable individual assignments for affected views.
- A hidden top-level listener coalesces display and interface changes.
  Retry races with CCD and Explorer on the worker, not the Host thread.

## Open checks before claiming support

- [Windows matrix](../../platforms.md#L83-L92): 10 1809 and 22H2; 11 pre-24H2, 24H2 and 25H2 separately. Check icon clicks,
  selection, Win+D, icons hidden, wallpaper changes, WorkerW-only loss, Explorer restart loops and lock/unlock.
- [Rendering](../../adr/0011-rendering.md): prove raised-child visibility on DX12, Vulkan and CPU; try a fresh HWND for GDI fallback.
- [Hotplug](../../platforms.md#L119-L134): verify mixed scales, negative origins, rotation, primary changes, clone/extend,
  identical displays and dock/reboot stability. Record device path stability by checking the reported keys, without collecting raw paths.
