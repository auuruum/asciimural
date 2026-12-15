//! Desktop availability is independent of manual pause and per-screen coverage.

#[derive(Clone, Copy, Default)]
pub struct Session {
    pub monitoring: bool,
    pub locked: Option<bool>,
    pub disconnected: bool,
    pub sleeping: bool,
    display_off: bool,
}

impl Session {
    pub fn suspended(self) -> bool {
        !self.monitoring
            || self.locked != Some(false)
            || self.disconnected
            || self.sleeping
            || self.display_off
    }

    /// GUID_SESSION_DISPLAY_STATUS describes the entire session, not a panel.
    pub fn display(&mut self, value: u32) {
        match value {
            0 => self.display_off = true,
            1 | 2 => self.display_off = false,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_wake_does_not_clear_a_lock_or_revive_dark_displays() {
        let mut state = Session::default();
        assert!(state.suspended()); // no session evidence yet
        state.locked = Some(false);
        assert!(state.suspended()); // a snapshot alone can miss the next lock
        state.monitoring = true;
        assert!(!state.suspended());
        state.locked = Some(true);
        state.sleeping = true;
        state.display(0);
        state.sleeping = false;
        assert!(state.suspended());
        state.locked = Some(false);
        state.display(99); // unknown is not confirmation of power-on
        assert!(state.suspended());
        state.display(2); // dimmed but usable
        assert!(!state.suspended());
        state.disconnected = true;
        state.display(1);
        assert!(state.suspended());
        state.locked = Some(true);
        state.disconnected = false;
        assert!(state.suspended());
    }
}
