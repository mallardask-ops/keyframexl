//! Piano roll event lanes: the note-value target lane and the vocal pitch lane.

use super::*;
use crate::theme as t;
use crate::ui::{App, Tone, kit};
use eframe::egui::{self, Align2, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use keyframexl::sequence::{Note, STEP, Tick, steps};

impl App {
    // ---------------------------------------------------------------- event lane

    /// Stems at note starts for the target control (FL event editor). Click
    /// or drag sets the nearest stem; with a selection, only selected notes.
    /// Alt+click resets. Click the caption to switch the target.
    pub(super) fn event_lane(&mut self, ui: &Ui, p: &egui::Painter, g: &Geom) {
        let lane = g.lane;
        let well = kit::sunken(p, lane, 8.0);
        let target = self.lane_target;
        // Caption: click cycles the target, right-click lists them.
        let cap = Rect::from_min_size(well.left_top() + vec2(4.0, 4.0), vec2(KEYS_W - 6.0, 20.0));
        let cr = ui.interact(cap, ui.id().with("lane-target"), Sense::click());
        if cr.hovered() {
            p.rect_filled(cap, 4.0, t::raised());
        }
        let tr = self.tr();
        let target_label = tr.lane_target_label(target);
        kit::caps(
            p,
            cap.left_center() + vec2(4.0, 0.0),
            Align2::LEFT_CENTER,
            tr.lane_target_short(target),
            11.0,
            if cr.hovered() { t::text() } else { t::muted() },
        );
        let cr = cr.on_hover_text(crate::i18n::fill(
            tr.roll_lane_target_tip,
            &[("label", target_label)],
        ));
        if cr.clicked() {
            let i = LaneTarget::ALL
                .iter()
                .position(|x| *x == target)
                .unwrap_or(0);
            self.lane_target = LaneTarget::ALL[(i + 1) % LaneTarget::ALL.len()];
        }
        cr.context_menu(|ui| {
            kit::menu_style(ui);
            for lt in LaneTarget::ALL {
                if ui
                    .selectable_label(self.lane_target == lt, tr.lane_target_label(lt))
                    .clicked()
                {
                    self.lane_target = lt;
                    ui.close_menu();
                }
            }
        });
        let area = Rect::from_min_max(
            pos2(g.grid.left(), well.top() + 8.0),
            pos2(g.grid.right(), well.bottom() - 6.0),
        );
        let lp = p.with_clip_rect(area.expand2(vec2(0.0, 6.0)));
        if target == LaneTarget::Pitch {
            self.pitch_lane(ui, &lp, g, area);
            return;
        }
        for v in [0.25f32, 0.5, 0.75, 1.0] {
            let y = area.bottom() - v * area.height();
            lp.line_segment(
                [pos2(area.left(), y), pos2(area.right(), y)],
                Stroke::new(
                    1.0_f32,
                    t::line().gamma_multiply(if v == 0.5 && target.centred() {
                        1.0
                    } else {
                        0.5
                    }),
                ),
            );
        }
        let me = self.roll_inst;
        let sel = crate::ui::roll_cull::SelLookup::new(&self.roll_sel);
        let base = if target.centred() {
            area.center().y
        } else {
            area.bottom()
        };
        let pad = ((8.0 / g.cell.max(0.5)) * STEP as f32).ceil() as Tick + 1;
        let (t_lo, t_hi) = ((g.x0 - pad).max(0), g.end() + pad);
        self.roll_index
            .for_each_starting_in(&self.pattern().notes, t_lo, t_hi, |_, n| {
                if n.instrument != me {
                    return;
                }
                let x = g.x(n.start) + 3.0;
                let y = area.bottom() - target.get(n) * area.height();
                let on = sel.len() <= 1 || sel.contains(n.id);
                let col = if on { t::brand() } else { t::strong() };
                lp.line_segment([pos2(x, base), pos2(x, y)], Stroke::new(2.0_f32, col));
                lp.circle_filled(pos2(x, y), 4.0, col);
                lp.circle_filled(pos2(x, y), 1.5, t::brand_edge());
            });
        let resp = ui.interact(area, ui.id().with("event-lane"), Sense::click_and_drag());
        let Some(pos) = resp.interact_pointer_pos() else {
            if let Some(h) = resp.hover_pos()
                && let Some(n) = self.lane_note_near(g, h.x)
            {
                resp.on_hover_text(format!(
                    "{} {}: {}",
                    note_name(n.pitch),
                    target_label,
                    target.text(&n)
                ));
            }
            return;
        };
        let Some(n) = self.lane_note_near(g, pos.x) else {
            return;
        };
        if resp.drag_started() || resp.clicked() {
            self.checkpoint();
        }
        if resp.clicked() || resp.dragged() {
            let alt = ui.input(|i| i.modifiers.alt);
            let v = if alt {
                target.default_value()
            } else {
                (area.bottom() - pos.y) / area.height()
            };
            // Notes stacked on the same start (a chord) change together.
            // If multiple notes are selected and the hovered stem belongs to the
            // selection, restrict to selected notes at this start; otherwise edit
            // any note stem under the pointer (even when another single note is selected).
            let filter_sel = self.roll_sel.len() > 1 && self.roll_sel.contains(&n.id);
            let mut ids = Vec::new();
            self.roll_index.for_each_starting_in(
                &self.pattern().notes,
                n.start,
                n.start,
                |_, x| {
                    if x.instrument == me && (!filter_sel || self.roll_sel.contains(&x.id)) {
                        ids.push(x.id);
                    }
                },
            );
            for id in ids {
                if let Some(x) = self.note_mut(id) {
                    target.set(x, v);
                }
            }
            self.publish();
            let shown = self
                .pattern()
                .notes
                .iter()
                .find(|x| x.id == n.id)
                .map(|x| target.text(x))
                .unwrap_or_default();
            let msg = crate::i18n::fill(
                tr.roll_lane_set_status,
                &[
                    ("note", &note_name(n.pitch)),
                    ("pos", &bar_pos(n.start)),
                    ("label", target_label),
                    ("val", &shown),
                ],
            );
            self.say(Tone::Quiet, msg);
        }
    }

    /// The Pitch lane: each vocal note's drawn curve, in cents from the note
    /// (±6 semitones, or ±1 octave when a point is further). Click adds a point, drag moves it (snaps to the grid and
    /// to semitones, Alt frees both, Shift keeps its time), double-click
    /// removes it, right-click sets its shape or the note's vibrato.
    pub(super) fn pitch_lane(&mut self, ui: &Ui, lp: &egui::Painter, g: &Geom, area: Rect) {
        use keyframexl::sequence::{CurveShape, NotePitch, NoteVibrato, PitchPoint};
        let tr = self.tr();
        let me = self.roll_inst;
        // ±6 semitones, ±1 octave once a visible point goes further.
        let wide = !self.pattern().pitch.is_empty()
            && self.pattern().notes.iter().any(|n| {
                n.instrument == me
                    && self
                        .pattern()
                        .pitch
                        .get(&n.id)
                        .is_some_and(|c| c.points.iter().any(|p| p.cents.abs() > 600.0))
            });
        let range: f32 = if wide { 1200.0 } else { 600.0 };
        let half = area.height() / 2.0;
        let y_of = |c: f32| area.center().y - c.clamp(-range, range) / range * half;
        let c_of = |y: f32| (area.center().y - y) / half * range;
        for (c, strong) in [
            (-range, false),
            (-range / 2.0, false),
            (0.0, true),
            (range / 2.0, false),
            (range, false),
        ] {
            let y = y_of(c);
            lp.line_segment(
                [pos2(area.left(), y), pos2(area.right(), y)],
                Stroke::new(
                    1.0_f32,
                    t::line().gamma_multiply(if strong { 1.0 } else { 0.5 }),
                ),
            );
        }
        let me = self.roll_inst;
        let vocal = self
            .song
            .instrument(me)
            .is_some_and(|i| matches!(i.kind, keyframexl::sequence::InstrumentKind::Vocal { .. }));
        if !vocal {
            lp.text(
                area.center(),
                Align2::CENTER_CENTER,
                tr.roll_pitch_vocal_only,
                t::sans(12.0),
                t::faint(),
            );
            return;
        }
        let mut notes = Vec::new();
        self.roll_index
            .for_each_overlapping(&self.pattern().notes, g.x0, g.end(), |_, n| {
                if n.instrument == me {
                    notes.push(*n);
                }
            });
        let sel = crate::ui::roll_cull::SelLookup::new(&self.roll_sel);
        // Where each point is on screen: (note id, point index, position).
        let mut handles: Vec<(u64, usize, Pos2)> = Vec::new();
        for n in &notes {
            let (x0, x1) = (g.x(n.start), g.x(n.start + n.length));
            let on = sel.len() == 0 || sel.contains(n.id);
            let col = if on { t::brand() } else { t::strong() };
            let curve = self.pattern().pitch.get(&n.id).cloned().unwrap_or_default();
            let mut pts = Vec::new();
            let steps = ((x1 - x0) / 3.0).ceil().max(1.0) as usize;
            for k in 0..=steps {
                let f = k as f32 / steps as f32;
                let at = f as f64 * n.length as f64;
                let mut c = curve.cents_at(at, n.length) as f32;
                if let Some(v) = curve.vibrato {
                    // Sketch of the note's own vibrato over its last part.
                    let from = 1.0 - v.len.clamp(0.0, 1.0);
                    if f > from {
                        let phase = (f - from) * 14.0 * std::f32::consts::TAU;
                        c += v.depth * phase.sin();
                    }
                }
                pts.push(pos2(x0 + (x1 - x0) * f, y_of(c)));
            }
            lp.add(egui::Shape::line(
                pts,
                Stroke::new(if on { 1.8_f32 } else { 1.2 }, col),
            ));
            for (i, pt) in curve.points.iter().enumerate() {
                let pos = pos2(g.x(n.start + pt.at), y_of(pt.cents));
                lp.circle_filled(pos, 4.0, col);
                lp.circle_filled(pos, 1.5, t::brand_edge());
                handles.push((n.id, i, pos));
            }
        }
        let resp = ui.interact(area, ui.id().with("pitch-lane"), Sense::click_and_drag());
        let drag_id = ui.id().with("pitch-drag");
        let menu_id = ui.id().with("pitch-menu");
        let hit = |pos: Pos2| {
            handles
                .iter()
                .filter(|h| h.2.distance(pos) < 8.0)
                .min_by(|a, b| a.2.distance(pos).total_cmp(&b.2.distance(pos)))
                .map(|h| (h.0, h.1))
        };
        let note_at = |pos: Pos2| {
            notes
                .iter()
                .find(|n| (g.x(n.start)..=g.x(n.start + n.length)).contains(&pos.x))
                .copied()
        };
        let (alt, shift) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
        let grid = self.snap.grid();
        // Point (tick from the note's start, cents) under the pointer.
        let place = |n: &Note, pos: Pos2| {
            let tick = snap_round(g.tick_f(pos.x), grid, alt).clamp(n.start, n.start + n.length);
            let c = c_of(pos.y).clamp(-range, range);
            let c = if alt {
                c.round()
            } else {
                (c / 100.0).round() * 100.0
            };
            (tick - n.start, c)
        };
        if let Some(pos) = resp.hover_pos() {
            resp.clone().on_hover_text(match note_at(pos) {
                Some(n) => {
                    let cents = format!(
                        "{:+.0}",
                        self.pattern().pitch.get(&n.id).map_or(0.0, |c| {
                            c.cents_at((g.tick_f(pos.x) - n.start) as f64, n.length)
                        })
                    );
                    crate::i18n::fill(
                        tr.roll_pitch_note_tip,
                        &[("note", &note_name(n.pitch)), ("cents", &cents)],
                    )
                }
                None => crate::i18n::fill(
                    tr.roll_pitch_range_tip,
                    &[("st", &format!("{}", range / 100.0))],
                ),
            });
        }
        let mut changed = false;
        if resp.double_clicked() {
            if let Some(pos) = resp.interact_pointer_pos()
                && let Some((id, i)) = hit(pos)
            {
                self.checkpoint();
                let pat = self.pattern_mut();
                if let Some(c) = pat.pitch.get_mut(&id) {
                    if i < c.points.len() {
                        c.points.remove(i);
                    }
                    if c.is_empty() {
                        pat.pitch.remove(&id);
                    }
                }
                changed = true;
            }
        } else if (resp.drag_started() || resp.clicked())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            match hit(pos) {
                Some(h) => {
                    self.checkpoint();
                    ui.data_mut(|d| d.insert_temp(drag_id, Some(h)));
                }
                None => {
                    if let Some(n) = note_at(pos) {
                        self.checkpoint();
                        let (at, cents) = place(&n, pos);
                        let c = self.pattern_mut().pitch.entry(n.id).or_default();
                        if c.points.len() < NotePitch::MAX_POINTS {
                            let i = c.points.partition_point(|p| p.at < at);
                            if c.points.get(i).is_some_and(|p| p.at == at) {
                                c.points[i].cents = cents;
                            } else {
                                c.points.insert(
                                    i,
                                    PitchPoint {
                                        at,
                                        cents,
                                        shape: CurveShape::Smooth,
                                    },
                                );
                            }
                            ui.data_mut(|d| d.insert_temp(drag_id, Some((n.id, i))));
                            changed = true;
                        }
                    }
                }
            }
        }
        let dragging: Option<(u64, usize)> = ui.data(|d| d.get_temp(drag_id)).flatten();
        if resp.dragged()
            && let (Some((id, i)), Some(pos)) = (dragging, resp.interact_pointer_pos())
            && let Some(n) = notes.iter().find(|n| n.id == id).copied()
        {
            let (at, cents) = place(&n, pos);
            if let Some(c) = self.pattern_mut().pitch.get_mut(&id)
                && i < c.points.len()
            {
                // A point stays between its neighbours while it moves.
                let lo = if i > 0 { c.points[i - 1].at + 1 } else { 0 };
                let hi = c.points.get(i + 1).map_or(n.length, |p| p.at - 1);
                if !shift {
                    c.points[i].at = at.clamp(lo, hi.max(lo));
                }
                c.points[i].cents = cents;
                changed = true;
            }
        }
        if resp.drag_stopped() || resp.clicked() {
            if let Some((id, _)) = dragging {
                let len = notes.iter().find(|n| n.id == id).map_or(0, |n| n.length);
                if let Some(c) = self.pattern_mut().pitch.get_mut(&id) {
                    c.tidy(len);
                }
            }
            ui.data_mut(|d| d.insert_temp::<Option<(u64, usize)>>(drag_id, None));
        }
        if resp.secondary_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let target = hit(pos)
                .map(|(id, i)| (id, Some(i)))
                .or_else(|| note_at(pos).map(|n| (n.id, None)));
            ui.data_mut(|d| d.insert_temp(menu_id, target));
        }
        resp.context_menu(|ui| {
            kit::menu_style(ui);
            let Some((id, point)): Option<(u64, Option<usize>)> =
                ui.data(|d| d.get_temp(menu_id)).flatten()
            else {
                ui.close_menu();
                return;
            };
            let current = self.pattern().pitch.get(&id).cloned().unwrap_or_default();
            if let Some(i) = point.filter(|i| *i < current.points.len()) {
                kit::menu_header(
                    ui,
                    egui::RichText::new(tr.roll_pitch_curve_header).color(t::muted()),
                );
                for shape in CurveShape::ALL {
                    if ui
                        .selectable_label(
                            current.points[i].shape == shape,
                            tr.curve_shape_label(shape),
                        )
                        .clicked()
                    {
                        self.checkpoint();
                        if let Some(c) = self.pattern_mut().pitch.get_mut(&id) {
                            c.points[i].shape = shape;
                        }
                        self.publish();
                        ui.close_menu();
                    }
                }
                if ui.button(tr.roll_pitch_remove_pt).clicked() {
                    self.checkpoint();
                    let pat = self.pattern_mut();
                    if let Some(c) = pat.pitch.get_mut(&id) {
                        c.points.remove(i);
                        if c.is_empty() {
                            pat.pitch.remove(&id);
                        }
                    }
                    self.publish();
                    ui.close_menu();
                }
                ui.separator();
            }
            kit::menu_header(
                ui,
                egui::RichText::new(tr.roll_pitch_vib_header).color(t::muted()),
            );
            let vib = current.vibrato;
            for (label, value) in [
                (tr.roll_pitch_vib_channel, None),
                (tr.roll_pitch_vib_own, Some(NoteVibrato::default())),
                (
                    tr.roll_pitch_vib_wide,
                    Some(NoteVibrato {
                        len: 0.7,
                        depth: 80.0,
                        ..NoteVibrato::default()
                    }),
                ),
                (
                    tr.roll_pitch_vib_none,
                    Some(NoteVibrato {
                        depth: 0.0,
                        ..NoteVibrato::default()
                    }),
                ),
            ] {
                if ui.selectable_label(vib == value, label).clicked() {
                    self.checkpoint();
                    let pat = self.pattern_mut();
                    let c = pat.pitch.entry(id).or_default();
                    c.vibrato = value;
                    if c.is_empty() {
                        pat.pitch.remove(&id);
                    }
                    self.publish();
                    ui.close_menu();
                }
            }
            if !current.points.is_empty() && ui.button(tr.roll_pitch_clear_curve).clicked() {
                self.checkpoint();
                let pat = self.pattern_mut();
                if let Some(c) = pat.pitch.get_mut(&id) {
                    c.points.clear();
                    if c.is_empty() {
                        pat.pitch.remove(&id);
                    }
                }
                self.publish();
                ui.close_menu();
            }
        });
        if changed {
            self.publish();
        }
    }

    /// The stem nearest to `x` (within 10 px). With a multi-note selection,
    /// selected stems take priority; otherwise any note stem of this channel is
    /// directly editable even when another single note stays selected.
    pub(super) fn lane_note_near(&self, g: &Geom, x: f32) -> Option<Note> {
        let me = self.roll_inst;
        let notes = &self.pattern().notes;
        let sel = crate::ui::roll_cull::SelLookup::new(&self.roll_sel);
        if self.roll_index.matches(self.selected, notes) {
            return self.roll_index.lane_note_near(notes, me, &sel, g, x);
        }
        let find = |only_selected: bool| {
            notes
                .iter()
                .filter(|n| n.instrument == me && (!only_selected || sel.contains(n.id)))
                .map(|n| ((g.x(n.start) + 3.0 - x).abs(), *n))
                .filter(|(d, _)| *d < 10.0)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, n)| n)
        };
        if sel.len() > 1 {
            find(true).or_else(|| find(false))
        } else {
            find(false)
        }
    }
}
