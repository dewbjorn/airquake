//! Records a hotkey from the keys the settings window receives. macOS hands a focused window
//! every key with Command, so no system-wide keyboard tap (and its extra permission) is needed.

use eframe::egui;

use super::keys;
use crate::hotkey::{Hotkey, Modifiers};

const ESCAPE: u16 = 0x1B;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Recorded(Hotkey),
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingState {
    pub held: Modifiers,
    pub outcome: Option<Outcome>,
    pub finished: bool,
}

#[derive(Debug, Default)]
pub struct RecordingProcess {
    held: Modifiers,
    outcome: Option<Outcome>,
}

fn modifiers(m: egui::Modifiers) -> Modifiers {
    Modifiers { ctrl: m.ctrl, alt: m.alt, shift: m.shift, win: m.mac_cmd }
}

impl RecordingProcess {
    pub fn start() -> Result<RecordingProcess, String> {
        Ok(RecordingProcess::default())
    }

    /// Takes this frame's key presses before any widget sees them, so Tab or Enter record
    /// instead of moving focus.
    pub fn feed(&mut self, ctx: &egui::Context) {
        let mut presses = Vec::new();
        ctx.input_mut(|input| {
            self.held = modifiers(input.modifiers);
            input.events.retain(|event| match event {
                egui::Event::Key { key, physical_key, pressed, repeat, modifiers: m } => {
                    if *pressed && !*repeat {
                        presses.push((physical_key.unwrap_or(*key), *m));
                    }
                    false
                }
                _ => true,
            });
        });
        for (key, m) in presses {
            self.press(key, modifiers(m));
        }
    }

    fn press(&mut self, key: egui::Key, mods: Modifiers) {
        if self.outcome.is_some() {
            return;
        }
        let Some(vk) = keys::vk_of_egui(key) else { return };
        if mods.any() {
            self.outcome = Some(Outcome::Recorded(Hotkey { mods, vk }));
        } else if vk == ESCAPE {
            self.outcome = Some(Outcome::Cancelled);
        }
    }

    pub fn state(&self) -> Result<RecordingState, String> {
        Ok(RecordingState { held: self.held, outcome: self.outcome, finished: self.outcome.is_some() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD_SHIFT: Modifiers = Modifiers { ctrl: false, alt: false, shift: true, win: true };

    #[test]
    fn a_key_with_a_modifier_is_recorded() {
        let mut r = RecordingProcess::default();
        r.press(egui::Key::Backtick, CMD_SHIFT);
        let state = r.state().unwrap();
        assert_eq!(state.outcome, Some(Outcome::Recorded(Hotkey::parse("Cmd+Shift+Backquote").unwrap())));
        assert!(state.finished);
    }

    #[test]
    fn a_plain_key_waits_and_escape_cancels() {
        let mut r = RecordingProcess::default();
        r.press(egui::Key::A, Modifiers::default());
        assert_eq!(r.state().unwrap().outcome, None);
        r.press(egui::Key::Escape, Modifiers::default());
        assert_eq!(r.state().unwrap().outcome, Some(Outcome::Cancelled));
    }

    #[test]
    fn the_first_hotkey_wins() {
        let mut r = RecordingProcess::default();
        r.press(egui::Key::A, CMD_SHIFT);
        r.press(egui::Key::B, CMD_SHIFT);
        assert_eq!(r.state().unwrap().outcome, Some(Outcome::Recorded(Hotkey::parse("Cmd+Shift+A").unwrap())));
    }
}
