//! No ownership lock, Explorer messages, windows, hooks or input capture.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_READOBJECTS, GetProcessWindowStation, GetUserObjectInformationW,
    OpenInputDesktop, UOI_FLAGS, USEROBJECTFLAGS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;

use super::{Explorer, displays, session};
use crate::diagnostics::{Compositor, Desktop, Evidence, Host, Session};

pub(crate) fn diagnose_desktop() -> Desktop {
    let mut facts = Desktop::default();
    match visible_station() {
        Ok(false) => {
            facts.access = Evidence::Missing;
            return facts;
        }
        Err(access) => {
            facts.session = Session::WindowsFailed;
            facts.access = access;
            return facts;
        }
        Ok(true) => (),
    }
    facts.session = match session::query() {
        Some(state) if state.locked || state.disconnected => Session::InactiveWindows,
        Some(_) => Session::Windows,
        None => Session::WindowsUnverified,
    };
    facts.access = input_desktop_access();
    facts.displays = match displays::active_paths() {
        Ok((paths, _)) if paths.is_empty() => Evidence::Missing,
        Ok(_) => Evidence::Present,
        Err(ERROR_ACCESS_DENIED) => Evidence::Denied,
        Err(_) => Evidence::Failed,
    };
    match Explorer::find() {
        Ok(explorer) => {
            facts.compositor = Compositor::Explorer;
            facts.host = match explorer.slot() {
                Ok(slot) if slot.after == 0 => Host::ExplorerClassic,
                Ok(_) => Host::ExplorerRaised,
                Err(_) => Host::ExplorerSlotUnknown,
            };
        }
        Err(_) => facts.host = Host::NoExplorer,
    }
    facts
}

fn visible_station() -> Result<bool, Evidence> {
    let mut flags = USEROBJECTFLAGS::default();
    // SAFETY: the window station is a borrowed handle; the flags buffer is
    // writable and sized for UOI_FLAGS. No desktop is opened or switched.
    unsafe {
        let station = GetProcessWindowStation();
        if station.is_null()
            || GetUserObjectInformationW(
                station,
                UOI_FLAGS,
                (&raw mut flags).cast(),
                size_of::<USEROBJECTFLAGS>() as u32,
                null_mut(),
            ) == 0
        {
            return Err(last_error());
        }
    }
    Ok(flags.dwFlags & WSF_VISIBLE as u32 != 0)
}

fn input_desktop_access() -> Evidence {
    // SAFETY: only request read-object access. Release a successful handle
    // without setting the thread desktop, reading input or registering hooks.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            last_error()
        } else {
            CloseDesktop(desktop);
            Evidence::Present
        }
    }
}

fn last_error() -> Evidence {
    match std::io::Error::last_os_error().kind() {
        std::io::ErrorKind::PermissionDenied => Evidence::Denied,
        _ => Evidence::Failed,
    }
}
