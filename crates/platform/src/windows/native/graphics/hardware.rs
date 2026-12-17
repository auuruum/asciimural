//! Hardware swapchains on Explorer-hosted windows with wgpu: DirectX 12
//! first, Vulkan as the compatible alternative. One device per adapter,
//! shared by every output it can present to. Runs on the Host thread; the
//! shell thread owns and pumps the windows.

use std::collections::BTreeMap;
use std::num::NonZeroIsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use asciimural_render_gpu::{Renderer, ShaderError};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use wgpu::PresentMode;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

use super::{Api, Failure, Graphics, Kept, Lost, NativeWindow, Shown};
use crate::gpu::{Surface, adapter_name, surface_config};
use crate::{Adapters, Frame, ScreenId, Waker};

/// The Host loop paces each screen at its own refresh rate. A mailbox
/// swapchain never blocks one screen on another's vblank; DXGI presents it
/// with sync interval 0 and no tearing.
const PRESENT: &[PresentMode] = &[PresentMode::Mailbox, PresentMode::Fifo];

impl Api {
    fn backends(self) -> wgpu::Backends {
        match self {
            Api::Dx12 => wgpu::Backends::DX12,
            Api::Vulkan => wgpu::Backends::VULKAN,
        }
    }
}

struct Device {
    api: Api,
    adapter: wgpu::Adapter,
    name: String,
    renderer: Renderer,
}

pub(in crate::windows) struct Hardware {
    wake: Waker,
    instances: BTreeMap<Api, wgpu::Instance>,
    devices: BTreeMap<u32, Device>,
    next_device: u32,
    /// Each GPU screen's device and swapchain.
    screens: BTreeMap<ScreenId, (u32, Surface)>,
    /// The adapter `next_api` found, for the `open` that follows: listing
    /// adapters again would wake a sleeping discrete GPU a second time.
    /// Never a discrete GPU, which holding on to could keep awake.
    found: Option<(Api, wgpu::Adapter)>,
}

impl Hardware {
    pub fn new(wake: Waker) -> Self {
        Self {
            wake,
            instances: BTreeMap::new(),
            devices: BTreeMap::new(),
            next_device: 0,
            screens: BTreeMap::new(),
            found: None,
        }
    }

    /// `None` when `WGPU_BACKEND` excludes the API.
    fn instance(&mut self, api: Api) -> Option<wgpu::Instance> {
        let enabled = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
        if !enabled.contains(api.backends()) {
            return None;
        }
        let instance = self.instances.entry(api).or_insert_with(|| {
            wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: api.backends(),
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            })
        });
        Some(instance.clone())
    }

    /// Hardware adapters for `api`, low-power first: a wallpaper is light
    /// work. WARP and other software adapters never qualify. wgpu opens
    /// every adapter briefly to read its limits, even a discrete GPU that
    /// isn't used in the end.
    fn hardware(&mut self, api: Api) -> Vec<wgpu::Adapter> {
        let Some(instance) = self.instance(api) else {
            return Vec::new();
        };
        let mut adapters: Vec<_> = pollster::block_on(instance.enumerate_adapters(api.backends()))
            .into_iter()
            .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
            .collect();
        adapters.sort_by_key(|a| match a.get_info().device_type {
            wgpu::DeviceType::IntegratedGpu => 0,
            wgpu::DeviceType::DiscreteGpu => 1,
            _ => 2,
        });
        adapters
    }

    /// Closes devices no screen uses, then instances without devices.
    fn drop_idle(&mut self) {
        let screens = &self.screens;
        self.devices.retain(|key, device| {
            let used = screens.values().any(|(k, _)| k == key);
            if !used {
                log::info!("no screen presents with {}; closing it", device.name);
            }
            used
        });
        let (devices, found) = (&self.devices, &self.found);
        self.instances.retain(|api, _| {
            devices.values().any(|d| d.api == *api) || found.as_ref().is_some_and(|f| f.0 == *api)
        });
    }
}

fn kept(surface: &Surface) -> Option<Kept> {
    let (grid, placement, background) = surface.picture()?;
    Some(Kept {
        grid,
        placement,
        background,
    })
}

fn same_adapter(a: &wgpu::Adapter, b: &wgpu::Adapter) -> bool {
    let (a, b) = (a.get_info(), b.get_info());
    (a.backend, a.vendor, a.device, &a.name) == (b.backend, b.vendor, b.device, &b.name)
}

fn create_surface(
    instance: &wgpu::Instance,
    window: NativeWindow,
) -> Result<wgpu::Surface<'static>, String> {
    let hwnd = NonZeroIsize::new(window.hwnd as isize).ok_or("no window to present to")?;
    let mut handle = Win32WindowHandle::new(hwnd);
    // SAFETY: the module handle of this executable; nothing is released.
    handle.hinstance = NonZeroIsize::new(unsafe { GetModuleHandleW(std::ptr::null()) } as isize);
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
        raw_window_handle: RawWindowHandle::Win32(handle),
    };
    // wgpu-hal 30 panics instead of returning an error when a Vulkan
    // driver can't create a Win32 surface. Keep the daemon alive.
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the shell thread destroys this window only after the
        // Host closed every surface on it (`Request::Release`).
        unsafe { instance.create_surface_unsafe(target) }
    }))
    .map_err(|_| "the GPU driver failed to create a window surface".to_owned())?
    .map_err(|e| format!("can't create a GPU surface: {e}"))
}

impl Graphics for Hardware {
    fn next_api(&mut self, tried: &[Api]) -> Option<Api> {
        let api = [Api::Dx12, Api::Vulkan].into_iter().find(|&api| {
            if tried.contains(&api) {
                return false;
            }
            if self.devices.values().any(|d| d.api == api)
                || self.found.as_ref().is_some_and(|f| f.0 == api)
            {
                return true;
            }
            let Some(adapter) = self.hardware(api).into_iter().next() else {
                return false;
            };
            if adapter.get_info().device_type != wgpu::DeviceType::DiscreteGpu {
                self.found = Some((api, adapter));
            }
            true
        });
        self.drop_idle();
        api
    }

    fn open(&mut self, id: ScreenId, api: Api, window: NativeWindow) -> Result<(), String> {
        let instance = self
            .instance(api)
            .ok_or_else(|| format!("WGPU_BACKEND excludes {}", api.name()))?;
        let found = self.found.take().filter(|f| f.0 == api).map(|f| f.1);
        let result = (|| {
            let surface = create_surface(&instance, window)?;
            // Share an open device when its adapter can present here.
            for (&key, device) in &self.devices {
                if device.api == api && device.adapter.is_surface_supported(&surface) {
                    let config = surface_config(&surface, &device.adapter, PRESENT)?;
                    log::info!("screen {id}: sharing {}", device.name);
                    return Ok((key, Surface::new(surface, config)));
                }
            }
            let mut error = format!(
                "no {} hardware adapter can present on this display",
                api.name()
            );
            let mut refused = Vec::new();
            // List the other adapters only if the one found earlier fails.
            let mut listed = found.is_none();
            let mut adapters = match found {
                Some(adapter) => vec![adapter],
                None => self.hardware(api),
            }
            .into_iter();
            loop {
                let Some(adapter) = adapters.next() else {
                    if std::mem::replace(&mut listed, true) {
                        break;
                    }
                    adapters = self.hardware(api).into_iter();
                    continue;
                };
                let mut opened = self.devices.values().map(|d| &d.adapter);
                if opened.any(|a| same_adapter(a, &adapter))
                    || refused.iter().any(|a| same_adapter(a, &adapter))
                    || !adapter.is_surface_supported(&surface)
                {
                    continue;
                }
                let wake = self.wake.clone();
                let opened = surface_config(&surface, &adapter, PRESENT)
                    .and_then(|config| Ok((config, Renderer::new(&adapter, move || wake.wake())?)));
                match opened {
                    Ok((config, renderer)) => {
                        let name = adapter_name(&adapter);
                        log::info!("GPU device: {name}");
                        let key = self.next_device;
                        self.next_device += 1;
                        self.devices.insert(
                            key,
                            Device {
                                api,
                                adapter,
                                name,
                                renderer,
                            },
                        );
                        return Ok((key, Surface::new(surface, config)));
                    }
                    Err(e) => {
                        error = format!("{}: {e}", adapter_name(&adapter));
                        refused.push(adapter);
                    }
                }
            }
            Err(error)
        })();
        match result {
            Ok(screen) => {
                self.screens.insert(id, screen);
                Ok(())
            }
            Err(error) => {
                self.drop_idle();
                Err(error)
            }
        }
    }

    fn draw(
        &mut self,
        id: ScreenId,
        frame: &Frame<'_>,
        size: (u32, u32),
        force: bool,
    ) -> Result<Shown, Failure> {
        let (key, surface) = self
            .screens
            .get_mut(&id)
            .ok_or_else(|| Failure::Surface("no GPU swapchain".into()))?;
        let device = self
            .devices
            .get_mut(key)
            .ok_or_else(|| Failure::Device("no GPU device".into()))?;
        // A healthy device means the window's swapchain failed.
        let failure = |renderer: &Renderer, error: String| match renderer.check() {
            Ok(()) => Failure::Surface(error),
            Err(_) => Failure::Device(error),
        };
        if force {
            surface.forget();
        }
        if surface.shows(frame, size) {
            return Ok(Shown::Unchanged);
        }
        let texture = match surface.acquire(&device.renderer, size) {
            Ok(Some(texture)) => texture,
            Ok(None) => return Ok(Shown::Later),
            Err(e) => return Err(failure(&device.renderer, e)),
        };
        match surface.draw(&mut device.renderer, frame, &texture, size) {
            Ok(()) => {}
            Err(ShaderError::Shader(e)) => return Err(Failure::Shader(e)),
            Err(ShaderError::Compute(e)) => return Err(Failure::Compute(e)),
            Err(ShaderError::Gpu(e)) => return Err(failure(&device.renderer, e)),
        }
        device.renderer.queue().present(texture);
        device.renderer.check().map_err(Failure::Device)?;
        Ok(Shown::Presented)
    }

    fn gpu_time(&mut self, id: ScreenId) -> Option<Duration> {
        self.screens.get_mut(&id)?.1.take_gpu_time()
    }

    fn close(&mut self, id: ScreenId) -> Option<Kept> {
        self.found = None;
        // Drop the swapchain before the shell may destroy its window.
        let shown = self
            .screens
            .remove(&id)
            .and_then(|(_, surface)| kept(&surface));
        self.drop_idle();
        shown
    }

    fn failures(&mut self) -> Vec<Lost> {
        let failed: Vec<(u32, String)> = self
            .devices
            .iter()
            .filter_map(|(&key, d)| d.renderer.check().err().map(|e| (key, e)))
            .collect();
        let mut screens = Vec::new();
        for (key, error) in failed {
            log::warn!("{} failed: {error}", self.devices[&key].name);
            self.screens.retain(|&id, (k, surface)| {
                let lost = *k == key;
                if lost {
                    screens.push(Lost {
                        id,
                        error: error.clone(),
                        kept: kept(surface),
                    });
                }
                !lost
            });
        }
        self.drop_idle();
        screens
    }

    fn adapters(&self) -> Adapters {
        let names: Vec<_> = self.devices.values().map(|d| d.name.as_str()).collect();
        Adapters {
            gpu: (!names.is_empty()).then(|| names.join(", ")),
            gpu_memory: self
                .devices
                .values()
                .map(|d| d.renderer.memory_bytes())
                .sum(),
            software: None,
        }
    }

    fn video_memory(&self, id: ScreenId) -> u64 {
        self.screens.get(&id).map_or(0, |(_, s)| s.memory_bytes())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use asciimural_core::{Cell, Fit, Grid, Placement, Rgb};
    use asciimural_render_cpu::Font;
    use asciimural_shader::{Finish, GridSize, Input, Mouse, Program};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_sys::w;

    use super::*;
    use crate::{Picture, windows::native::graphics::Kind};

    /// One test at a time uses the hardware.
    fn exclusive() -> MutexGuard<'static, ()> {
        static GPU: Mutex<()> = Mutex::new(());
        GPU.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Two screens share one device. It closes with the last of them, and
    /// a closed screen hands back the picture it showed.
    #[test]
    fn hardware_presentation_shares_a_device_until_the_last_screen_closes() {
        let _gpu = exclusive();
        let mut hardware = Hardware::new(Waker::new(|| {}));
        let grid = Grid::new(2, 1, Cell::blank(Rgb::WHITE, Rgb::new(9, 30, 60)));
        let placement = Placement::for_art(2, 1, 64, 48, Font::bundled().cell_metrics(), Fit::Fit);
        let frame = Frame {
            picture: Picture::Grid(&grid),
            placement,
            background: Rgb::BLACK,
        };
        let Some(api) = hardware.next_api(&[]) else {
            eprintln!("shared device: skipped, no DirectX 12 or Vulkan hardware");
            return;
        };
        let windows = [1, 2].map(|id| (id, Hidden::new(api.window())));
        for (id, window) in &windows {
            assert_eq!(hardware.next_api(&[]), Some(api));
            let native = NativeWindow {
                hwnd: window.0 as usize,
                kind: api.window(),
            };
            if let Err(e) = hardware.open(*id, api, native) {
                eprintln!("shared device: skipped, {e}");
                return;
            }
        }
        assert_eq!(hardware.devices.len(), 1);
        let name = hardware.adapters().gpu.unwrap();
        eprintln!("shared device: {name}");
        assert!(hardware.draw(1, &frame, (64, 48), true).is_ok());
        let shown = hardware.draw(2, &frame, (64, 48), true).unwrap();
        let kept = hardware.close(2);
        if shown == Shown::Presented {
            assert_eq!(kept.unwrap().grid, grid);
        }
        assert_eq!(hardware.adapters().gpu, Some(name), "still open");
        assert!(hardware.draw(1, &frame, (64, 48), true).is_ok());
        hardware.close(1);
        assert_eq!(hardware.adapters(), Adapters::default());
        assert!(hardware.instances.is_empty());
    }

    /// A hidden, never-shown popup for one presentation API.
    struct Hidden(windows_sys::Win32::Foundation::HWND);

    impl Hidden {
        fn new(kind: Kind) -> Self {
            let style = if kind == Kind::Dxgi {
                WS_EX_NOREDIRECTIONBITMAP
            } else {
                0
            };
            // SAFETY: a system class and no creation data; the window is
            // destroyed by Drop on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    style | WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    std::ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    64,
                    48,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: created on this thread above.
            unsafe { DestroyWindow(self.0) };
        }
    }

    fn shader_frame<'a>(program: &'a Program, p: Placement, finish: &'a Finish) -> Frame<'a> {
        Frame {
            picture: Picture::Shader(crate::ShaderFrame {
                program,
                size: GridSize {
                    cols: p.cols as u32,
                    rows: p.rows as u32,
                    aspect: p.cell_aspect(),
                },
                input: Input {
                    scene: 1,
                    time: 0.0,
                    seed: 0,
                    mouse: Mouse::default(),
                    params: &[],
                },
                finish,
            }),
            placement: p,
            background: Rgb::BLACK,
        }
    }

    /// Presents a grid and a shader on every hardware API this machine offers, on a fresh
    /// hidden window each, and reports what actually ran. Software
    /// adapters (WARP) are never tried. `ASCIIMURAL_REQUIRE_GPU_TEST=
    /// hardware` fails instead of skipping.
    #[test]
    fn hardware_presentation_reports_the_adapter_or_why_it_skipped() {
        let _gpu = exclusive();
        let mut hardware = Hardware::new(Waker::new(|| {}));
        let grid = Grid::new(2, 1, Cell::blank(Rgb::WHITE, Rgb::new(9, 30, 60)));
        let placement = Placement::for_art(2, 1, 64, 48, Font::bundled().cell_metrics(), Fit::Fit);
        let wallpaper = asciimural_core::Wallpaper::parse(
            "asciimural 1\nkind = \"shader\"\nname = \"t\"\nabi = 1\n---\n@wgsl\n\
             fn cell(c: Cell) -> Out { return draw(35u, vec3f(1.0), vec3f(0.0)); }\n",
        )
        .unwrap()
        .wallpaper;
        let program = Program::compile(&wallpaper).unwrap();
        let finish = Finish::none();
        let covering = Placement::covering(12.0, 64, 48, Font::bundled().cell_metrics());
        let mut tried = Vec::new();
        let mut presented = Vec::new();
        while let Some(api) = hardware.next_api(&tried) {
            tried.push(api);
            let window = Hidden::new(api.window());
            let native = NativeWindow {
                hwnd: window.0 as usize,
                kind: api.window(),
            };
            if let Err(e) = hardware.open(1, api, native) {
                eprintln!("hardware presentation ({}): {e}", api.name());
                continue;
            }
            let frame = Frame {
                picture: Picture::Grid(&grid),
                placement,
                background: Rgb::BLACK,
            };
            let shown = match hardware.draw(1, &frame, (64, 48), true) {
                Ok(shown) => shown,
                Err(e) => panic!("{} drew nothing: {e:?}", api.name()),
            };
            let adapter = hardware.adapters().gpu.unwrap();
            eprintln!(
                "hardware presentation ({}): {shown:?} on {adapter}",
                api.name()
            );
            if shown == Shown::Presented {
                presented.push(adapter);
                assert!(hardware.video_memory(1) > 0);
                assert_eq!(
                    hardware.draw(1, &frame, (64, 48), false),
                    Ok(Shown::Unchanged)
                );
                let shader = shader_frame(&program, covering, &finish);
                assert_eq!(
                    hardware.draw(1, &shader, (64, 48), false),
                    Ok(Shown::Presented),
                    "a shader on the same swapchain"
                );
            }
            hardware.close(1);
            assert_eq!(hardware.adapters(), Adapters::default(), "device closed");
        }
        if presented.is_empty() {
            let required =
                std::env::var("ASCIIMURAL_REQUIRE_GPU_TEST").as_deref() == Ok("hardware");
            assert!(!required, "no hardware presentation ({tried:?} tried)");
            eprintln!("hardware presentation: skipped, no DirectX 12 or Vulkan hardware presented");
        }
    }
}
