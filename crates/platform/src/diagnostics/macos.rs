use objc2_core_graphics::{CGError, CGGetActiveDisplayList, CGSessionCopyCurrentDictionary};

use super::{Compositor, Desktop, Evidence, Host, Session};

pub(super) fn probe() -> Desktop {
    let mut facts = Desktop {
        session: Session::MacOsUnverified,
        host: Host::MacOsNotImplemented,
        ..Desktop::default()
    };
    // No dictionary is evidence of neither access nor denial. In particular,
    // an SSH job need not belong to the GUI session on the same machine.
    if CGSessionCopyCurrentDictionary().is_none() {
        return facts;
    }
    facts.session = Session::MacOs;
    facts.compositor = Compositor::WindowServer;
    facts.access = Evidence::Present;
    let (mut display, mut count) = (0, 0);
    // SAFETY: provide storage for one display ID and a writable count. The
    // API reads display topology, not pixels, and does not request permissions.
    facts.displays = match unsafe { CGGetActiveDisplayList(1, &mut display, &mut count) } {
        CGError::Success if count > 0 => Evidence::Present,
        CGError::Success => Evidence::Missing,
        _ => Evidence::Failed,
    };
    facts
}
