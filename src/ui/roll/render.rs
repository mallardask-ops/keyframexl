//! Piano roll painting: keyboard column, grid, notes and slide/lyric overlays.

use super::*;
use crate::theme as t;
use crate::ui::{App, kit};
use eframe::egui::{self, Align2, Pos2, Rect, Stroke, Ui, pos2};
use keyframexl::sequence::{Note, STEP, Tick};

impl App {
    pub(super) fn paint_keys_and_grid(&self, p: &egui::Painter, g: &Geom, inner: Rect) {
        let keys = Rect::from_min_max(
            pos2(inner.left(), g.grid.top()),
            pos2(g.grid.left(), g.grid.bottom()),
        );
        let ruler = Rect::from_min_max(
            pos2(g.grid.left(), inner.top()),
            pos2(g.grid.right(), g.grid.top()),
        );
        p.rect_filled(
            Rect::from_min_max(inner.left_top(), pos2(inner.right(), g.grid.top())),
            0.0,
            t::surface(),
        );
        kit::caps(
            p,
            pos2(inner.left() + 8.0, ruler.center().y),
            Align2::LEFT_CENTER,
            self.tr().roll_bar_caps,
            11.0,
            t::faint(),
        );
        let gp = p.with_clip_rect(Rect::from_min_max(ruler.min, g.grid.max));
        // Steps that fit on screen; thin out lines when zoomed far out.
        let first = (g.x0 / STEP).max(0);
        let last = g.end() / STEP + 1;
        let every = if g.cell < 6.0 { 4 } else { 1 };
        for s in first..=last {
            let x = g.x(s * STEP);
            if s % 16 == 0 || (s % 4 == 0 && g.cell * 4.0 > 34.0) {
                let label = if s % 16 == 0 {
                    format!("{}", s / 16 + 1)
                } else {
                    format!("{}.{}", s / 16 + 1, s % 16 / 4 + 1)
                };
                gp.text(
                    pos2(x + 4.0, ruler.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    t::mono(12.0),
                    if s % 16 == 0 { t::text() } else { t::muted() },
                );
                gp.line_segment(
                    [pos2(x, ruler.top() + 4.0), pos2(x, ruler.bottom())],
                    Stroke::new(1.0_f32, t::strong()),
                );
            } else if s % every == 0 {
                gp.line_segment(
                    [pos2(x, ruler.bottom() - 4.0), pos2(x, ruler.bottom())],
                    Stroke::new(1.0_f32, t::line()),
                );
            }
        }
        // Rows: white-key rows lighter than black-key rows.
        // Light keys currently held on a MIDI/typing keyboard (for this channel) or via mouse.
        let midi_for_me = self.roll_inst == self.midi_target();
        for pitch in (g.bottom..=g.top).rev() {
            let y = g.y(pitch);
            let rr = Rect::from_min_max(pos2(g.grid.left(), y), pos2(g.grid.right(), y + g.row));
            let lit =
                (midi_for_me && self.midi_keys[pitch as usize]) || self.key_down == Some(pitch);
            let row_fill = match self.roll_scale {
                // In the scale: the lighter row; outside: darker than a black-key row.
                Some(sc) if sc.is_root(pitch) => t::row_root(),
                Some(sc) if sc.contains(pitch) => t::row_white(),
                Some(_) => t::row_out(),
                None if is_black(pitch) => t::row_black(),
                None => t::row_white(),
            };
            p.rect_filled(rr, 0.0, row_fill);
            if lit {
                p.rect_filled(rr, 0.0, t::brand().gamma_multiply(0.14));
            }
            if pitch % 12 == 0 || pitch % 12 == 5 {
                p.line_segment(
                    [
                        pos2(g.grid.left(), y + g.row),
                        pos2(g.grid.right(), y + g.row),
                    ],
                    Stroke::new(
                        1.0_f32,
                        if pitch % 12 == 0 {
                            t::strong().gamma_multiply(0.6)
                        } else {
                            t::line()
                        },
                    ),
                );
            }
            let key = Rect::from_min_max(pos2(keys.left(), y), pos2(keys.right(), y + g.row));
            let black = is_black(pitch);
            let black_r = key.left() + key.width() * 0.62;
            p.rect_filled(
                key,
                0.0,
                if lit && !black {
                    t::brand()
                } else {
                    t::key_white()
                },
            );
            if black {
                if lit {
                    // Subtle tint on the white margin beside a lit black key so the row connects.
                    p.rect_filled(
                        Rect::from_min_max(pos2(black_r, key.top()), key.right_bottom()),
                        0.0,
                        t::brand().gamma_multiply(0.22),
                    );
                }
                // The seam between the two white keys shows only beside the black one.
                p.line_segment(
                    [
                        pos2(black_r, key.center().y),
                        pos2(key.right(), key.center().y),
                    ],
                    Stroke::new(1.0_f32, t::key_white_edge()),
                );
                let bk = Rect::from_min_max(key.min, pos2(black_r, key.bottom()));
                p.rect_filled(bk, 1.0, if lit { t::brand() } else { t::key_black() });
                if lit {
                    p.rect_stroke(
                        bk,
                        1.0,
                        Stroke::new(1.0_f32, t::brand_top().gamma_multiply(0.65)),
                        egui::StrokeKind::Inside,
                    );
                }
            } else if matches!(pitch % 12, 0 | 5) {
                p.line_segment(
                    [
                        pos2(key.left(), key.bottom() - 0.5),
                        pos2(key.right(), key.bottom() - 0.5),
                    ],
                    Stroke::new(
                        1.0_f32,
                        if lit {
                            t::brand_edge()
                        } else {
                            t::key_white_edge()
                        },
                    ),
                );
            }
            let named = match self.roll_scale {
                Some(sc) => sc.is_root(pitch),
                None => pitch % 12 == 0,
            };
            if (named || lit) && g.row >= 10.0 {
                if lit && black {
                    p.text(
                        pos2(black_r - 3.0, key.center().y),
                        Align2::RIGHT_CENTER,
                        note_name(pitch),
                        t::mono(10.5),
                        t::on_brand(),
                    );
                } else {
                    let ink = if lit {
                        t::on_brand()
                    } else if black {
                        t::key_white()
                    } else {
                        t::key_ink()
                    };
                    p.text(
                        pos2(key.right() - 5.0, key.center().y),
                        Align2::RIGHT_CENTER,
                        note_name(pitch),
                        t::mono(12.0),
                        ink,
                    );
                }
            }
        }
        // Edge cue when a held MIDI key lies above or below the visible pitch range.
        if midi_for_me {
            if ((g.top as usize + 1)..128).any(|k| self.midi_keys[k]) {
                p.rect_filled(
                    Rect::from_min_max(keys.left_top(), pos2(keys.right(), keys.top() + 3.0)),
                    0.0,
                    t::brand(),
                );
            }
            if (0..g.bottom as usize).any(|k| self.midi_keys[k]) {
                p.rect_filled(
                    Rect::from_min_max(pos2(keys.left(), keys.bottom() - 3.0), keys.right_bottom()),
                    0.0,
                    t::brand(),
                );
            }
        }
        p.line_segment(
            [
                pos2(keys.right(), keys.top()),
                pos2(keys.right(), keys.bottom()),
            ],
            Stroke::new(1.0_f32, t::edge()),
        );
        let snap = self.snap.grid();
        for s in first..=last {
            let x = g.x(s * STEP);
            let (w, c) = if s % 16 == 0 {
                (1.5_f32, t::strong())
            } else if s % 4 == 0 {
                (1.0_f32, t::strong().gamma_multiply(0.7))
            } else if s % every == 0 {
                (1.0_f32, t::line())
            } else {
                continue;
            };
            gp.line_segment(
                [pos2(x, g.grid.top()), pos2(x, g.grid.bottom())],
                Stroke::new(w, c),
            );
        }
        // Snap lines finer than a step (1/32, triplets) when there is room.
        if snap < STEP && snap > 1 && g.cell * snap as f32 / STEP as f32 > 6.0 {
            let mut tk = (g.x0 / snap) * snap;
            while tk <= g.end() {
                if tk % STEP != 0 {
                    let x = g.x(tk);
                    gp.line_segment(
                        [pos2(x, g.grid.top()), pos2(x, g.grid.bottom())],
                        Stroke::new(1.0_f32, t::line().gamma_multiply(0.5)),
                    );
                }
                tk += snap;
            }
        }
        // Past the pattern end: shaded, still drawable (the pattern grows).
        let end_x = g.x(g.len);
        if end_x < g.grid.right() {
            let shade = Rect::from_min_max(
                pos2(end_x.max(g.grid.left()), ruler.top()),
                g.grid.right_bottom(),
            );
            p.rect_filled(shade, 0.0, egui::Color32::from_black_alpha(90));
            if end_x >= g.grid.left() {
                p.line_segment(
                    [pos2(end_x, ruler.top()), pos2(end_x, g.grid.bottom())],
                    Stroke::new(1.5_f32, t::wait()),
                );
            }
        }
        // The loop: a band on the ruler and a wash over the notes (as in the playlist).
        if let Some((a, b)) = self.pattern().loop_range {
            let (xa, xb) = (g.x(a), g.x(b));
            let lp = p.with_clip_rect(Rect::from_min_max(ruler.min, g.grid.max));
            lp.rect_filled(
                Rect::from_min_max(pos2(xa, ruler.top()), pos2(xb, ruler.top() + 5.0)),
                0.0,
                t::wait(),
            );
            lp.rect_filled(
                Rect::from_min_max(pos2(xa, ruler.top() + 5.0), pos2(xb, g.grid.bottom())),
                0.0,
                t::wait().gamma_multiply(0.07),
            );
            for x in [xa, xb] {
                lp.line_segment(
                    [pos2(x, ruler.top()), pos2(x, g.grid.bottom())],
                    Stroke::new(1.0_f32, t::wait().gamma_multiply(0.7)),
                );
            }
        }
        // Playhead: white line with a caret in the ruler (shown while playing
        // and when parked at a non-zero transport position).
        if (self.is_playing() || self.position_frames() > 0)
            && let Some(tick) = self.roll_playhead()
        {
            let x = g.x(tick);
            if (g.grid.left()..=g.grid.right()).contains(&x) {
                p.add(egui::Shape::convex_polygon(
                    vec![
                        pos2(x - 5.0, ruler.top() + 6.0),
                        pos2(x + 5.0, ruler.top() + 6.0),
                        pos2(x, ruler.bottom() - 2.0),
                    ],
                    t::text(),
                    Stroke::NONE,
                ));
                p.line_segment(
                    [pos2(x, g.grid.top()), pos2(x, g.grid.bottom())],
                    Stroke::new(1.5_f32, t::text()),
                );
            }
        }
    }

    pub(super) fn paint_notes(&self, p: &egui::Painter, g: &Geom) {
        let pat = self.pattern();
        let me = self.roll_inst;
        let vocal = self
            .song
            .instruments
            .iter()
            .find(|i| i.id == me)
            .and_then(|i| match &i.kind {
                keyframexl::sequence::InstrumentKind::Vocal { voice } => {
                    Some(voice.default_lyric.clone())
                }
                _ => None,
            });
        let range = g.bottom..=g.top;
        let on_screen = |s: Tick, l: Tick| s + l >= g.x0 && s <= g.end();
        let mut vis = Vec::new();
        self.roll_index
            .visible_indices_ordered(&pat.notes, g.x0, g.end(), &mut vis);
        let sel = crate::ui::roll_cull::SelLookup::new(&self.roll_sel);
        if self.ghosts {
            for &i in &vis {
                let n = &pat.notes[i];
                if n.instrument == me || !range.contains(&n.pitch) {
                    continue;
                }
                let r = g.note_rect(n.start, n.length, n.pitch);
                let (top, fill, _) = note_colors(n.color);
                p.rect_filled(r, 3.0, fill.gamma_multiply(0.25));
                p.rect_stroke(
                    r,
                    3.0,
                    Stroke::new(1.0_f32, top.gamma_multiply(0.5)),
                    egui::StrokeKind::Inside,
                );
            }
        }
        for (idx, s) in pat
            .slides
            .iter()
            .enumerate()
            .filter(|(_, s)| range.contains(&s.target) && on_screen(s.start, s.length))
        {
            let own = s.instrument == me;
            if !own && !self.ghosts {
                continue;
            }
            let selected_slide = own && self.roll_slide_sel.contains(&idx);
            let r = g.note_rect(s.start, s.length, s.target);
            let col = if own { t::wait() } else { t::strong() };
            if own {
                let fill = if selected_slide {
                    kit::mix(t::wait(), t::text(), 0.35)
                } else {
                    t::wait_soft()
                };
                p.rect_filled(r, 3.0, fill);
            }
            p.rect_stroke(r, 3.0, Stroke::new(1.5_f32, col), egui::StrokeKind::Inside);
            if selected_slide {
                p.rect_stroke(
                    r,
                    3.0,
                    Stroke::new(2.0_f32, t::text()),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(src) =
                self.roll_index
                    .slide_source(&pat.notes, s.instrument, s.group, s.start)
                && range.contains(&src.pitch)
            {
                p.line_segment(
                    [
                        pos2(r.left(), g.y(src.pitch) + g.row / 2.0),
                        pos2(r.right(), r.center().y),
                    ],
                    Stroke::new(1.5_f32, col),
                );
            }
            if own && r.width() > 64.0 {
                p.text(
                    pos2(r.left() + 8.0, r.center().y),
                    Align2::LEFT_CENTER,
                    crate::i18n::fill(self.tr().roll_slide_to, &[("note", &note_name(s.target))]),
                    t::sans(12.0),
                    t::text(),
                );
            }
        }
        for &i in &vis {
            let n = &pat.notes[i];
            if n.instrument != me || !range.contains(&n.pitch) {
                continue;
            }
            let r = g.note_rect(n.start, n.length, n.pitch);
            let soft = (1.0 - n.velocity as f32 / 127.0) * 0.7;
            let selected = sel.contains(n.id);
            let face = if n.muted {
                p.rect_stroke(
                    r,
                    4.0,
                    Stroke::new(1.5_f32, note_colors(n.color).0.gamma_multiply(0.45)),
                    egui::StrokeKind::Inside,
                );
                r
            } else {
                let (top, fill, edge) = note_colors(n.color);
                let (top, fill) = (
                    kit::mix(top, t::brand_soft(), soft),
                    kit::mix(fill, t::brand_soft(), soft),
                );
                // Selected notes read at a glance, box gone or not: the face
                // moves toward the text colour (the label ink follows below).
                let (top, fill) = if selected {
                    (
                        kit::mix(top, t::text(), 0.45),
                        kit::mix(fill, t::text(), 0.45),
                    )
                } else {
                    (top, fill)
                };
                if r.width() <= 6.0 || r.height() <= 6.0 {
                    p.rect_filled(r, 1.0, fill);
                    r
                } else {
                    kit::raised(p, r, 4.0, top, fill, edge, false, 1.0)
                }
            };
            if selected {
                p.rect_stroke(
                    r.expand(1.0),
                    4.0,
                    Stroke::new(2.0_f32, t::text()),
                    egui::StrokeKind::Outside,
                );
            }
            if n.porta {
                // FL marks porta notes with a ramp into the note.
                let w = (r.width() * 0.4).min(12.0);
                p.line_segment(
                    [
                        pos2(r.left() + 2.0, r.bottom() - 2.0),
                        pos2(r.left() + 2.0 + w, r.top() + 2.0),
                    ],
                    Stroke::new(
                        1.5_f32,
                        if selected && !n.muted {
                            t::bg().gamma_multiply(0.8)
                        } else {
                            t::text().gamma_multiply(0.8)
                        },
                    ),
                );
            }
            if face.width() > 34.0 && face.height() >= 12.0 {
                // On a selected face (moved toward `text()`) the ink that
                // stays readable in both themes is the background colour.
                let ink = if n.muted {
                    t::muted()
                } else if selected {
                    t::bg()
                } else {
                    t::on_brand()
                };
                match vocal.as_ref() {
                    // A singing channel names the syllable (what the note sings), not the pitch.
                    Some(default) => {
                        let (text, own) = match pat.lyrics.get(&n.id) {
                            Some(l) => (l.as_str(), true),
                            None => (default.as_str(), false),
                        };
                        let shown = kit::elide(p, text, t::semibold(13.0), face.width() - 10.0);
                        p.text(
                            pos2(face.left() + 6.0, face.center().y),
                            Align2::LEFT_CENTER,
                            shown,
                            t::semibold(13.0),
                            if own { ink } else { ink.gamma_multiply(0.55) },
                        );
                    }
                    None => {
                        p.text(
                            pos2(face.left() + 6.0, face.center().y),
                            Align2::LEFT_CENTER,
                            note_name(n.pitch),
                            t::sans(12.0),
                            ink,
                        );
                    }
                }
            }
        }
    }

    /// Lowest and highest pitch this instrument uses here (notes and slide targets), else C4.
    pub(super) fn note_span(&self, inst: u64) -> (u8, u8) {
        let pat = self.pattern();
        let v: Vec<u8> = pat
            .notes
            .iter()
            .filter(|n| n.instrument == inst)
            .map(|n| n.pitch)
            .chain(
                pat.slides
                    .iter()
                    .filter(|s| s.instrument == inst)
                    .map(|s| s.target),
            )
            .collect();
        match (v.iter().min(), v.iter().max()) {
            (Some(lo), Some(hi)) => (*lo, *hi),
            _ => (60, 60),
        }
    }

    /// Topmost note of the roll's channel under a point.
    pub(super) fn note_at(&self, g: &Geom, p: Pos2) -> Option<Note> {
        let (at, pitch) = g.locate(p)?;
        let me = self.roll_inst;
        let notes = &self.pattern().notes;
        if self.roll_index.matches(self.selected, notes) {
            self.roll_index.note_at(notes, me, at, pitch)
        } else {
            notes
                .iter()
                .rev()
                .find(|n| n.instrument == me && n.pitch == pitch && at >= n.start && at < n.end())
                .copied()
        }
    }

    /// The lyric being typed, over its note. Enter or Tab keeps it and moves
    /// on to the next note; Esc drops it.
    pub(super) fn lyric_overlay(&mut self, ui: &Ui, g: &Geom) {
        let Some((id, mut text)) = self.lyric_edit.clone() else {
            return;
        };
        let Some(n) = self.pattern().notes.iter().find(|n| n.id == id).copied() else {
            self.lyric_edit = None;
            return;
        };
        let r = g.note_rect(n.start, n.length, n.pitch);
        let key = egui::Id::new("lyric-edit-focus");
        let first = ui.ctx().data(|d| d.get_temp::<u64>(key)) != Some(id);
        let (mut done, mut cancel, mut next) = (false, false, false);
        let lyric_hint = self.tr().roll_lyric_hint;
        egui::Area::new(egui::Id::new(("lyric-edit", id)))
            .order(egui::Order::Foreground)
            .fixed_pos(r.left_top())
            .show(ui.ctx(), |ui| {
                let mut out = egui::TextEdit::singleline(&mut text)
                    .desired_width(r.width().max(96.0))
                    .font(t::semibold(13.0))
                    .hint_text(lyric_hint)
                    .show(ui);
                let resp = out.response.clone();
                if first {
                    // Typing replaces the old lyric.
                    resp.request_focus();
                    let n = text.chars().count();
                    out.state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(n),
                        )));
                    out.state.store(ui.ctx(), resp.id);
                    ui.ctx().data_mut(|d| d.insert_temp(key, id));
                } else if resp.lost_focus() {
                    let (enter, tab, esc) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::Enter),
                            i.key_pressed(egui::Key::Tab),
                            i.key_pressed(egui::Key::Escape),
                        )
                    });
                    done = true;
                    cancel = esc;
                    next = enter || tab;
                }
            });
        if done {
            ui.ctx().data_mut(|d| d.remove::<u64>(key));
            self.lyric_edit = None;
            if !cancel {
                self.set_lyric(id, &text);
                if next {
                    let order = self.vocal_notes_in_order();
                    if let Some(i) = order.iter().position(|x| *x == id)
                        && let Some(&following) = order.get(i + 1)
                    {
                        self.roll_sel = vec![following];
                        self.roll_slide_sel.clear();
                        self.start_lyric_edit(following);
                    }
                }
            }
        } else {
            self.lyric_edit = Some((id, text));
        }
    }

    pub(super) fn slide_at(&self, at: Tick, pitch: u8) -> Option<usize> {
        let me = self.roll_inst;
        self.pattern().slides.iter().rposition(|s| {
            s.instrument == me && s.target == pitch && at >= s.start && at < s.start + s.length
        })
    }

    /// This channel's slide under `q` and which part was hit.
    pub(super) fn slide_hit(&self, g: &Geom, q: Pos2) -> Option<(usize, MoveMode)> {
        let me = self.roll_inst;
        let slides = &self.pattern().slides;
        let i = slides.iter().rposition(|s| {
            s.instrument == me
                && g.visible(s.target)
                && g.note_rect(s.start, s.length, s.target).contains(q)
        })?;
        let s = slides[i];
        let probe = Note::new(me, s.start, s.length, s.target, 100);
        Some((i, Self::edge_mode(g, &probe, q.x)))
    }

    pub(super) fn edge_mode(g: &Geom, n: &Note, x: f32) -> MoveMode {
        let (a, b) = (g.x(n.start), g.x(n.end()));
        if b - a > EDGE_GRAB * 2.5 {
            if b - x < EDGE_GRAB {
                return MoveMode::ResizeRight;
            }
            if x - a < EDGE_GRAB * 0.8 {
                return MoveMode::ResizeLeft;
            }
        } else if b - x < EDGE_GRAB * 0.6 && b - a > 6.0 {
            return MoveMode::ResizeRight;
        }
        MoveMode::Move
    }
}
