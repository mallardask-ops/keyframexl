//! Piano roll keyboard shortcuts.

use super::*;
use crate::ui::{App, Tone};
use eframe::egui::{self, Ui};

impl App {
    /// Keys while this piano roll has focus.
    pub(super) fn roll_keys(&mut self, ui: &Ui, _g: &Geom) {
        if ui.ctx().wants_keyboard_input() {
            return;
        }
        let grid = self.snap.grid().max(1);
        let (m, events) = ui.input(|i| (i.modifiers, i.events.clone()));
        let pressed = |k: egui::Key| ui.input(|i| i.key_pressed(k));
        // One frame can carry both the clipboard event and the key itself
        // (Ctrl+C/V); each action fires at most once either way.
        let (mut copied, mut cut_done, mut pasted) = (false, false, false);
        for e in &events {
            match e {
                egui::Event::Copy if !copied => {
                    copied = true;
                    self.copy_notes(false);
                }
                egui::Event::Cut if !cut_done => {
                    cut_done = true;
                    self.copy_notes(true);
                }
                egui::Event::Paste(_) if !pasted => {
                    pasted = true;
                    self.paste_notes();
                }
                _ => {}
            }
        }
        if m.command {
            if pressed(egui::Key::A) {
                self.select_all_notes();
            }
            if pressed(egui::Key::D) {
                self.clear_roll_sel();
            }
            if pressed(egui::Key::B) {
                self.duplicate_notes();
            }
            if pressed(egui::Key::Q) {
                self.quantize_notes();
            }
            if pressed(egui::Key::L) {
                self.legato_notes();
            }
            if pressed(egui::Key::U) {
                self.chop_notes();
            }
            if pressed(egui::Key::G) {
                self.glue_notes();
            }
            if pressed(egui::Key::C) && !copied {
                self.copy_notes(false);
            }
            if pressed(egui::Key::X) && !cut_done {
                self.copy_notes(true);
            }
            if pressed(egui::Key::V) && !pasted {
                self.paste_notes();
            }
        }
        if pressed(egui::Key::F2) && self.is_vocal(self.roll_inst) {
            let first = self
                .vocal_notes_in_order()
                .into_iter()
                .find(|id| self.roll_sel.contains(id));
            if let Some(id) = first {
                self.start_lyric_edit(id);
            }
        }
        if m.alt && !m.command && pressed(egui::Key::Q) {
            self.open_quantize(ui.ctx());
        }
        if m.alt && !m.command && pressed(egui::Key::V) {
            self.ghosts = !self.ghosts;
            let tr = self.tr();
            self.say(
                Tone::Quiet,
                if self.ghosts {
                    tr.roll_ghosts_on
                } else {
                    tr.roll_ghosts_off
                },
            );
        }
        if pressed(egui::Key::Delete) || pressed(egui::Key::Backspace) {
            self.delete_selected_notes();
        }
        let oct = if m.command { 12 } else { 1 };
        if pressed(egui::Key::ArrowUp) {
            self.nudge_notes(0, oct, 0);
        }
        if pressed(egui::Key::ArrowDown) {
            self.nudge_notes(0, -oct, 0);
        }
        let step = if m.alt { 1 } else { grid };
        for (key, sign) in [(egui::Key::ArrowLeft, -1), (egui::Key::ArrowRight, 1)] {
            // Ctrl+Alt+arrows jump between song markers, not notes.
            if pressed(key) && !(m.command && m.alt) {
                if m.shift {
                    self.nudge_notes(0, 0, sign * step);
                } else {
                    self.nudge_notes(sign * step, 0, 0);
                }
            }
        }
        self.flush_clip_sync(ui.ctx());
    }
}
