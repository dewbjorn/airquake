use crate::config::{AppConfig, Monitor};
use crate::geometry::{self, Edge, Rect, Screen};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseKind {
    Hidden,
    Shown,
    SlidingIn,
    SlidingOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleAction {
    Show,
    Hide,
    Focus,
}

pub fn toggle_action(kind: PhaseKind, focused: bool) -> ToggleAction {
    match kind {
        PhaseKind::Hidden | PhaseKind::SlidingOut => ToggleAction::Show,
        PhaseKind::SlidingIn => ToggleAction::Hide,
        PhaseKind::Shown if focused => ToggleAction::Hide,
        PhaseKind::Shown => ToggleAction::Focus,
    }
}

/// The config after the user moved the window to `screen`, and, when `resized`, dragged its free
/// edge to make it `visible`. Apps that follow the mouse keep doing so. Only the slide axis size is
/// taken, the other one is not resizable from the free edge.
pub fn followed_config(cfg: &AppConfig, screen: &Screen, visible: Rect, resized: bool) -> AppConfig {
    let mut next = cfg.clone();
    if let Monitor::Number(_) = cfg.monitor {
        next.monitor = Monitor::Number(screen.number);
    }
    if resized {
        match cfg.slide_from {
            Edge::Top | Edge::Bottom => next.height_pct = geometry::size_pct(visible.height, screen.work.height),
            Edge::Left | Edge::Right => next.width_pct = geometry::size_pct(visible.width, screen.work.width),
        }
    }
    next
}

pub fn should_hide(app_pid: u32, foreground_pid: u32, hide_on_focus_loss: bool) -> bool {
    hide_on_focus_loss && foreground_pid != 0 && foreground_pid != app_pid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_action_hidden_shows() {
        assert_eq!(toggle_action(PhaseKind::Hidden, false), ToggleAction::Show);
        assert_eq!(toggle_action(PhaseKind::Hidden, true), ToggleAction::Show);
    }

    #[test]
    fn toggle_action_shown_and_focused_hides() {
        assert_eq!(toggle_action(PhaseKind::Shown, true), ToggleAction::Hide);
    }

    #[test]
    fn toggle_action_shown_unfocused_focuses() {
        assert_eq!(toggle_action(PhaseKind::Shown, false), ToggleAction::Focus);
    }

    #[test]
    fn toggle_action_mid_slide_reverses() {
        assert_eq!(toggle_action(PhaseKind::SlidingIn, false), ToggleAction::Hide);
        assert_eq!(toggle_action(PhaseKind::SlidingIn, true), ToggleAction::Hide);
        assert_eq!(toggle_action(PhaseKind::SlidingOut, false), ToggleAction::Show);
        assert_eq!(toggle_action(PhaseKind::SlidingOut, true), ToggleAction::Show);
    }

    fn screen(number: u32) -> Screen {
        let monitor = Rect { left: 1920 * (number as i32 - 1), top: 0, width: 1920, height: 1080 };
        Screen { number, monitor, work: Rect { height: 1040, ..monitor }, primary: number == 1 }
    }

    const VISIBLE: Rect = Rect { left: 0, top: 0, width: 960, height: 832 };

    #[test]
    fn followed_config_moves_a_pinned_app_to_the_new_monitor() {
        let cfg = AppConfig { monitor: Monitor::Number(1), ..AppConfig::template() };
        assert_eq!(followed_config(&cfg, &screen(2), VISIBLE, false), AppConfig { monitor: Monitor::Number(2), ..cfg.clone() });
        assert_eq!(followed_config(&cfg, &screen(1), VISIBLE, false), cfg);
    }

    #[test]
    fn followed_config_keeps_following_the_mouse() {
        let cfg = AppConfig { monitor: Monitor::Mouse, ..AppConfig::template() };
        assert_eq!(followed_config(&cfg, &screen(2), VISIBLE, false), cfg);
    }

    #[test]
    fn followed_config_ignores_the_size_unless_the_user_resized() {
        let cfg = AppConfig { width_pct: 100, height_pct: 40, ..AppConfig::template() };
        assert_eq!(followed_config(&cfg, &screen(1), VISIBLE, false), cfg);
    }

    #[test]
    fn followed_config_takes_the_slide_axis_size_of_a_resize() {
        let base = AppConfig { width_pct: 100, height_pct: 40, ..AppConfig::template() };
        let top = AppConfig { slide_from: Edge::Top, ..base.clone() };
        let bottom = AppConfig { slide_from: Edge::Bottom, ..base.clone() };
        let left = AppConfig { slide_from: Edge::Left, ..base.clone() };
        let right = AppConfig { slide_from: Edge::Right, ..base };
        assert_eq!(followed_config(&top, &screen(1), VISIBLE, true), AppConfig { height_pct: 80, ..top.clone() });
        assert_eq!(followed_config(&bottom, &screen(1), VISIBLE, true), AppConfig { height_pct: 80, ..bottom.clone() });
        assert_eq!(followed_config(&left, &screen(1), VISIBLE, true), AppConfig { width_pct: 50, ..left.clone() });
        assert_eq!(followed_config(&right, &screen(1), VISIBLE, true), AppConfig { width_pct: 50, ..right.clone() });
    }

    #[test]
    fn hides_when_another_process_takes_focus() {
        assert!(should_hide(10, 20, true));
    }

    #[test]
    fn own_dialogs_do_not_hide() {
        assert!(!should_hide(10, 10, true));
    }

    #[test]
    fn disabled_never_hides() {
        assert!(!should_hide(10, 20, false));
    }

    #[test]
    fn no_foreground_window_does_not_hide() {
        assert!(!should_hide(10, 0, true));
    }
}
