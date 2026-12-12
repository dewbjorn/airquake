use std::time::{Duration, Instant};

/// Long enough that passing the edge on the way to a browser tab or a menu does not count.
pub const DWELL: Duration = Duration::from_millis(250);
/// Long enough to cross a gap or overshoot the window's border without it hiding.
pub const LEAVE: Duration = Duration::from_millis(500);

/// Fires once the cursor has stayed outside a peeked window for `LEAVE`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Leave {
    since: Option<Instant>,
}

impl Leave {
    pub fn update(&mut self, inside: bool, now: Instant) -> bool {
        if inside {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now.saturating_duration_since(since) >= LEAVE
    }
}

/// Fires once each time the cursor has rested on the edge for `DWELL`, and again only after it
/// has left the edge.
#[derive(Debug, Clone, Copy)]
pub struct EdgeDwell {
    since: Option<Instant>,
    armed: bool,
}

impl Default for EdgeDwell {
    fn default() -> EdgeDwell {
        EdgeDwell { since: None, armed: true }
    }
}

impl EdgeDwell {
    pub fn update(&mut self, touching: bool, now: Instant) -> bool {
        if !touching {
            *self = EdgeDwell::default();
            return false;
        }
        if !self.armed {
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < DWELL {
            return false;
        }
        self.armed = false;
        self.since = None;
        true
    }
}

/// The edge poll runs every 50 ms, so a failure that persists would show a toast on every tick.
/// Reports a failure once, and again only when its text changes or a poll has succeeded.
#[derive(Debug, Default)]
pub struct FailureLatch {
    last: Option<String>,
}

impl FailureLatch {
    pub fn fail(&mut self, text: &str) -> bool {
        if self.last.as_deref() == Some(text) {
            return false;
        }
        self.last = Some(text.to_owned());
        true
    }

    pub fn clear(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latch_reports_a_repeated_failure_once() {
        let mut latch = FailureLatch::default();
        assert!(latch.fail("denied"));
        assert!(!latch.fail("denied"));
        assert!(!latch.fail("denied"));
    }

    #[test]
    fn latch_reports_a_different_failure() {
        let mut latch = FailureLatch::default();
        latch.fail("denied");
        assert!(latch.fail("not found"));
    }

    #[test]
    fn latch_reports_again_after_a_success() {
        let mut latch = FailureLatch::default();
        latch.fail("denied");
        latch.clear();
        assert!(latch.fail("denied"));
    }

    #[test]
    fn leave_fires_after_the_cursor_stays_out() {
        let start = Instant::now();
        let mut leave = Leave::default();
        assert!(!leave.update(false, start));
        assert!(!leave.update(false, start + Duration::from_millis(400)));
        assert!(leave.update(false, start + LEAVE));
    }

    #[test]
    fn leave_restarts_when_the_cursor_comes_back() {
        let start = Instant::now();
        let mut leave = Leave::default();
        leave.update(false, start);
        assert!(!leave.update(true, start + Duration::from_millis(400)));
        assert!(!leave.update(false, start + Duration::from_millis(600)));
        assert!(leave.update(false, start + Duration::from_millis(600) + LEAVE));
    }

    #[test]
    fn fires_after_the_cursor_rests_on_the_edge() {
        let start = Instant::now();
        let mut dwell = EdgeDwell::default();
        assert!(!dwell.update(true, start));
        assert!(!dwell.update(true, start + Duration::from_millis(200)));
        assert!(dwell.update(true, start + DWELL));
    }

    #[test]
    fn passing_the_edge_does_not_fire() {
        let start = Instant::now();
        let mut dwell = EdgeDwell::default();
        assert!(!dwell.update(true, start));
        assert!(!dwell.update(false, start + Duration::from_millis(100)));
        assert!(!dwell.update(true, start + Duration::from_millis(200)));
        assert!(!dwell.update(true, start + Duration::from_millis(300)));
    }

    #[test]
    fn fires_once_until_the_cursor_leaves() {
        let start = Instant::now();
        let mut dwell = EdgeDwell::default();
        dwell.update(true, start);
        assert!(dwell.update(true, start + DWELL));
        assert!(!dwell.update(true, start + DWELL * 4));
        assert!(!dwell.update(false, start + DWELL * 5));
        dwell.update(true, start + DWELL * 6);
        assert!(dwell.update(true, start + DWELL * 7));
    }
}
