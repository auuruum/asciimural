use std::io;

use x11rb::connection::Connection;
use x11rb::errors::ConnectError;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};

use super::{Compositor, Desktop, Evidence, Host, Session};

pub(super) fn probe(display: &str) -> Desktop {
    let mut facts = Desktop {
        session: Session::NonLocalX11,
        host: Host::X11NotImplemented,
        ..Desktop::default()
    };
    // x11rb may fall back to TCP even for ':0'. Force its Unix-only form
    // and reject arbitrary hosts/transports instead of connecting to them.
    let Some(local) = display
        .strip_prefix(':')
        .or_else(|| display.strip_prefix("unix:"))
        .or_else(|| display.strip_prefix("unix/:"))
    else {
        return facts;
    };
    facts.session = Session::X11Failed;
    let (number, screen) = local.split_once('.').unwrap_or((local, "0"));
    let (Ok(number), Ok(screen)) = (number.parse::<u16>(), screen.parse::<u16>()) else {
        return facts;
    };
    let (conn, screen) = match x11rb::connect(Some(&format!("unix/:{number}.{screen}"))) {
        Ok(result) => result,
        Err(err) => {
            match err {
                ConnectError::SetupFailed(_) | ConnectError::SetupAuthenticate(_) => {
                    facts.access = Evidence::Denied
                }
                ConnectError::IoError(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    facts.access = Evidence::Denied
                }
                _ => (),
            }
            return facts;
        }
    };
    facts.session = Session::X11;
    facts.access = Evidence::Present;
    let root = conn.setup().roots[screen].root;
    facts.compositor = match ewmh_window_manager(&conn, root) {
        Some(true) => Compositor::X11WindowManager,
        _ => super::wayland::compositor_hint(),
    };
    facts.displays = match conn
        .randr_query_version(1, 5)
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(version) if (version.major_version, version.minor_version) >= (1, 5) => match conn
            .randr_get_monitors(root, true)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(reply) if !reply.monitors.is_empty() => Evidence::Present,
            Some(_) => Evidence::Missing,
            None => Evidence::Failed,
        },
        // A logical X screen is not proof of attached monitors. Old or
        // nested servers can answer even with no physical display.
        _ => Evidence::Unknown,
    };
    facts
}

fn ewmh_window_manager(conn: &impl Connection, root: Window) -> Option<bool> {
    let atom = conn
        .intern_atom(true, b"_NET_SUPPORTING_WM_CHECK")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let check_window = |window| {
        let reply = conn
            .get_property(false, window, atom, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        reply.value32()?.next().filter(|&id| id != 0)
    };
    let child = check_window(root)?;
    Some(child != root && check_window(child) == Some(child))
}
