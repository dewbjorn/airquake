use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Insets {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl Rect {
    fn right(self) -> i32 {
        self.left + self.width
    }

    fn bottom(self) -> i32 {
        self.top + self.height
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right() && y >= self.top && y < self.bottom()
    }
}

/// Whether the cursor at `x`,`y` rests on `edge` of `monitor`, within the stretch `along` covers.
/// An edge shared with another monitor does not count: the cursor passes straight through it.
pub fn touches_edge(x: i32, y: i32, monitor: Rect, along: Rect, edge: Edge, monitors: &[Rect]) -> bool {
    let (on_edge, beyond, within) = match edge {
        Edge::Top => (y == monitor.top, (x, y - 1), x >= along.left && x < along.right()),
        Edge::Bottom => (y == monitor.bottom() - 1, (x, y + 1), x >= along.left && x < along.right()),
        Edge::Left => (x == monitor.left, (x - 1, y), y >= along.top && y < along.bottom()),
        Edge::Right => (x == monitor.right() - 1, (x + 1, y), y >= along.top && y < along.bottom()),
    };
    on_edge && within && !monitors.iter().any(|m| m.contains(beyond.0, beyond.1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub number: u32,
    pub monitor: Rect,
    pub work: Rect,
    pub primary: bool,
}

/// `choice` is a monitor number, or `None` for the monitor under the cursor. The second value
/// names a chosen monitor that is not connected, in which case the cursor's monitor is used.
pub fn choose_screen(choice: Option<u32>, screens: &[Screen], cursor: Screen) -> (Screen, Option<u32>) {
    match choice {
        None => (cursor, None),
        Some(number) => match screens.iter().find(|s| s.number == number) {
            Some(screen) => (*screen, None),
            None => (cursor, Some(number)),
        },
    }
}

fn overlap_area(a: Rect, b: Rect) -> i64 {
    let width = a.right().min(b.right()) - a.left.max(b.left);
    let height = a.bottom().min(b.bottom()) - a.top.max(b.top);
    if width <= 0 || height <= 0 {
        return 0;
    }
    i64::from(width) * i64::from(height)
}

/// The screen that holds most of `rect`, or `None` when it is on no screen at all.
pub fn screen_for_rect(rect: Rect, screens: &[Screen]) -> Option<Screen> {
    screens
        .iter()
        .map(|s| (overlap_area(rect, s.monitor), s))
        .filter(|(area, _)| *area > 0)
        .max_by_key(|(area, _)| *area)
        .map(|(_, s)| *s)
}

/// The work area, stretched to the monitor edge the window slides from, so a taskbar on that edge is
/// covered instead of leaving the window floating above it.
pub fn slide_area(screen: &Screen, edge: Edge) -> Rect {
    let (m, w) = (screen.monitor, screen.work);
    match edge {
        Edge::Top => Rect { top: m.top, height: w.bottom() - m.top, ..w },
        Edge::Bottom => Rect { height: m.bottom() - w.top, ..w },
        Edge::Left => Rect { left: m.left, width: w.right() - m.left, ..w },
        Edge::Right => Rect { width: m.right() - w.left, ..w },
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
/// How far `visible` must move along the slide axis to sit flush against `area`'s slide edge.
pub fn offset_to_edge(visible: Rect, area: Rect, edge: Edge) -> i32 {
    match edge {
        Edge::Top => area.top - visible.top,
        Edge::Bottom => area.bottom() - visible.bottom(),
        Edge::Left => area.left - visible.left,
        Edge::Right => area.right() - visible.right(),
    }
}

pub fn shown_rect(work: Rect, width_pct: u32, height_pct: u32, edge: Edge) -> Rect {
    let width = (i64::from(work.width) * i64::from(width_pct) / 100) as i32;
    let height = (i64::from(work.height) * i64::from(height_pct) / 100) as i32;
    let centered_left = work.left + (work.width - width) / 2;
    let centered_top = work.top + (work.height - height) / 2;
    let (left, top) = match edge {
        Edge::Top => (centered_left, work.top),
        Edge::Bottom => (centered_left, work.bottom() - height),
        Edge::Left => (work.left, centered_top),
        Edge::Right => (work.right() - width, centered_top),
    };
    Rect { left, top, width, height }
}

// against the monitor, not the work area, so a bottom slide passes over the taskbar
pub fn hidden_rect(shown: Rect, monitor: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Top => Rect { top: monitor.top - shown.height, ..shown },
        Edge::Bottom => Rect { top: monitor.bottom(), ..shown },
        Edge::Left => Rect { left: monitor.left - shown.width, ..shown },
        Edge::Right => Rect { left: monitor.right(), ..shown },
    }
}

/// The size that grows when the user drags the window's free edge.
pub fn axis_len(rect: Rect, edge: Edge) -> i32 {
    match edge {
        Edge::Top | Edge::Bottom => rect.height,
        Edge::Left | Edge::Right => rect.width,
    }
}

/// `len` as a percentage of `total`, rounded and kept within the 10-100% the config allows.
pub fn size_pct(len: i32, total: i32) -> u32 {
    let pct = (i64::from(len) * 100 + i64::from(total) / 2) / i64::from(total);
    pct.clamp(10, 100) as u32
}

pub fn axis_pos(rect: Rect, edge: Edge) -> i32 {
    match edge {
        Edge::Top | Edge::Bottom => rect.top,
        Edge::Left | Edge::Right => rect.left,
    }
}

pub fn with_axis_pos(rect: Rect, edge: Edge, pos: i32) -> Rect {
    match edge {
        Edge::Top | Edge::Bottom => Rect { top: pos, ..rect },
        Edge::Left | Edge::Right => Rect { left: pos, ..rect },
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
/// The part of `window` that lies on `monitor`, relative to the window's top-left corner.
/// `None` when the whole window is on the monitor and needs no clipping.
pub fn clip_to(window: Rect, monitor: Rect) -> Option<Rect> {
    let left = window.left.max(monitor.left);
    let top = window.top.max(monitor.top);
    let right = window.right().min(monitor.right());
    let bottom = window.bottom().min(monitor.bottom());
    if left == window.left && top == window.top && right == window.right() && bottom == window.bottom() {
        return None;
    }
    if left >= right || top >= bottom {
        return Some(Rect::default());
    }
    Some(Rect { left: left - window.left, top: top - window.top, width: right - left, height: bottom - top })
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn with_insets(visible: Rect, insets: Insets) -> Rect {
    Rect {
        left: visible.left - insets.left,
        top: visible.top - insets.top,
        width: visible.width + insets.left + insets.right,
        height: visible.height + insets.top + insets.bottom,
    }
}

/// How far a window at `pos` is shown, from 0 at `hidden` to 1 at `shown`.
pub fn shown_fraction(pos: i32, hidden: i32, shown: i32) -> f64 {
    if hidden == shown {
        return 1.0;
    }
    (f64::from(pos - hidden) / f64::from(shown - hidden)).clamp(0.0, 1.0)
}

pub fn dim_alpha(dim_pct: u32, fraction: f64) -> u8 {
    (f64::from(dim_pct.min(100) * 255) * fraction.clamp(0.0, 1.0) / 100.0).round() as u8
}

pub fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[cfg_attr(windows, allow(dead_code))]
pub fn ease_in(t: f64) -> f64 {
    t.clamp(0.0, 1.0).powi(3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slide {
    pub from: i32,
    pub to: i32,
    pub duration_ms: u32,
}

impl Slide {
    pub fn at(&self, elapsed_ms: u32) -> i32 {
        if self.finished(elapsed_ms) {
            return self.to;
        }
        let t = ease_out(f64::from(elapsed_ms) / f64::from(self.duration_ms));
        self.from + (f64::from(self.to - self.from) * t).round() as i32
    }

    #[cfg_attr(windows, allow(dead_code))]
    /// Starts slow and leaves at full speed, for a slide that ends on screen: macOS keeps part
    /// of a window there, and an ease out would crawl over that last part before it goes.
    pub fn at_accelerating(&self, elapsed_ms: u32) -> i32 {
        if self.finished(elapsed_ms) {
            return self.to;
        }
        let t = ease_in(f64::from(elapsed_ms) / f64::from(self.duration_ms));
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

    const LEFT: Rect = Rect { left: -1920, top: 0, width: 1920, height: 1080 };
    const MAIN: Rect = Rect { left: 0, top: 0, width: 1920, height: 1080 };
    const HALF: Rect = Rect { left: 480, top: 0, width: 960, height: 540 };

    #[test]
    fn touches_the_top_edge_within_the_window_span() {
        assert!(touches_edge(960, 0, MAIN, HALF, Edge::Top, &[LEFT, MAIN]));
        assert!(!touches_edge(960, 1, MAIN, HALF, Edge::Top, &[LEFT, MAIN]));
        assert!(!touches_edge(100, 0, MAIN, HALF, Edge::Top, &[LEFT, MAIN]));
    }

    #[test]
    fn touches_the_bottom_and_right_edges_on_their_last_pixel() {
        let full = Rect { left: 0, top: 540, width: 1920, height: 540 };
        assert!(touches_edge(960, 1079, MAIN, full, Edge::Bottom, &[LEFT, MAIN]));
        let side = Rect { left: 960, top: 0, width: 960, height: 1080 };
        assert!(touches_edge(1919, 500, MAIN, side, Edge::Right, &[LEFT, MAIN]));
    }

    #[test]
    fn an_edge_shared_with_another_monitor_does_not_count() {
        let side = Rect { left: 0, top: 0, width: 960, height: 1080 };
        assert!(!touches_edge(0, 500, MAIN, side, Edge::Left, &[LEFT, MAIN]));
        assert!(touches_edge(-1920, 500, LEFT, Rect { left: -1920, ..side }, Edge::Left, &[LEFT, MAIN]));
    }

    #[test]
    fn shown_fraction_runs_from_hidden_to_shown() {
        assert_eq!(shown_fraction(-400, -400, 0), 0.0);
        assert_eq!(shown_fraction(-100, -400, 0), 0.75);
        assert_eq!(shown_fraction(0, -400, 0), 1.0);
        assert_eq!(shown_fraction(1040, 1040, 640), 0.0);
        assert_eq!(shown_fraction(840, 1040, 640), 0.5);
    }

    #[test]
    fn dim_alpha_scales_with_how_far_the_window_is_shown() {
        assert_eq!(dim_alpha(40, 1.0), 102);
        assert_eq!(dim_alpha(50, 1.0), 128);
        assert_eq!(dim_alpha(40, 0.5), 51);
        assert_eq!(dim_alpha(40, 0.0), 0);
        assert_eq!(dim_alpha(0, 1.0), 0);
    }

    #[test]
    fn full_width_40_percent() {
        assert_eq!(shown_rect(WORK, 100, 40, Edge::Top), Rect { left: 0, top: 0, width: 1920, height: 416 });
    }

    #[test]
    fn centered_on_offset_monitor_with_top_taskbar() {
        let work = Rect { left: 1920, top: 40, width: 2560, height: 1400 };
        assert_eq!(shown_rect(work, 50, 50, Edge::Top), Rect { left: 2560, top: 40, width: 1280, height: 700 });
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
    fn ease_in_shape() {
        assert_eq!(ease_in(0.0), 0.0);
        assert_eq!(ease_in(1.0), 1.0);
        assert_eq!(ease_in(0.5), 0.125);
        assert_eq!(ease_in(-1.0), 0.0);
    }

    #[test]
    fn accelerating_slide_positions() {
        let slide = Slide { from: 0, to: 400, duration_ms: 100 };
        assert_eq!(slide.at_accelerating(0), 0);
        assert_eq!(slide.at_accelerating(50), 50);
        assert_eq!(slide.at_accelerating(100), 400);
        assert_eq!(slide.at_accelerating(500), 400);
    }

    #[test]
    fn slide_positions() {
        let slide = Slide { from: -400, to: 0, duration_ms: 100 };
        assert_eq!(slide.at(0), -400);
        assert_eq!(slide.at(50), -50);
        assert_eq!(slide.at(100), 0);
        assert_eq!(slide.at(500), 0);
        assert!(!slide.finished(99));
        assert!(slide.finished(100));
    }

    #[test]
    fn zero_duration_slide_is_instant() {
        let slide = Slide { from: -400, to: 0, duration_ms: 0 };
        assert_eq!(slide.at(0), 0);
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

    const MONITOR: Rect = Rect { left: 0, top: 0, width: 1920, height: 1080 };

    #[test]
    fn shown_rect_hugs_each_edge_of_the_work_area() {
        assert_eq!(shown_rect(WORK, 50, 50, Edge::Bottom), Rect { left: 480, top: 520, width: 960, height: 520 });
        assert_eq!(shown_rect(WORK, 50, 50, Edge::Left), Rect { left: 0, top: 260, width: 960, height: 520 });
        assert_eq!(shown_rect(WORK, 50, 50, Edge::Right), Rect { left: 960, top: 260, width: 960, height: 520 });
    }

    #[test]
    fn slide_area_reaches_the_monitor_edge_on_the_slide_side_only() {
        let bottom_bar = Screen { number: 1, monitor: MONITOR, work: WORK, primary: true };
        assert_eq!(slide_area(&bottom_bar, Edge::Bottom), MONITOR);
        assert_eq!(slide_area(&bottom_bar, Edge::Top), WORK);
        assert_eq!(slide_area(&bottom_bar, Edge::Left), WORK);
        assert_eq!(slide_area(&bottom_bar, Edge::Right), WORK);
        let top_bar = Screen { work: Rect { top: 40, ..WORK }, ..bottom_bar };
        assert_eq!(slide_area(&top_bar, Edge::Top), MONITOR);
        assert_eq!(slide_area(&top_bar, Edge::Bottom), Rect { top: 40, height: 1040, ..MONITOR });
        let left_bar = Screen { work: Rect { left: 60, width: 1860, height: 1080, ..WORK }, ..bottom_bar };
        assert_eq!(slide_area(&left_bar, Edge::Left), MONITOR);
        assert_eq!(slide_area(&left_bar, Edge::Right), Rect { left: 60, width: 1860, ..MONITOR });
        assert_eq!(shown_rect(slide_area(&bottom_bar, Edge::Bottom), 50, 85, Edge::Bottom).bottom(), 1080);
    }

    #[test]
    fn offset_to_edge_moves_a_window_flush_with_the_slide_edge() {
        let raised = Rect { left: 480, top: 500, width: 960, height: 540 };
        assert_eq!(offset_to_edge(raised, MONITOR, Edge::Bottom), 40);
        assert_eq!(offset_to_edge(Rect { top: 12, ..raised }, MONITOR, Edge::Top), -12);
        assert_eq!(offset_to_edge(Rect { left: 30, ..raised }, MONITOR, Edge::Left), -30);
        assert_eq!(offset_to_edge(Rect { left: 950, ..raised }, MONITOR, Edge::Right), 10);
        assert_eq!(offset_to_edge(Rect { top: 540, ..raised }, MONITOR, Edge::Bottom), 0);
    }

    #[test]
    fn hidden_rect_is_just_past_the_monitor_edge() {
        let shown = Rect { left: 480, top: 520, width: 960, height: 520 };
        assert_eq!(hidden_rect(shown, MONITOR, Edge::Top), Rect { top: -520, ..shown });
        assert_eq!(hidden_rect(shown, MONITOR, Edge::Bottom), Rect { top: 1080, ..shown });
        assert_eq!(hidden_rect(shown, MONITOR, Edge::Left), Rect { left: -960, ..shown });
        assert_eq!(hidden_rect(shown, MONITOR, Edge::Right), Rect { left: 1920, ..shown });
    }

    #[test]
    fn slide_axis_follows_the_edge() {
        let r = Rect { left: 10, top: 20, width: 30, height: 40 };
        assert_eq!(axis_pos(r, Edge::Top), 20);
        assert_eq!(axis_pos(r, Edge::Bottom), 20);
        assert_eq!(axis_pos(r, Edge::Left), 10);
        assert_eq!(with_axis_pos(r, Edge::Right, 99), Rect { left: 99, ..r });
        assert_eq!(with_axis_pos(r, Edge::Top, 99), Rect { top: 99, ..r });
    }

    #[test]
    fn axis_len_is_height_for_top_and_bottom_and_width_for_the_sides() {
        let r = Rect { left: 0, top: 0, width: 30, height: 40 };
        assert_eq!(axis_len(r, Edge::Top), 40);
        assert_eq!(axis_len(r, Edge::Bottom), 40);
        assert_eq!(axis_len(r, Edge::Left), 30);
        assert_eq!(axis_len(r, Edge::Right), 30);
    }

    #[test]
    fn size_pct_rounds_and_stays_in_range() {
        assert_eq!(size_pct(520, 1040), 50);
        assert_eq!(size_pct(343, 1040), 33);
        assert_eq!(size_pct(836, 1040), 80);
        assert_eq!(size_pct(5, 1040), 10);
        assert_eq!(size_pct(1200, 1040), 100);
    }

    #[test]
    fn size_pct_inverts_shown_rect() {
        for pct in 10..=100 {
            let shown = shown_rect(WORK, 100, pct, Edge::Top);
            assert_eq!(size_pct(shown.height, WORK.height), pct);
        }
    }

    #[test]
    fn clip_is_none_when_inside_the_monitor() {
        assert_eq!(clip_to(Rect { left: 10, top: 10, width: 100, height: 100 }, MONITOR), None);
    }

    #[test]
    fn clip_keeps_only_the_part_on_the_monitor_in_window_coordinates() {
        let window = Rect { left: 1820, top: 100, width: 300, height: 200 };
        assert_eq!(clip_to(window, MONITOR), Some(Rect { left: 0, top: 0, width: 100, height: 200 }));
        let above = Rect { left: 0, top: -150, width: 300, height: 200 };
        assert_eq!(clip_to(above, MONITOR), Some(Rect { left: 0, top: 150, width: 300, height: 50 }));
    }

    #[test]
    fn clip_is_empty_when_fully_off_the_monitor() {
        let window = Rect { left: 0, top: -300, width: 300, height: 200 };
        assert_eq!(clip_to(window, MONITOR), Some(Rect::default()));
    }

    #[test]
    fn edge_names_in_config() {
        assert_eq!(serde_json::from_str::<Edge>("\"bottom\"").unwrap(), Edge::Bottom);
        assert_eq!(serde_json::to_string(&Edge::Left).unwrap(), "\"left\"");
    }

    fn screen(number: u32, left: i32) -> Screen {
        let monitor = Rect { left, top: 0, width: 1920, height: 1080 };
        Screen { number, monitor, work: Rect { height: 1040, ..monitor }, primary: number == 1 }
    }

    #[test]
    fn choose_screen_by_number_or_cursor() {
        let screens = [screen(1, 0), screen(2, 1920)];
        let cursor = screens[1];
        assert_eq!(choose_screen(None, &screens, cursor), (cursor, None));
        assert_eq!(choose_screen(Some(1), &screens, cursor), (screens[0], None));
    }

    #[test]
    fn screen_for_rect_picks_the_screen_holding_most_of_the_window() {
        let screens = [screen(1, 0), screen(2, 1920)];
        let mostly_right = Rect { left: 1800, top: 0, width: 600, height: 400 };
        assert_eq!(screen_for_rect(mostly_right, &screens), Some(screens[1]));
        let mostly_left = Rect { left: 1500, top: 0, width: 600, height: 400 };
        assert_eq!(screen_for_rect(mostly_left, &screens), Some(screens[0]));
    }

    #[test]
    fn screen_for_rect_is_none_off_every_screen() {
        let screens = [screen(1, 0)];
        assert_eq!(screen_for_rect(Rect { left: 0, top: -500, width: 300, height: 400 }, &screens), None);
        assert_eq!(screen_for_rect(Rect { left: 1920, top: 0, width: 300, height: 400 }, &screens), None);
    }

    #[test]
    fn missing_screen_falls_back_to_cursor_and_says_which() {
        let screens = [screen(1, 0)];
        assert_eq!(choose_screen(Some(3), &screens, screens[0]), (screens[0], Some(3)));
    }
}
