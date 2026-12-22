//! One bounded retry burst per desktop change, independent of frame pacing.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crate::ScreenId;

const DELAYS_MS: [u64; 4] = [200, 400, 800, 1_600];

#[derive(Default)]
pub(super) struct Retry {
    deadline: Option<Instant>,
    failures: usize,
    awaiting_paint: BTreeSet<ScreenId>,
}

impl Retry {
    pub fn request(&mut self, at: Instant) {
        if self.deadline.is_none() {
            self.deadline = Some(at);
            self.failures = 0;
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn failed(&mut self, now: Instant) {
        self.deadline = DELAYS_MS
            .get(self.failures)
            .map(|&ms| now + Duration::from_millis(ms));
        self.failures += 1;
    }

    pub fn succeeded(&mut self, mut connected: impl FnMut(ScreenId) -> bool) {
        self.deadline = None;
        self.awaiting_paint.retain(|&id| connected(id));
        if !self.awaiting_presentation() {
            self.failures = 0;
        }
    }

    pub fn awaiting_presentation(&self) -> bool {
        !self.awaiting_paint.is_empty()
    }

    pub fn presentation_failed(&mut self, id: ScreenId, now: Instant) {
        self.awaiting_paint.insert(id);
        // A newly attached HWND that fails its first present is part of the
        // same failure burst, not proof that the previous retry succeeded.
        if self.deadline.is_none() && self.failures <= DELAYS_MS.len() {
            self.failed(now);
        }
    }

    /// True when the last affected view has proved that presentation works.
    pub fn presented(&mut self, id: ScreenId) -> bool {
        if self.awaiting_paint.remove(&id)
            && !self.awaiting_presentation()
            && self.deadline.is_none()
        {
            self.failures = 0;
            return true;
        }
        false
    }
}
