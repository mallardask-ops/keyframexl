//! Piano roll dialogs: quantize window and double-click note-properties window.

use super::*;
use crate::theme as t;
use crate::ui::{App, Tone, kit};
use eframe::egui::{self, Align2, Sense, Stroke, vec2};
use keyframexl::sequence::{BAR, MAX_BARS};

impl App {
    pub(crate) fn open_quantize(&mut self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("quantize-dlg"), true));
    }

    /// Alt+Q (FL: quantize tool): strength, starts and ends, Apply.
    pub(crate) fn quantize_window(&mut self, ctx: &egui::Context) {
        let key = egui::Id::new("quantize-dlg");
        if !ctx.data(|d| d.get_temp::<bool>(key).unwrap_or(false)) {
            return;
        }
        let opts_key = egui::Id::new("quantize-opts");
        let (mut strength, mut starts, mut ends) = ctx
            .data(|d| d.get_temp::<(f32, bool, bool)>(opts_key))
            .unwrap_or((1.0, true, false));
        let mut open = true;
        let mut apply = false;
        let tr = self.tr();
        let what = if self.roll_sel.is_empty() {
            tr.roll_quantize_all_notes.to_string()
        } else {
            tr.roll_quantize_sel_n.fmt(tr.lang, self.roll_sel.len())
        };
        let sub = crate::i18n::fill(
            tr.roll_quantize_sub,
            &[("snap", tr.snap_label(self.snap)), ("what", &what)],
        );
        egui::Window::new(tr.roll_quantize_title)
            .id(egui::Id::new("roll-quantize-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(320.0)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 140.0))
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(&sub)
                        .font(t::sans(13.0))
                        .color(t::muted()),
                );
                ui.add_space(4.0);
                let mut pct = strength * 100.0;
                ui.add(
                    egui::Slider::new(&mut pct, 0.0..=100.0)
                        .suffix(" %")
                        .text(tr.roll_quantize_strength),
                );
                strength = pct / 100.0;
                ui.checkbox(&mut starts, tr.roll_quantize_starts);
                ui.checkbox(&mut ends, tr.roll_quantize_ends);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if kit::button(ui, tr.common_apply, kit::Kind::Primary, starts || ends)
                        .clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        apply = true;
                    }
                    if kit::button(ui, tr.common_close, kit::Kind::Normal, true).clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        ctx.data_mut(|d| d.insert_temp(key, false));
                    }
                });
            });
        ctx.data_mut(|d| d.insert_temp(opts_key, (strength, starts, ends)));
        if !open {
            ctx.data_mut(|d| d.insert_temp(key, false));
        }
        if apply {
            let grid = self.snap.grid();
            if grid <= 1 {
                self.say(Tone::Quiet, tr.roll_snap_off_quantize);
                return;
            }
            let mut v = self.target_notes();
            self.checkpoint();
            let n = keyframexl::note_ops::quantize(&mut v, grid, strength, starts, ends);
            if n == 0 {
                self.history.pop();
                self.say(Tone::Quiet, tr.roll_already_on_grid);
                return;
            }
            self.put_notes(&v);
            self.fit_pattern();
            self.publish();
            let pct = format!("{:.0}", strength * 100.0);
            let msg = tr
                .roll_quantize_pct_n
                .fmt_with(tr.lang, n, &[("pct", &pct)]);
            self.say(Tone::Quiet, msg);
        }
    }

    /// Double-click Note Properties dialog (FL: Note properties).
    pub(crate) fn note_props_window(&mut self, ctx: &egui::Context) {
        let Some(dlg) = self.note_props else {
            return;
        };
        let Some(cur) = self
            .song
            .pattern(dlg.pattern)
            .and_then(|p| p.notes.iter().find(|n| n.id == dlg.note_id).copied())
        else {
            self.note_props = None;
            return;
        };
        let tr = self.tr();
        let mut note = cur;
        let mut open = true;
        let mut accept = false;
        let mut cancel = false;
        let mut reset = false;
        let title = format!("{} · {}", tr.roll_note_props_title, note_name(note.pitch));
        egui::Window::new(title)
            .id(egui::Id::new("roll-note-props-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(390.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                // --- Levels knobs (Pan, Velocity, Release, Fine pitch, Mod X, Mod Y)
                ui.label(
                    egui::RichText::new(tr.roll_note_props_levels)
                        .font(t::semibold(11.0))
                        .color(t::faint()),
                );
                ui.horizontal(|ui| {
                    let mut pan = note.pan as f64;
                    let (_, _, c) = kit::knob(
                        ui,
                        &kit::Knob {
                            label: tr.lane_pan_short,
                            color: t::enc_blue(),
                            min: -1.0,
                            max: 1.0,
                            default: 0.0,
                            log: false,
                            fmt: &|v| {
                                if v.abs() < 0.01 {
                                    "C".into()
                                } else {
                                    format!(
                                        "{}{:.0}",
                                        if v < 0.0 { "L" } else { "R" },
                                        v.abs() * 100.0
                                    )
                                }
                            },
                            hint: tr.lane_pan,
                        },
                        &mut pan,
                    );
                    if c {
                        note.pan = pan as f32;
                    }

                    let mut vel = note.velocity as f64;
                    let (_, _, c) = kit::knob(
                        ui,
                        &kit::Knob {
                            label: tr.lane_velocity_short,
                            color: t::brand(),
                            min: 1.0,
                            max: 127.0,
                            default: 100.0,
                            log: false,
                            fmt: &|v| format!("{v:.0}"),
                            hint: tr.lane_velocity,
                        },
                        &mut vel,
                    );
                    if c {
                        note.velocity = vel.round().clamp(1.0, 127.0) as u8;
                    }

                    let mut rel = note.release as f64;
                    let (_, _, c) = kit::knob(
                        ui,
                        &kit::Knob {
                            label: tr.lane_release_short,
                            color: t::enc_green(),
                            min: 0.0,
                            max: 1.0,
                            default: 0.5,
                            log: false,
                            fmt: &|v| format!("{:.0}%", v * 100.0),
                            hint: tr.lane_release,
                        },
                        &mut rel,
                    );
                    if c {
                        note.release = rel as f32;
                    }

                    let mut fine = note.fine as f64;
                    let (_, _, c) = kit::knob(
                        ui,
                        &kit::Knob {
                            label: tr.lane_fine_short,
                            color: t::enc_orange(),
                            min: -100.0,
                            max: 100.0,
                            default: 0.0,
                            log: false,
                            fmt: &|v| format!("{v:+.0} ct"),
                            hint: tr.lane_fine,
                        },
                        &mut fine,
                    );
                    if c {
                        note.fine = fine as f32;
                    }

                    let mut mx = note.mod_x as f64;
                    let (_, _, c) = kit::knob(
                        ui,
                        &kit::Knob {
                            label: tr.lane_mod_x_short,
                            color: t::enc_white(),
                            min: 0.0,
                            max: 1.0,
                            default: 0.5,
                            log: false,
                            fmt: &|v| format!("{:.0}%", v * 100.0),
                            hint: tr.lane_mod_x,
                        },
                        &mut mx,
                    );
                    if c {
                        note.mod_x = mx as f32;
                    }

                    let mut my = note.mod_y as f64;
                    let (_, _, c) = kit::knob(
                        ui,
                        &kit::Knob {
                            label: tr.lane_mod_y_short,
                            color: t::enc_white(),
                            min: 0.0,
                            max: 1.0,
                            default: 0.5,
                            log: false,
                            fmt: &|v| format!("{:.0}%", v * 100.0),
                            hint: tr.lane_mod_y,
                        },
                        &mut my,
                    );
                    if c {
                        note.mod_y = my as f32;
                    }
                });

                ui.separator();
                // --- Time & Pitch
                ui.label(
                    egui::RichText::new(tr.roll_note_props_time)
                        .font(t::semibold(11.0))
                        .color(t::faint()),
                );
                egui::Grid::new("note-props-grid")
                    .num_columns(3)
                    .spacing(vec2(10.0, 6.0))
                    .show(ui, |ui| {
                        ui.label(tr.roll_note_props_pitch);
                        ui.horizontal(|ui| {
                            if ui.small_button("−").clicked() && note.pitch > 0 {
                                note.pitch -= 1;
                            }
                            ui.add(
                                egui::DragValue::new(&mut note.pitch)
                                    .range(0..=127)
                                    .speed(0.2),
                            );
                            if ui.small_button("+").clicked() && note.pitch < 127 {
                                note.pitch += 1;
                            }
                        });
                        ui.label(
                            egui::RichText::new(note_name(note.pitch))
                                .font(t::mono(13.0))
                                .color(t::text()),
                        );
                        ui.end_row();

                        ui.label(tr.roll_note_props_start);
                        let max_start = MAX_BARS * BAR - 1;
                        ui.add(
                            egui::DragValue::new(&mut note.start)
                                .range(0..=max_start)
                                .speed(10.0)
                                .suffix(" t"),
                        );
                        ui.label(
                            egui::RichText::new(bar_pos(note.start))
                                .font(t::mono(12.0))
                                .color(t::muted()),
                        );
                        ui.end_row();

                        ui.label(tr.roll_note_props_duration);
                        let max_len = (MAX_BARS * BAR - note.start).max(1);
                        ui.add(
                            egui::DragValue::new(&mut note.length)
                                .range(1..=max_len)
                                .speed(10.0)
                                .suffix(" t"),
                        );
                        ui.label(
                            egui::RichText::new(tr.length_text(note.length))
                                .font(t::mono(12.0))
                                .color(t::muted()),
                        );
                        ui.end_row();
                    });

                ui.separator();
                // --- Color & Flags
                ui.horizontal(|ui| {
                    ui.label(tr.roll_note_props_color);
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for c in 0u8..(NOTE_COLOR_COUNT as u8) {
                        let (top, _, _) = note_colors(c);
                        let (r, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                        ui.painter().rect_filled(r, 3.0, top);
                        if note.color == c {
                            ui.painter().rect_stroke(
                                r.expand(1.0),
                                3.0,
                                Stroke::new(1.5_f32, t::text()),
                                egui::StrokeKind::Outside,
                            );
                        }
                        if resp.on_hover_text(tr.note_color_name(c)).clicked() {
                            note.color = c;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut note.porta, tr.roll_note_props_porta);
                    ui.checkbox(&mut note.muted, tr.roll_note_props_muted);
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if kit::button(ui, tr.roll_note_props_reset, kit::Kind::Normal, true).clicked()
                    {
                        reset = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::button(ui, tr.roll_note_props_accept, kit::Kind::Primary, true)
                            .clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            accept = true;
                        }
                        if kit::button(ui, tr.common_cancel, kit::Kind::Normal, true).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            cancel = true;
                        }
                    });
                });
            });

        if reset {
            note.pan = 0.0;
            note.velocity = 100;
            note.release = 0.5;
            note.fine = 0.0;
            note.mod_x = 0.5;
            note.mod_y = 0.5;
            note.porta = false;
            note.muted = false;
        }
        if cancel || !open {
            if let Some(p) = self.song.pattern_mut(dlg.pattern)
                && let Some(n) = p.notes.iter_mut().find(|n| n.id == dlg.note_id)
            {
                *n = dlg.orig;
            }
            self.publish();
            self.note_props = None;
            return;
        }
        if note != cur {
            if let Some(p) = self.song.pattern_mut(dlg.pattern)
                && let Some(n) = p.notes.iter_mut().find(|n| n.id == dlg.note_id)
            {
                *n = note;
            }
            self.velocity = note.velocity;
            self.publish();
        }
        if accept {
            if note != dlg.orig {
                // Record a single clean undo step from `dlg.orig` -> `note`.
                if let Some(p) = self.song.pattern_mut(dlg.pattern)
                    && let Some(n) = p.notes.iter_mut().find(|n| n.id == dlg.note_id)
                {
                    *n = dlg.orig;
                }
                self.checkpoint();
                if let Some(p) = self.song.pattern_mut(dlg.pattern)
                    && let Some(n) = p.notes.iter_mut().find(|n| n.id == dlg.note_id)
                {
                    *n = note;
                }
                if self.selected == dlg.pattern {
                    self.fit_pattern();
                }
                self.publish();
                let msg = crate::i18n::fill(
                    tr.roll_note_props_saved,
                    &[("note", &note_name(note.pitch))],
                );
                self.say(Tone::Quiet, msg);
            }
            self.note_props = None;
        }
    }
}
