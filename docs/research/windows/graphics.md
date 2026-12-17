# Windows graphics: first-pass port audit

Source review only. No builds, runtime tests or desktop observations. [Tier 1](../../adr/0016-platform-tiers.md) targets Windows 10 1809+ and 11; the [Windows entry point](../../../crates/platform/src/windows.rs) still returns `NotSupported`.

## Confirmed: dependency floors and presentation constraints

- [Workspace features](../../../Cargo.toml#L45) include WGSL, DX12 and Vulkan; [Cargo.lock](../../../Cargo.lock) pins wgpu/core/hal/types and naga to 30.0.2. Both APIs have [first-class Windows support](https://docs.rs/crate/wgpu/30.0.2/source/README.md#66).
- [Pinned Rust](../../../rust-toolchain.toml) [MSVC targets](https://doc.rust-lang.org/1.99.1/rustc/platform-support/windows-msvc.html) require Windows 10 clients; [winit 0.30.13](https://docs.rs/crate/winit/0.30.13/source/src/platform/windows.rs#3) says 7+. [Wasmtime 51.0.1](https://github.com/bytecodealliance/wasmtime/blob/v51.0.1/docs/stability-platform-support.md) names Windows without a build floor.
- [DX12](https://docs.rs/crate/wgpu-types/30.0.2/source/src/backend.rs#109) says Windows 10+; HAL [probes D3D feature level 11_0](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/dx12/adapter.rs#93). The patched 10 22H2/11 21H2 requirement concerns optional [Agility SDK independent devices](https://docs.rs/crate/wgpu-types/30.0.2/source/src/backend.rs#459), not ordinary DX12.
- [Compiler `Auto`](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/dx12/instance.rs#64) prefers static DXC if built, else tries `dxcompiler.dll`, falling back to FXC on load failure, not every initialization error. [Dynamic DXC](https://docs.rs/crate/wgpu-types/30.0.2/source/src/backend.rs#779) specifies ≥1.8.2502 and WDDM 2.1; FXC needs no extra DLL.
- [Microsoft WARP](https://learn.microsoft.com/en-us/windows/win32/direct3darticles/directx-warp) supports D3D12 on Windows 10, including FL 12_0/12_1 since 1709. HAL [enumerates DXGI adapters](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/auxil/dxgi/factory.rs#35) and [maps the software flag to `Cpu`](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/dx12/adapter.rs#195); `Cpu` alone does not identify WARP.

### Window lifetime

- Vulkan [loads dynamically](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/vulkan/instance.rs#575). Windows presentation needs [`VK_KHR_win32_surface`](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/vulkan/instance.rs#491) and [both HWND and HINSTANCE](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/vulkan/instance.rs#912). The native surface creation call uses `expect`; failure there can panic rather than return an error.
- **Do not assume HWND reuse.** wgpu defaults to [direct HWND](https://docs.rs/crate/wgpu-types/30.0.2/source/src/backend.rs#674) with [flip discard](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/dx12/mod.rs#1538). [DXGI](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/ne-dxgi-dxgi_swap_effect) warns GDI can remain unusable after teardown; [Khronos](https://docs.vulkan.org/refpages/latest/refpages/source/VK_KHR_win32_surface.html) documents DXGI→Vulkan failures even after destroying the swapchain.

## Confirmed: what the existing paths actually do

- [Platform dependencies](../../../crates/platform/Cargo.toml) gate both renderers, wgpu, pollster and raw-window-handle to non-macOS Unix. The portable [Host contract](../../../crates/platform/src/lib.rs) already carries frames, renderer changes, costs and adapter reports.
- [Non-shader `auto`](../../adr/0021-auto-renderer-by-cost.md) starts on CPU, promotes above 2% of one core over 3 s, releases after 30 s idle and suppresses retries after failure until renderer change. [Wayland](../../../crates/platform/src/wayland.rs#L304) approximates promotion cost with elapsed draw time, not process CPU.
- [Shader policy](../../adr/0024-shader-wallpapers.md): `auto` hardware then software, `gpu` hardware only, `cpu` software only. [GPU compute and effects](../../../crates/render-gpu/src/cells.rs) feed glyph instances directly; [software compute](../../../crates/shader/src/lib.rs#L616) reads cells back for [CPU drawing](../../../crates/platform/src/wayland.rs#L641). Ordinary CPU grids need no WARP.

### Selection, failure and accounting

- [Wayland GPU](../../../crates/platform/src/wayland/gpu.rs) tries Vulkan then GL, integrated first, excludes CPU, checks presentation and shares one device across surfaces. Each surface owns grid/shader state, uses byte-space UNORM views, FIFO and latency 1 alongside [frame callbacks](../../../crates/platform/src/wayland.rs#L595).
- [Offscreen selection](../../../crates/shader/src/adapter.rs) filters compute support, prefers discrete over integrated and ties Vulkan/DX12. [`Any`](../../../crates/shader/src/lib.rs#L637) tries one hardware pick then software, not every GPU. [Previews](../../../crates/ui/src/preview.rs#L99) use `Any`; [budget checks](../../../crates/daemon/src/budget.rs#L122) try both classes. Neither necessarily measures the live adapter.
- [Renderer](../../../crates/render-gpu/src/lib.rs#L171) requests memory-saving allocation and optional timestamps, records uncaptured errors/non-intentional loss and wakes the loop. [Readback devices](../../../crates/shader/src/lib.rs#L647) lack equivalent callbacks; [mapping](../../../crates/shader/src/lib.rs#L790) can wait 10 s for polling.
- [Wayland](../../../crates/platform/src/wayland.rs#L416) routes shared device errors to GPU views, latches a global `gpu_broken` for `auto`, and returns an error for forced GPU. [Shader-specific errors](../../../crates/platform/src/wayland.rs#L582) instead call `shader_failed`. [Acquisition](../../../crates/platform/src/wayland/gpu.rs) treats surface loss as failure, not recreation.
- [Windows process metrics](../../../crates/platform/src/process.rs) return `None`/empty and [battery state](../../../crates/platform/src/power.rs) returns false. [Daemon CPU sampling](../../../crates/daemon/src/lib.rs#L350) stops; [resources](../../../crates/daemon/src/live.rs#L263) substitutes zero CPU/RAM. [Offline cost](../../../crates/daemon/src/budget.rs#L204) falls back to wall time; copying [Wayland `spent`](../../../crates/platform/src/wayland.rs#L826) would feed zero to the [software guard](../../../crates/daemon/src/cost.rs#L207).

## Proposals for the Windows spec

- Use a replaceable presentation HWND per output. Drop textures/surface before destroying its window; use a fresh HWND across APIs, including fallback to a retained [BGRA canvas](../../../crates/render-cpu/src/lib.rs#L73) via [StretchDIBits](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-stretchdibits). Keep [DXGI](https://learn.microsoft.com/en-us/windows/win32/direct3darticles/dxgi-best-practices) and [Vulkan WSI](https://docs.vulkan.org/spec/latest/chapters/VK_KHR_surface/wsi.html) operations on the pumping thread to avoid synchronous message deadlocks.
- Start with low-power hardware, DX12 before Vulkan within a power class. Validate each output, compute limits and device creation; try remaining compatible hardware before `auto` fallback. Share only where compatible; log backend, driver, adapter and rejection reasons per output ([Wayland precedent](../../../crates/platform/src/wayland/gpu.rs)).
- [wgpu `LowPower`](https://docs.rs/crate/wgpu-core/30.0.2/source/src/instance.rs#571) sorts by device type, not [DXGI power preference](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_6/nf-dxgi1_6-idxgifactory6-enumadapterbygpupreference) (1803+). Align preview/check rankings with live selection; measure [cross-GPU presentation cost](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/for-best-performance--use-dxgi-flip-model) before adding adapter overrides or switching on AC changes.
- Select DX12 `Cpu` explicitly for WARP probes. Respect [backend filters](../../../crates/shader/src/adapter.rs): `WGPU_BACKEND=vulkan` excludes WARP. Report unavailable software via the [error wallpaper](../../adr/0024-shader-wallpapers.md), never silently substitute hardware for `cpu`.

### Recovery and pacing

- [Acquire](https://docs.rs/crate/wgpu/30.0.2/source/src/api/surface_texture.rs#48): defer timeout/occlusion without spinning; reconfigure outdated/suboptimal, recreate a lost surface only. [Configure](https://docs.rs/crate/wgpu/30.0.2/source/src/api/surface.rs#104) only at nonzero size with supported formats and no old frame outstanding.
- On device loss invalidate all dependent layers, kernels and runners; apply [renderer policy](../../adr/0021-auto-renderer-by-cost.md) to affected outputs only. Add loss handling to [software/offscreen devices](../../../crates/shader/src/lib.rs#L636); never reuse cached failed state or retry every frame. Preserve [shader-specific errors](../../../crates/render-gpu/src/cells.rs#L92).
- Feed [GetSystemPowerStatus](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getsystempowerstatus) into the [existing watcher](../../../crates/daemon/src/watch.rs#L245); distinguish unknown from offline. Keep [battery cap, fullscreen pause and demand-driven drawing](../../adr/0012-saving-resources.md) independent of swapchain pacing.

### Native resource reporting

- Use [GetProcessTimes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes) kernel + user deltas (100 ns, all threads) for [one-core percentages](../../../crates/daemon/src/usage.rs), including WARP workers. Use [GetProcessMemoryInfo](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-getprocessmemoryinfo) [`WorkingSetSize`, not private commit](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex) for resident bytes.
- Query [DXGI video memory](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/nf-dxgi1_4-idxgiadapter3-queryvideomemoryinfo) **inside each owning process**, per adapter/node. Keep local and non-local [`CurrentUsage` distinct from `Budget`](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/ns-dxgi1_4-dxgi_query_video_memory_info) and from [screen estimates](../../../crates/ipc/src/lib.rs#L240). [CLI app discovery](../../../crates/cli/src/resources.rs#L18) needs role identification and self-reported usage or `None`, not the CLI's DXGI reading. Decided in [ADR 0033](../../adr/0033-gpu-memory.md) (#41).

## Implementation for #36 (native verification pending)

- [ADR 0030](../../adr/0030-windows-gpu-windows.md): swapchains live on the Host thread and present into windows the
  shell thread owns; each API gets a fresh window ([shell](../../../crates/platform/src/windows/native/shell.rs)), and a GPU window is destroyed only after the Host reports its swapchain closed.
- [`Hardware`](../../../crates/platform/src/windows/native/graphics/hardware.rs) tries DX12, then Vulkan (probed only when DX12 can't serve), integrated before discrete,
  never `Cpu`. It shares one device per adapter, prefers mailbox presentation under the Host's per-screen pacing and catches the Vulkan surface panic.
- The [Host loop](../../../crates/platform/src/windows/native.rs) separates surface loss (fresh window) from device
  failure, each with bounded attempts ([ADR 0031](../../adr/0031-graphics-recovery.md), #39). `auto` follows ADR 0021 for non-shaders (#38; shaders: #37); adapter preferences are a later ticket.
- [Shared presentation](../../../crates/platform/src/gpu.rs) is the former Wayland swapchain code, parameterized by present mode.

## Unresolved gates — not tested

- Verify packaged imports and startup on clean 1809, current Windows 10 and 11 including 24H2. No whole-binary or Vulkan driver floor established. Exercise no Vulkan, FXC-only, supported DXC, WARP-only and no usable compute; resolve the [Vulkan panic path](https://docs.rs/crate/wgpu-hal/30.0.2/source/src/vulkan/instance.rs#507) before promising universal fallback.
- [CI](../../../.github/workflows/ci.yml#L47) requires Vulkan parity only on Linux. Add Windows `ASCIIMURAL_REQUIRE_GPU_TEST=1`, DX12 software [shader goldens](../../../crates/asciimural/tests/script_goldens.rs#L35) (≤1/255), then separate hardware DX12/Vulkan runs with `ASCIIMURAL_SHADER_ADAPTER=gpu`. Assert actual adapter class: [renderer parity](../../../crates/render-gpu/src/tests.rs) requests a default adapter, not necessarily hardware.

### Real desktop and performance

- Separately verify [native presentation](../../platforms.md#windows-10-and-11), CPU↔GPU swaps, mixed-DPI/hybrid hotplug, Explorer restart, sleep/resume and injected surface/device loss. Check unaffected screens continue and reported adapters/bytes reset; use logs and [offscreen images only](../../adr/0017-picture-tests.md).
- Repeat [release workloads](../../performance.md) at 1080p/4K, 12/6 px, single/multiple outputs, AC/battery, active/covered/idle. Record fps, CPU, working set, driver vs estimated bytes and [timestamps vs wall samples](../../../crates/render-gpu/src/cells.rs#L326). Verify [2 ms/5% shader budgets, scaling and throttling](../../../crates/daemon/src/cost.rs), especially WARP CPU attribution and stalled readback.
