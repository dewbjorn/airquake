use std::time::{Duration, Instant};

/// Long enough that passing the edge on the way to a browser tab or a menu does not count.
pub const DWELL: Duration = Duration::from_millis(250);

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

#[cfg(test)]
mod tests {
    use super::*;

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
