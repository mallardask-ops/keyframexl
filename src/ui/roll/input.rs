//! Piano roll pointer input: tool gestures (draw, paint, slice, zoom, slide), drags and erase.

use super::*;
use crate::theme as t;
use crate::ui::{App, Tone, Tool};
use eframe::egui::{self, CursorIcon, Rect, Stroke, Ui, pos2};
use keyframexl::sequence::{BAR, Glide, MAX_BARS, Note, STEP, Tick};

impl App {
    pub(super) fn roll_input(
        &mut self,
        ui: &Ui,
        p: &egui::Painter,
        g: &Geom,
        resp: &egui::Response,
        scrollbar_busy: bool,
    ) {
        let (alt, shift, ctrl) =
            ui.input(|i| (i.modifiers.alt, i.modifiers.shift, i.modifiers.command));
        let grid = self.snap.grid();
        let me = self.roll_inst;
        let pointer = ui.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()));
        let (pressed, secondary_pressed, down, secondary_down) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.secondary_pressed(),
                i.pointer.primary_down(),
                i.pointer.secondary_down(),
            )
        });
        let can_start = ui.is_enabled() && !self.welcome_open && !scrollbar_busy;
        let over = can_start && pointer.is_some_and(|q| g.grid.contains(q)) && resp.hovered();

        // The window lost focus mid-gesture (a plugin editor, a screenshot):
        // the release will never arrive, so end the gesture here instead of
        // leaving it stuck. A box selection keeps what it already picked.
        if self.roll_gesture.is_some() && !ui.input(|i| i.focused) {
            self.roll_gesture = None;
            self.release_note();
            return;
        }
        if matches!(self.roll_gesture, Some((_, Gesture::Select { .. })))
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.roll_gesture = None;
            return;
        }

        // Cursor tells what a press will do.
        if can_start
            && self.roll_gesture.is_none()
            && let Some(hp) = resp.hover_pos()
            && g.grid.contains(hp)
        {
            let on_stretch = !ctrl
                && matches!(self.tool, Tool::Draw | Tool::Paint | Tool::Select)
                && crate::ui::roll_stretch::hit_handle(g, &self.selected_notes(), hp).is_some();
            if on_stretch {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                let tip = self.tr().roll_stretch_tip;
                egui::show_tooltip_at_pointer(
                    ui.ctx(),
                    ui.layer_id(),
                    ui.id().with("roll-stretch-tip"),
                    |ui| {
                        ui.label(tip);
                    },
                );
            } else {
                let hit = self.note_at(g, hp);
                let on_slide = if hit.is_none() && matches!(self.tool, Tool::Draw | Tool::Slide) {
                    self.slide_hit(g, hp)
                } else {
                    None
                };
                let icon = match (on_slide, self.tool) {
                    (Some((_, MoveMode::Move)), _) => CursorIcon::Grab,
                    (Some(_), _) => CursorIcon::ResizeHorizontal,
                    (None, tool) => match tool {
                        Tool::Draw | Tool::Paint | Tool::Select => match hit {
                            Some(n) => match Self::edge_mode(g, &n, hp.x) {
                                MoveMode::Move => CursorIcon::Grab,
                                _ => CursorIcon::ResizeHorizontal,
                            },
                            None if ctrl || self.tool == Tool::Select => CursorIcon::Crosshair,
                            None => CursorIcon::Default,
                        },
                        Tool::Delete if hit.is_some() => CursorIcon::NotAllowed,
                        Tool::Mute if hit.is_some() => CursorIcon::PointingHand,
                        Tool::Slice => CursorIcon::ResizeColumn,
                        Tool::Zoom => CursorIcon::ZoomIn,
                        _ => CursorIcon::Default,
                    },
                };
                ui.ctx().set_cursor_icon(icon);
            }
        }

        // ---- press: start a gesture
        if pressed && over && self.roll_gesture.as_ref().is_none_or(|g| g.0 != me) {
            let q = pointer.unwrap();
            let (at, pitch) = g.locate_clamped(q);
            let pitch = self.scale_pitch(pitch);
            let hit = self.note_at(g, q);
            let slide = if hit.is_none() && matches!(self.tool, Tool::Draw | Tool::Slide) && !ctrl {
                self.slide_hit(g, q)
            } else {
                None
            };
            let stretch_hit =
                if !ctrl && matches!(self.tool, Tool::Draw | Tool::Paint | Tool::Select) {
                    let sel = self.selected_notes();
                    crate::ui::roll_stretch::hit_handle(g, &sel, q).map(|b| (b, sel))
                } else {
                    None
                };
            let gesture = if let Some((b, orig)) = stretch_hit {
                self.checkpoint();
                Some(Gesture::Stretch {
                    origin: b.origin,
                    orig_span: b.span(),
                    orig,
                })
            } else if (ctrl && matches!(self.tool, Tool::Draw | Tool::Paint | Tool::Select))
                || (self.tool == Tool::Select && hit.is_none())
            {
                Some(Gesture::Select {
                    from_tick: g.tick_f(q.x),
                    from_pitch: g.pitch_f32(q.y),
                    add: shift,
                    base: if shift {
                        self.roll_sel.clone()
                    } else {
                        Vec::new()
                    },
                    base_slides: if shift {
                        self.roll_slide_sel.clone()
                    } else {
                        Vec::new()
                    },
                })
            } else if let Some((index, mode)) = slide {
                self.checkpoint();
                let orig = self.pattern().slides[index];
                Some(Gesture::SlideEdit {
                    index,
                    mode,
                    at,
                    pitch,
                    orig,
                })
            } else if self.tool == Tool::Slide {
                Some(Gesture::Slide { at, pitch })
            } else if self.tool == Tool::Delete {
                Some(Gesture::Erase)
            } else if self.tool == Tool::Mute {
                Some(Gesture::Mute {
                    to: hit.map(|n| !n.muted).unwrap_or(true),
                })
            } else if self.tool == Tool::Slice {
                Some(Gesture::Slice { from: q })
            } else if self.tool == Tool::Zoom {
                Some(Gesture::Zoom { from: q })
            } else if let Some(n) = hit {
                let mode = Self::edge_mode(g, &n, q.x);
                if !self.roll_sel.contains(&n.id) {
                    self.roll_sel = vec![n.id];
                    self.roll_slide_sel.clear();
                }
                let mut orig = self.selected_notes();
                self.checkpoint();
                let duplicate = shift && mode == MoveMode::Move;
                if duplicate {
                    // The copies move; the originals stay.
                    let mut ids = Vec::new();
                    let pid = self.selected;
                    for o in &mut orig {
                        let id = self.song.add_note(pid, *o);
                        ids.push(id);
                        o.id = id;
                    }
                    self.roll_sel = ids;
                }
                let anchor = orig
                    .iter()
                    .find(|o| o.start == n.start && o.pitch == n.pitch)
                    .map(|o| o.id)
                    .unwrap_or(n.id);
                if mode == MoveMode::Move {
                    // A singing note previews its own syllable.
                    let lyric = self
                        .pattern()
                        .lyrics
                        .get(&n.id)
                        .map(|l| keyframexl::vocal::lyric_hash(l))
                        .unwrap_or(0);
                    self.hold_note_sung(me, n.pitch, n.velocity, lyric);
                }
                Some(Gesture::Edit {
                    mode,
                    anchor,
                    at,
                    pitch,
                    orig,
                    duplicate,
                })
            } else {
                // Empty cell: place a note of the last length; the drag moves it.
                let start = snap_floor(at, grid, alt);
                let len = self.last_len.unwrap_or(grid.max(STEP / 4)).max(1);
                self.checkpoint();
                let pid = self.selected;
                let note = Note {
                    color: self.note_color,
                    porta: self.porta_new,
                    ..Note::new(me, start, len, pitch, self.velocity)
                };
                let id = self.song.add_note(pid, note);
                self.fit_pattern();
                self.roll_sel = vec![id];
                self.roll_slide_sel.clear();
                self.hold_note(me, pitch, self.velocity);
                if self.tool == Tool::Paint {
                    Some(Gesture::Paint {
                        len,
                        anchor: start,
                        last_step: 0,
                        last_pitch: pitch,
                        lock_pitch: shift,
                    })
                } else {
                    Some(Gesture::Edit {
                        mode: MoveMode::Move,
                        anchor: id,
                        at,
                        pitch,
                        orig: vec![Note { id, ..note }],
                        duplicate: false,
                    })
                }
            };
            if let Some(gs) = gesture {
                self.roll_gesture = Some((me, gs));
            }
        }
        if secondary_pressed && over && self.roll_gesture.is_none() {
            if self.tool == Tool::Zoom {
                let x = pointer.map(|q| q.x).unwrap_or(g.grid.center().x);
                self.zoom_roll(g, x, x, 0.5);
            } else {
                self.roll_gesture = Some((me, Gesture::Erase));
            }
        }

        // ---- hold: apply the gesture live
        let Some((owner, gesture)) = self.roll_gesture.clone() else {
            return;
        };
        if owner != me {
            if !down {
                self.roll_gesture = None;
            }
            return;
        }
        let q = pointer.unwrap_or_default();
        let (at, pitch) = g.locate_clamped(q);
        match &gesture {
            Gesture::Edit {
                mode,
                anchor,
                at: from,
                pitch: from_pitch,
                orig,
                ..
            } if down => {
                let Some(a) = orig.iter().find(|o| o.id == *anchor).copied() else {
                    return;
                };
                let min = if alt { 1 } else { grid.max(1) };
                let lo_start = orig.iter().map(|o| o.start).min().unwrap_or(0);
                match mode {
                    MoveMode::Move => {
                        let target = snap_round(a.start + (at - from), grid, alt);
                        let dt = (target - a.start).max(-lo_start);
                        let dp_raw = pitch as i16 - *from_pitch as i16;
                        // On a scale the grabbed note lands on it; a chord keeps its shape.
                        let dp_raw = self.scale_pitch((a.pitch as i16 + dp_raw).clamp(0, 127) as u8)
                            as i16
                            - a.pitch as i16;
                        let lo_p = orig.iter().map(|o| o.pitch).min().unwrap_or(0) as i16;
                        let hi_p = orig.iter().map(|o| o.pitch).max().unwrap_or(127) as i16;
                        let dp = dp_raw.clamp(-lo_p, 127 - hi_p);
                        for o in orig {
                            if let Some(n) = self.note_mut(o.id) {
                                n.start = o.start + dt;
                                n.pitch = (o.pitch as i16 + dp) as u8;
                            }
                        }
                        if self.held.is_some() {
                            self.hold_note(me, (a.pitch as i16 + dp) as u8, a.velocity);
                        }
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    }
                    MoveMode::ResizeRight => {
                        let end = snap_round(at.max(a.start), grid, alt).max(a.start + min);
                        let d = end - a.end();
                        for o in orig {
                            if let Some(n) = self.note_mut(o.id) {
                                n.length = (o.length + d).max(min.min(o.length));
                            }
                        }
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    }
                    MoveMode::ResizeLeft => {
                        let s = snap_round(at, grid, alt).clamp(0, a.end() - min);
                        let d = (s - a.start).max(-lo_start);
                        for o in orig {
                            if let Some(n) = self.note_mut(o.id) {
                                let ns = (o.start + d).min(o.end() - 1).max(0);
                                n.length = o.end() - ns;
                                n.start = ns;
                            }
                        }
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    }
                }
            }
            Gesture::Stretch {
                origin,
                orig_span,
                orig,
            } if down => {
                let new_span = crate::ui::roll_stretch::target_span(*origin, at, grid, alt);
                for o in orig {
                    if let Some(n) = self.note_mut(o.id) {
                        let (ns, nl) =
                            crate::ui::roll_stretch::stretch_note(o, *origin, *orig_span, new_span);
                        n.start = ns;
                        n.length = nl;
                    }
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            Gesture::Slide {
                at: from,
                pitch: sp,
            } if down => {
                let a = snap_floor((*from).min(at), grid, alt);
                let b = if alt {
                    (*from).max(at).max(a + 1)
                } else {
                    snap_floor((*from).max(at), grid, false) + grid
                };
                p.rect_stroke(
                    g.note_rect(a, b - a, *sp),
                    4.0,
                    Stroke::new(1.5_f32, t::text()),
                    egui::StrokeKind::Inside,
                );
            }
            Gesture::SlideEdit {
                index,
                mode,
                at: from,
                pitch: from_pitch,
                orig,
            } if down => {
                let min = if alt { 1 } else { grid.max(1) };
                let mut s = *orig;
                match mode {
                    MoveMode::Move => {
                        s.start = snap_round(orig.start + (at - from), grid, alt).max(0);
                        s.target = (orig.target as i16 + pitch as i16 - *from_pitch as i16)
                            .clamp(0, 127) as u8;
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    }
                    MoveMode::ResizeRight => {
                        let end = snap_round(at, grid, alt).max(orig.start + min);
                        s.length = end - orig.start;
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    }
                    MoveMode::ResizeLeft => {
                        let end = orig.start + orig.length;
                        s.start = snap_round(at, grid, alt).clamp(0, end - min);
                        s.length = end - s.start;
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    }
                }
                if let Some(slot) = self.pattern_mut().slides.get_mut(*index) {
                    *slot = s;
                }
            }
            Gesture::Paint {
                len,
                anchor,
                last_step,
                last_pitch,
                lock_pitch,
            } if down => {
                let p_cur = if *lock_pitch || shift {
                    *last_pitch
                } else {
                    self.scale_pitch(pitch)
                };
                let step_len = (*len).max(1);
                let cur_step = (at - *anchor).div_euclid(step_len);
                let pid = self.selected;
                let mut added = false;
                let mut place_at =
                    |this: &mut Self, nx: Tick, note_pitch: u8| {
                        if nx >= 0
                            && nx + step_len <= MAX_BARS * BAR
                            && !this.pattern().notes.iter().any(|n| {
                                n.instrument == me && n.pitch == note_pitch && n.start == nx
                            })
                        {
                            let note = Note {
                                color: this.note_color,
                                porta: this.porta_new,
                                ..Note::new(me, nx, step_len, note_pitch, this.velocity)
                            };
                            this.song.add_note(pid, note);
                            added = true;
                        }
                    };
                if cur_step != *last_step {
                    let dir = (cur_step - *last_step).signum();
                    let mut s = *last_step + dir;
                    loop {
                        place_at(self, *anchor + s * step_len, p_cur);
                        if s == cur_step {
                            break;
                        }
                        s += dir;
                    }
                } else if p_cur != *last_pitch {
                    place_at(self, *anchor + cur_step * step_len, p_cur);
                }
                if p_cur != *last_pitch {
                    self.hold_note(me, p_cur, self.velocity);
                }
                if cur_step != *last_step || p_cur != *last_pitch {
                    self.roll_gesture = Some((
                        me,
                        Gesture::Paint {
                            len: *len,
                            anchor: *anchor,
                            last_step: cur_step,
                            last_pitch: p_cur,
                            lock_pitch: *lock_pitch,
                        },
                    ));
                    if added {
                        self.fit_pattern();
                    }
                }
            }
            Gesture::Mute { to } if down => {
                if let Some(n) = self.note_at(g, q)
                    && n.muted != *to
                {
                    self.erase_once();
                    if let Some(m) = self.note_mut(n.id) {
                        m.muted = *to;
                    }
                }
            }
            Gesture::Slice { from } if down => {
                let x = g.x(snap_round(at, grid, alt));
                p.line_segment(
                    [
                        pos2(x, from.y.min(q.y) - g.row / 2.0),
                        pos2(x, from.y.max(q.y) + g.row / 2.0),
                    ],
                    Stroke::new(1.5_f32, t::text()),
                );
            }
            Gesture::Zoom { from } if down => {
                let r = Rect::from_x_y_ranges(from.x.min(q.x)..=from.x.max(q.x), g.grid.y_range());
                p.rect_filled(r, 0.0, t::hi());
                p.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0_f32, t::strong()),
                    egui::StrokeKind::Inside,
                );
            }
            Gesture::Select {
                from_tick,
                from_pitch,
                add,
                base,
                base_slides,
            } if down => {
                let cur_tick = g.tick_f(q.x);
                let cur_pitch = g.pitch_f32(q.y);
                let (t0, t1) = ((*from_tick).min(cur_tick), (*from_tick).max(cur_tick));
                let (p0, p1) = (from_pitch.min(cur_pitch), from_pitch.max(cur_pitch));
                let hits = self
                    .roll_index
                    .marquee_hits(&self.pattern().notes, me, t0, t1, p0, p1);
                let slide_hits = self.marquee_slide_hits(t0, t1, p0, p1);
                self.roll_sel = if *add { base.clone() } else { Vec::new() };
                for id in hits {
                    if !self.roll_sel.contains(&id) {
                        self.roll_sel.push(id);
                    }
                }
                self.roll_slide_sel = if *add {
                    base_slides.clone()
                } else {
                    Vec::new()
                };
                for i in slide_hits {
                    if !self.roll_slide_sel.contains(&i) {
                        self.roll_slide_sel.push(i);
                    }
                }
            }
            Gesture::Erase
                if (secondary_down || (self.tool == Tool::Delete && down))
                    && g.grid.contains(q) =>
            {
                if self.tool == Tool::Slide {
                    if let Some(i) = self.slide_at(at, pitch) {
                        self.erase_once();
                        self.pattern_mut().slides.remove(i);
                        for sel in &mut self.roll_slide_sel {
                            if *sel == i {
                                *sel = usize::MAX;
                            } else if *sel > i {
                                *sel -= 1;
                            }
                        }
                        self.roll_slide_sel.retain(|x| *x != usize::MAX);
                    }
                } else if let Some(n) = self.note_at(g, q) {
                    self.erase_once();
                    self.pattern_mut().notes.retain(|x| x.id != n.id);
                    self.roll_sel.retain(|x| *x != n.id);
                }
            }
            _ => {}
        }

        // ---- release: commit
        let released = match gesture {
            Gesture::Erase => !secondary_down && !(self.tool == Tool::Delete && down),
            _ => !down,
        };
        if !released {
            return;
        }
        self.roll_gesture = None;
        self.release_note();
        match gesture {
            Gesture::Stretch {
                origin,
                orig_span,
                orig,
            } => {
                let now: Vec<Note> = orig
                    .iter()
                    .filter_map(|o| self.pattern().notes.iter().find(|n| n.id == o.id).copied())
                    .collect();
                let changed = now
                    .iter()
                    .zip(&orig)
                    .any(|(n, o)| (n.start, n.length) != (o.start, o.length));
                if !changed {
                    self.history.pop();
                    return;
                }
                self.fit_pattern();
                self.publish();
                let new_end = now.iter().map(|n| n.end()).max().unwrap_or(origin);
                let ratio = (new_end - origin).max(1) as f64 / orig_span.max(1) as f64;
                let tr = self.tr();
                let what = tr.roll_notes_count.fmt(tr.lang, now.len());
                self.say(
                    Tone::Quiet,
                    crate::i18n::fill(
                        tr.roll_notes_stretched,
                        &[("what", &what), ("ratio", &format!("{ratio:.2}"))],
                    ),
                );
            }
            Gesture::Edit {
                mode,
                anchor,
                orig,
                duplicate,
                ..
            } => {
                let now: Vec<Note> = orig
                    .iter()
                    .filter_map(|o| self.pattern().notes.iter().find(|n| n.id == o.id).copied())
                    .collect();
                let moved = now
                    .iter()
                    .zip(&orig)
                    .any(|(n, o)| (n.start, n.length, n.pitch) != (o.start, o.length, o.pitch));
                let created = !duplicate
                    && orig.len() == 1
                    && self.history.last().is_some_and(|h| {
                        !h.patterns
                            .iter()
                            .any(|p| p.notes.iter().any(|n| n.id == anchor))
                    });
                if !moved && !created {
                    // A click on a note: selection only. Undo the copies of a Shift+click.
                    if duplicate && let Some(prev) = self.history.pop() {
                        self.song = prev;
                        self.roll_sel = orig.iter().map(|o| o.id).collect();
                    } else {
                        self.history.pop();
                    }
                    return;
                }
                self.fit_pattern();
                if let Some(a) = now.iter().find(|n| n.id == anchor) {
                    self.last_len = Some(a.length);
                }
                self.publish();
                let a = now
                    .iter()
                    .find(|n| n.id == anchor)
                    .copied()
                    .unwrap_or(orig[0]);
                let tr = self.tr();
                let many = if now.len() > 1 {
                    tr.roll_notes_count.fmt(tr.lang, now.len())
                } else {
                    note_name(a.pitch)
                };
                let text = if created && !moved {
                    crate::i18n::fill(
                        tr.roll_note_placed,
                        &[
                            ("note", &note_name(a.pitch)),
                            ("pos", &bar_pos(a.start)),
                            ("len", &tr.length_text(a.length)),
                        ],
                    )
                } else if duplicate {
                    crate::i18n::fill(
                        tr.roll_notes_copied_to,
                        &[("what", &many), ("pos", &bar_pos(a.start))],
                    )
                } else {
                    match mode {
                        MoveMode::Move => crate::i18n::fill(
                            tr.roll_notes_moved_to,
                            &[("what", &many), ("pos", &bar_pos(a.start))],
                        ),
                        _ => crate::i18n::fill(
                            tr.roll_notes_resized,
                            &[("what", &many), ("len", &tr.length_text(a.length))],
                        ),
                    }
                };
                self.say(Tone::Quiet, text);
            }
            Gesture::Select {
                from_tick,
                from_pitch,
                add,
                base,
                base_slides,
            } => {
                if let Some(q) = pointer {
                    let cur_tick = g.tick_f(q.x);
                    let cur_pitch = g.pitch_f32(q.y);
                    let is_click = from_tick == cur_tick && (from_pitch - cur_pitch).abs() < 0.05;
                    if is_click && let Some(n) = self.note_at(g, q) {
                        if add {
                            self.roll_sel = base;
                            if let Some(pos) = self.roll_sel.iter().position(|&id| id == n.id) {
                                self.roll_sel.remove(pos);
                            } else {
                                self.roll_sel.push(n.id);
                            }
                            self.roll_slide_sel = base_slides;
                        } else {
                            self.roll_sel = vec![n.id];
                            self.roll_slide_sel.clear();
                        }
                    } else {
                        let (t0, t1) = (from_tick.min(cur_tick), from_tick.max(cur_tick));
                        let (p0, p1) = (from_pitch.min(cur_pitch), from_pitch.max(cur_pitch));
                        let hits =
                            self.roll_index
                                .marquee_hits(&self.pattern().notes, me, t0, t1, p0, p1);
                        let slide_hits = self.marquee_slide_hits(t0, t1, p0, p1);
                        self.roll_sel = if add { base } else { Vec::new() };
                        for id in hits {
                            if !self.roll_sel.contains(&id) {
                                self.roll_sel.push(id);
                            }
                        }
                        self.roll_slide_sel = if add { base_slides } else { Vec::new() };
                        for i in slide_hits {
                            if !self.roll_slide_sel.contains(&i) {
                                self.roll_slide_sel.push(i);
                            }
                        }
                    }
                }
                let tr = self.tr();
                let count = self.roll_sel.len() + self.roll_slide_sel.len();
                let msg = tr.roll_notes_selected.fmt(tr.lang, count);
                self.say(Tone::Quiet, msg);
            }
            Gesture::Erase => {
                if self.erasing {
                    self.erasing = false;
                    self.publish();
                    self.say(Tone::Quiet, self.tr().roll_erased);
                }
            }
            Gesture::Mute { to } => {
                if self.erasing {
                    self.erasing = false;
                    self.publish();
                    let tr = self.tr();
                    self.say(
                        Tone::Quiet,
                        if to {
                            tr.roll_notes_muted_status
                        } else {
                            tr.roll_notes_unmuted_status
                        },
                    );
                }
            }
            Gesture::SlideEdit { index, orig, .. } => {
                let now = self.pattern().slides.get(index).copied();
                if now == Some(orig) {
                    self.history.pop();
                    let msg = crate::i18n::fill(
                        self.tr().roll_slide_help,
                        &[("note", &note_name(orig.target))],
                    );
                    self.say(Tone::Quiet, msg);
                } else if let Some(s) = now {
                    self.fit_pattern();
                    self.publish();
                    let tr = self.tr();
                    let msg = crate::i18n::fill(
                        tr.roll_slide_edited,
                        &[
                            ("note", &note_name(s.target)),
                            ("pos", &bar_pos(s.start)),
                            ("len", &tr.length_text(s.length)),
                        ],
                    );
                    self.say(Tone::Quiet, msg);
                }
            }
            Gesture::Paint {
                len,
                anchor,
                last_step,
                last_pitch,
                ..
            } => {
                self.fit_pattern();
                self.publish();
                self.last_len = Some(len);
                let end_pos = (anchor + (last_step + 1) * len).max(0);
                let msg = crate::i18n::fill(
                    self.tr().roll_painted,
                    &[("note", &note_name(last_pitch)), ("pos", &bar_pos(end_pos))],
                );
                self.say(Tone::Quiet, msg);
            }
            Gesture::Slice { from } => {
                let cut = snap_round(at, grid, alt);
                let (_, p0) = g.locate_clamped(from);
                self.checkpoint();
                let n = self.slice_notes_at(cut, p0.min(pitch)..=p0.max(pitch));
                if n == 0 {
                    self.history.pop();
                    self.say(Tone::Quiet, self.tr().roll_slice_none);
                } else {
                    self.publish();
                    let tr = self.tr();
                    let msg = tr
                        .roll_notes_cut_at
                        .fmt_with(tr.lang, n, &[("pos", &bar_pos(cut))]);
                    self.say(Tone::Quiet, msg);
                }
            }
            Gesture::Zoom { from } => self.zoom_roll(g, from.x, q.x, 2.0),
            Gesture::Slide {
                at: from,
                pitch: sp,
            } => {
                let a = snap_floor(from.min(at), grid, alt);
                let b = if alt {
                    from.max(at).max(a + 1)
                } else {
                    snap_floor(from.max(at), grid, false) + grid
                };
                self.checkpoint();
                self.pattern_mut().slides.push(Glide {
                    start: a,
                    length: b - a,
                    target: sp,
                    group: 0,
                    instrument: me,
                });
                self.fit_pattern();
                self.publish();
                let msg = crate::i18n::fill(
                    self.tr().roll_slide_added,
                    &[("note", &note_name(sp)), ("pos", &bar_pos(a))],
                );
                self.say(Tone::Quiet, msg);
            }
        }
    }

    /// Indices of this roll's slides intersecting a marquee box
    /// `[t0, t1] x [p0, p1]` (the same pitch convention as `marquee_hits`).
    pub(super) fn marquee_slide_hits(&self, t0: Tick, t1: Tick, p0: f32, p1: f32) -> Vec<usize> {
        let me = self.roll_inst;
        self.pattern()
            .slides
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if s.instrument != me || s.start + s.length <= t0 || s.start > t1 {
                    return false;
                }
                if p1 > p0 {
                    (s.target as f32 + 1.0) > p0 && (s.target as f32) < p1
                } else {
                    (s.target as f32 + 1.0) >= p0 && (s.target as f32) <= p1
                }
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Zoom tool: a drawn span fills the view; a click zooms by `factor` there.
    pub(super) fn zoom_roll(&mut self, g: &Geom, a: f32, b: f32, factor: f32) {
        let me = self.roll_inst;
        let Some(v) = self.roll_view.get_mut(&me) else {
            return;
        };
        let tick_at = |x: f32| v.x0 + (x - g.grid.left()) / v.cell * STEP as f32;
        let (lo, hi) = (a.min(b), a.max(b));
        if hi - lo >= 6.0 {
            let (t0, t1) = (tick_at(lo), tick_at(hi));
            v.cell = (g.grid.width() / ((t1 - t0) / STEP as f32)).clamp(CELL_MIN, CELL_MAX);
            v.x0 = t0.max(0.0);
        } else {
            let t = tick_at(lo);
            v.cell = (v.cell * factor).clamp(CELL_MIN, CELL_MAX);
            v.x0 = (t - (lo - g.grid.left()) / v.cell * STEP as f32).max(0.0);
        }
    }

    /// First erase of a right-drag takes the undo step.
    pub(super) fn erase_once(&mut self) {
        if !self.erasing {
            self.checkpoint();
            self.erasing = true;
        }
    }
}
