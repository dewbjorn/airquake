#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Insets {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub fn shown_rect(work: Rect, width_pct: u32, height_pct: u32) -> Rect {
    let width = (i64::from(work.width) * i64::from(width_pct) / 100) as i32;
    let height = (i64::from(work.height) * i64::from(height_pct) / 100) as i32;
    Rect { left: work.left + (work.width - width) / 2, top: work.top, width, height }
}

pub fn with_insets(visible: Rect, insets: Insets) -> Rect {
    Rect {
        left: visible.left - insets.left,
        top: visible.top - insets.top,
        width: visible.width + insets.left + insets.right,
        height: visible.height + insets.top + insets.bottom,
    }
}

pub fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slide {
    pub from: i32,
    pub to: i32,
    pub duration_ms: u32,
}

impl Slide {
    pub fn top_at(&self, elapsed_ms: u32) -> i32 {
        if self.finished(elapsed_ms) {
            return self.to;
        }
        let t = ease_out(f64::from(elapsed_ms) / f64::from(self.duration_ms));
        self.from + (f64::from(self.to - self.from) * t).round() as i32
    }

    pub fn finished(&self, elapsed_ms: u32) -> bool {
        elapsed_ms >= self.duration_ms
    }
}

pub fn slide_between(from: i32, to: i32, full_distance: i32, full_ms: u32) -> Slide {
    if full_distance <= 0 {
        return Slide { from, to, duration_ms: 0 };
    }
    let remaining = (to - from).abs().min(full_distance);
    let duration_ms = (u64::from(full_ms) * remaining as u64 / full_distance as u64) as u32;
    Slide { from, to, duration_ms }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { left: 0, top: 0, width: 1920, height: 1040 };

    #[test]
    fn full_width_40_percent() {
        assert_eq!(shown_rect(WORK, 100, 40), Rect { left: 0, top: 0, width: 1920, height: 416 });
    }

    #[test]
    fn centered_on_offset_monitor_with_top_taskbar() {
        let work = Rect { left: 1920, top: 40, width: 2560, height: 1400 };
        assert_eq!(shown_rect(work, 50, 50), Rect { left: 2560, top: 40, width: 1280, height: 700 });
    }

    #[test]
    fn insets_widen_the_rect() {
        let insets = Insets { left: 7, top: 0, right: 7, bottom: 7 };
        let visible = Rect { left: 0, top: 0, width: 1920, height: 416 };
        assert_eq!(with_insets(visible, insets), Rect { left: -7, top: 0, width: 1934, height: 423 });
    }

    #[test]
    fn ease_out_shape() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(0.5), 0.875);
        assert_eq!(ease_out(2.0), 1.0);
    }

    #[test]
    fn slide_positions() {
        let slide = Slide { from: -400, to: 0, duration_ms: 100 };
        assert_eq!(slide.top_at(0), -400);
        assert_eq!(slide.top_at(50), -50);
        assert_eq!(slide.top_at(100), 0);
        assert_eq!(slide.top_at(500), 0);
        assert!(!slide.finished(99));
        assert!(slide.finished(100));
    }

    #[test]
    fn zero_duration_slide_is_instant() {
        let slide = Slide { from: -400, to: 0, duration_ms: 0 };
        assert_eq!(slide.top_at(0), 0);
        assert!(slide.finished(0));
    }

    #[test]
    fn slide_between_full_distance_uses_full_duration() {
        assert_eq!(slide_between(-400, 0, 400, 150), Slide { from: -400, to: 0, duration_ms: 150 });
    }

    #[test]
    fn slide_between_reversal_is_proportional() {
        assert_eq!(slide_between(-100, -400, 400, 200), Slide { from: -100, to: -400, duration_ms: 150 });
    }

    #[test]
    fn slide_between_degenerate_distance_is_instant() {
        assert_eq!(slide_between(0, 0, 0, 150).duration_ms, 0);
    }
}
