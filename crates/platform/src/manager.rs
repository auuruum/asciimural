//! Native desktop checks and activation for the manager, not wallpaper hosting.

/// Pass the launcher's foreground permission to the existing manager.
/// Windows may decline the request; never force focus or change unrelated windows.
pub fn allow_activation(pid: u32) {
    #[cfg(windows)]
    // SAFETY: this grants permission only; the OS validates the process ID.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
    }
    #[cfg(not(windows))]
    let _ = pid;
}

/// Check the desktop before launching a daemon, without reserving wallpaper
/// ownership or touching the profile. A backend can still fail after this.
pub async fn check_wallpaper() -> Result<(), String> {
    #[cfg(windows)]
    {
        // A manager window can run before Explorer finishes starting. Leave
        // shell readiness to the daemon's bounded desktop recovery.
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Err(
            "Live wallpapers aren't supported on macOS yet. The library still works offline."
                .into(),
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        wayland::check_wallpaper().await
    }
}

/// Activate an existing Wayland surface with the new launcher's token.
/// Unlike winit's `focus_window` (a no-op on Wayland), xdg-activation lets
/// the compositor apply its focus-stealing policy.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn activate_wayland(
    display: raw_window_handle::DisplayHandle<'_>,
    window: raw_window_handle::WindowHandle<'_>,
    token: &str,
) -> Result<(), String> {
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) =
        (display.as_raw(), window.as_raw())
    else {
        return Ok(());
    };
    if token.is_empty() {
        return Ok(()); // No launcher permission; never invent an input serial.
    }
    // SAFETY: both borrowed handles remain live throughout this call. The
    // guest backend neither owns nor disconnects winit's display. Only our
    // private queue is dispatched; the borrowed surface is never destroyed.
    unsafe { wayland::activate(display.display.as_ptr(), window.surface.as_ptr(), token) }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod wayland {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use smithay_client_toolkit::reexports::protocols::xdg::activation::v1::client::xdg_activation_v1;
    use smithay_client_toolkit::reexports::{
        calloop::EventLoop, calloop_wayland_source::WaylandSource,
    };
    use wayland_client::{
        Connection, Dispatch, Proxy, QueueHandle,
        protocol::{wl_callback, wl_registry, wl_surface},
    };

    const DEADLINE: Duration = Duration::from_secs(2);

    pub(super) async fn check_wallpaper() -> Result<(), String> {
        let error = |e: &dyn std::fmt::Display| format!("Can't check Wayland playback: {e}");
        let path = std::env::var_os("WAYLAND_DISPLAY").map(PathBuf::from).ok_or(
            "Live wallpapers aren't supported on X11 yet. Use a Wayland session with layer-shell.",
        )?;
        let path = if path.is_absolute() {
            path
        } else {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .ok_or("Can't locate the Wayland display: XDG_RUNTIME_DIR isn't an absolute path.")?
                .join(path)
        };
        // Never consume an inherited WAYLAND_SOCKET: a probe and a daemon
        // each need their own connection.
        let socket = tokio::time::timeout(DEADLINE, tokio::net::UnixStream::connect(path))
            .await
            .map_err(|e| error(&e))?
            .map_err(|e| error(&e))?;
        let conn = Connection::from_socket(socket.into_std().map_err(|e| error(&e))?)
            .map_err(|e| error(&e))?;
        let queue = conn.new_event_queue();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());
        let _sync = display.sync(&qh, ());
        let mut state = Globals::default();
        let mut events = EventLoop::try_new().map_err(|e| error(&e))?;
        WaylandSource::new(conn, queue)
            .insert(events.handle())
            .map_err(|e| error(&e))?;
        let until = Instant::now() + DEADLINE;
        while !state.done {
            let wait = until.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return Err("The Wayland compositor didn't answer the playback check.".into());
            }
            events.dispatch(wait, &mut state).map_err(|e| error(&e))?;
        }
        if state.layer_shell {
            Ok(())
        } else {
            Err(
                "This Wayland desktop doesn't offer layer-shell. The library still works offline."
                    .into(),
            )
        }
    }

    pub(super) unsafe fn activate(
        display: *mut std::ffi::c_void,
        surface: *mut std::ffi::c_void,
        token: &str,
    ) -> Result<(), String> {
        use wayland_client::backend::{Backend, ObjectId};
        // SAFETY: the caller keeps the borrowed native window and display alive.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let conn = Connection::from_backend(backend);
        // SAFETY: this is the live wl_surface supplied by winit, not an owned proxy.
        let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.cast()) }
            .map_err(|e| e.to_string())?;
        let surface = wl_surface::WlSurface::from_id(&conn, id).map_err(|e| e.to_string())?;
        let queue = conn.new_event_queue();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let _sync = conn.display().sync(&qh, ());
        let mut state = Globals::default();
        let mut events = EventLoop::try_new().map_err(|e| e.to_string())?;
        WaylandSource::new(conn.clone(), queue)
            .insert(events.handle())
            .map_err(|e| e.to_string())?;
        let until = Instant::now() + DEADLINE;
        while !state.done {
            let wait = until.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return Err("The compositor didn't answer the activation request.".into());
            }
            events
                .dispatch(wait, &mut state)
                .map_err(|e| e.to_string())?;
        }
        if let Some(activation) = state.activation {
            activation.activate(token.to_owned(), &surface);
            activation.destroy();
        }
        conn.flush().map_err(|e| e.to_string())
    }

    #[derive(Default)]
    struct Globals {
        layer_shell: bool,
        activation: Option<xdg_activation_v1::XdgActivationV1>,
        done: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name, interface, ..
            } = event
            {
                state.layer_shell |= interface == "zwlr_layer_shell_v1";
                if interface == "xdg_activation_v1" {
                    state.activation = Some(registry.bind(name, 1, qh, ()));
                }
            }
        }
    }

    impl Dispatch<xdg_activation_v1::XdgActivationV1, ()> for Globals {
        fn event(
            _: &mut Self,
            _: &xdg_activation_v1::XdgActivationV1,
            _: xdg_activation_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_callback::WlCallback, ()> for Globals {
        fn event(
            state: &mut Self,
            _: &wl_callback::WlCallback,
            _: wl_callback::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            state.done = true;
        }
    }
}
