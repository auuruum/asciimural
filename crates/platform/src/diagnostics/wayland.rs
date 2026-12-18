use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

use super::{Compositor, Desktop, Evidence, Host, Session};

pub(super) fn compositor_hint() -> Compositor {
    let hint = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    for value in hint.split(':') {
        let compositor = match value.to_ascii_lowercase().as_str() {
            "hyprland" => Compositor::Hyprland,
            "sway" => Compositor::Sway,
            "niri" => Compositor::Niri,
            "kde" | "plasma" => Compositor::Plasma,
            "cosmic" => Compositor::Cosmic,
            "gnome" => Compositor::Gnome,
            _ => continue,
        };
        return compositor;
    }
    Compositor::Unknown
}

pub(super) fn probe(display: &Path) -> Desktop {
    let mut facts = Desktop {
        session: Session::WaylandFailed,
        compositor: compositor_hint(),
        ..Desktop::default()
    };
    // An inherited connection is normally single-owner. Don't adopt it or
    // send requests over a descriptor that might belong to the app.
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        facts.session = Session::InheritedWayland;
        return facts;
    }
    let socket = if display.is_absolute() {
        UnixStream::connect(display)
    } else if let Some(dir) =
        std::env::var_os("XDG_RUNTIME_DIR").filter(|p| Path::new(p).is_absolute())
    {
        UnixStream::connect(Path::new(&dir).join(display))
    } else {
        return facts;
    };
    let socket = match socket {
        Ok(socket) => socket,
        Err(err) => {
            if err.kind() == io::ErrorKind::PermissionDenied {
                facts.access = Evidence::Denied;
            }
            return facts;
        }
    };
    let Ok(conn) = Connection::from_socket(socket) else {
        return facts;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<OutputModes>(&conn) else {
        return facts;
    };
    facts.session = Session::Wayland;
    facts.access = Evidence::Present;
    let (host, outputs) = globals.contents().with_list(|list| {
        let has = |interface| {
            list.iter()
                .any(|g| g.interface == interface && g.version >= 1)
        };
        let host = if !has("zwlr_layer_shell_v1") {
            Host::NoLayerShell
        } else if !has("wl_compositor") || !has("wl_shm") {
            Host::WaylandGlobalsMissing
        } else {
            Host::LayerShell
        };
        let outputs = list
            .iter()
            .filter(|g| g.interface == "wl_output" && g.version >= 1)
            .map(|g| g.name)
            .take(128)
            .collect::<Vec<_>>();
        (host, outputs)
    });
    facts.host = host;
    facts.displays = if outputs.is_empty() {
        Evidence::Missing
    } else {
        for name in outputs {
            let _: wl_output::WlOutput = globals.registry().bind(name, 1, &queue.handle(), ());
        }
        let mut modes = OutputModes::default();
        match queue.roundtrip(&mut modes) {
            Ok(_) if modes.active => Evidence::Present,
            Ok(_) => Evidence::Unknown,
            Err(_) => Evidence::Failed,
        }
    };
    facts
}

#[derive(Default)]
struct OutputModes {
    active: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for OutputModes {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for OutputModes {
    fn event(
        this: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode {
            flags: WEnum::Value(flags),
            width,
            height,
            ..
        } = event
        {
            this.active |= flags.contains(wl_output::Mode::Current) && width > 0 && height > 0;
        }
    }
}
