//! Piano roll shell: per-channel scroll/zoom state and the roll body layout.

use super::*;
use crate::theme as t;
use crate::ui::{App, Cmd, Tab, Tone, Tool, kit};
use eframe::egui::{self, Rect, Sense, Stroke, Ui, pos2, vec2};
use keyframexl::sequence::{BAR, MAX_BARS, Note, STEP, Tick, steps};

impl App {
    /// `pitch` moved onto the scale when "Snap notes to scale" is on.
    pub(crate) fn scale_pitch(&self, pitch: u8) -> u8 {
        match self.roll_scale {
            Some(sc) if self.scale_snap => sc.snap(pitch),
            _ => pitch,
        }
    }

    pub(super) fn channels(&self) -> Vec<(u64, String)> {
        self.song
            .instruments
            .iter()
            .map(|i| (i.id, i.name.clone()))
            .collect()
    }

    /// Notes of the roll's channel in the current pattern that are selected.
    pub(crate) fn selected_notes(&self) -> Vec<Note> {
        let me = self.roll_inst;
        self.pattern()
            .notes
            .iter()
            .filter(|n| n.instrument == me && self.roll_sel.contains(&n.id))
            .copied()
            .collect()
    }

    pub(super) fn note_mut(&mut self, id: u64) -> Option<&mut Note> {
        self.pattern_mut().notes.iter_mut().find(|n| n.id == id)
    }

    /// Grow the pattern to whole bars when notes run past its end (FL auto length).
    /// Where this pattern is playing, in its own ticks: in Pattern mode the
    /// transport folded into the pattern or its loop; in Song mode through
    /// the playlist clip of this pattern under the song playhead (a clip that
    /// runs past the pattern repeats it, FL), None between its clips.
    pub(crate) fn roll_playhead(&self) -> Option<Tick> {
        let t = self.playhead_tick();
        if !self.song_mode {
            return Some(t);
        }
        song_to_pattern_tick(&self.song, self.selected, t)
    }

    pub(crate) fn fit_pattern(&mut self) {
        let p = self.pattern_mut();
        let end = p
            .notes
            .iter()
            .map(|n| n.end())
            .chain(p.slides.iter().map(|s| s.start + s.length))
            .max()
            .unwrap_or(0);
        if end > p.length {
            p.length = (((end + BAR - 1) / BAR) * BAR).min(MAX_BARS * BAR);
        }
    }

    /// Several piano rolls can be open at once. One of them owns the
    /// selection, the keys and Paste (`roll_inst`): the focused one, or the
    /// one just clicked. The others draw with their own channel and give the
    /// owner back, so selecting in one roll and pasting in another works.
    pub(crate) fn roll(&mut self, ui: &mut Ui, inst: &mut u64) {
        let owner = self.roll_inst;
        let pressed =
            ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(ui.max_rect());
        let owner_open = self
            .ws
            .dock_ref()
            .iter_all_tabs()
            .any(|(_, t)| *t == Tab::Roll { instrument: owner });
        let mine = owner == *inst || pressed || !owner_open;
        if pressed {
            // A press here makes this roll the focused one, keys included:
            // the dock focus alone can point at the browser or a toolbar.
            // The dock tab is focused after this frame's draw, so an active
            // drag is not disturbed.
            let tab = Tab::Roll { instrument: *inst };
            if self.focus != Some(tab.clone()) {
                self.focus = Some(tab.clone());
                self.win(Cmd::Focus(tab));
            }
        }
        if mine && owner != *inst {
            self.clear_roll_sel();
        }
        self.roll_body(ui, inst);
        if !mine {
            self.roll_inst = owner;
        }
    }

    pub(super) fn sync_roll_index(&mut self) {
        let pid = self.selected;
        if let Some(pat) = self.song.patterns.iter().find(|p| p.id == pid) {
            self.roll_index.sync(pid, &pat.notes);
        }
    }

    pub(super) fn roll_body(&mut self, ui: &mut Ui, inst: &mut u64) {
        let prof = crate::ui::roll_cull::RollProfileScope::begin();
        self.sync_roll_index();
        self.midi_zones
            .push((ui.clip_rect().intersect(ui.max_rect()), *inst));
        let channels = self.channels();
        self.roll_inst = *inst;
        if !channels.iter().any(|(id, _)| *id == self.roll_inst)
            && let Some((id, _)) = channels.first()
        {
            self.roll_inst = *id;
        }
        let iname = channels
            .iter()
            .find(|(id, _)| *id == self.roll_inst)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| self.tr().roll_channel_fallback.into());
        let idx = self.pattern_index(self.selected) + 1;
        let sub = format!("{idx:02}  {}  ·  {iname}", self.pattern().name);
        self.roll_header(ui, &sub, &channels, &iname);
        if *inst != self.roll_inst {
            self.clear_roll_sel();
            // Keys follow the channel switch when the old roll held focus.
            if self.focus == Some(Tab::Roll { instrument: *inst }) {
                self.focus = Some(Tab::Roll {
                    instrument: self.roll_inst,
                });
            }
        }
        *inst = self.roll_inst;

        // Geometry: the roll always fits its window; pitch and time scroll inside.
        let (body, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let p = ui.painter().clone();
        // Event lane under the grid (FL event editor): its height is dragged at
        // the splitter above it; 0 folds it to the splitter alone. Very short
        // rolls drop it.
        let lane_key = egui::Id::new("roll-lane-h");
        let want: f32 = ui
            .data(|d| d.get_temp(lane_key))
            .unwrap_or((body.height() * 0.28).clamp(LANE_MIN, LANE_H));
        let fits = body.height() >= 180.0;
        let lane_h = if fits && want > 0.0 {
            want.clamp(LANE_MIN, (body.height() * 0.45).max(LANE_MIN))
        } else {
            0.0
        };
        let lane_gap = if fits { SPLIT_H } else { 0.0 };
        let me = self.roll_inst;
        let fixed = 4.0 + RULER_H + 3.0 + lane_gap + lane_h + 2.0;
        let plen = self.pattern().length;
        let grid_w = body.width() - 3.0 - KEYS_W;
        let mut v = match self.roll_view.get(&me) {
            Some(v) => *v,
            None => {
                // First open: show all of this channel's notes and the whole pattern.
                let (lo, hi) = self.note_span(me);
                // Lyrics are written on the notes: a singing channel keeps its rows tall enough to read them.
                let min_row = if self.is_vocal(me) { 20.0 } else { ROW_MIN };
                let row = ((body.height() - fixed) / (hi - lo + 5) as f32)
                    .floor()
                    .clamp(ROW_MIN, 18.0)
                    .max(min_row);
                let span = ((body.height() - fixed) / row).floor() - 1.0;
                RollView {
                    top: ((lo as f32 + hi as f32) / 2.0 + span / 2.0).round(),
                    row,
                    x0: 0.0,
                    cell: 0.0,
                }
            }
        };
        if v.cell <= 0.0 {
            v.cell = (grid_w / steps(plen) as f32).clamp(CELL_MIN, CELL_MAX);
        }
        let hover_grid = ui.rect_contains_pointer(Rect::from_min_size(
            body.min,
            vec2(body.width(), body.height() - lane_h - lane_gap),
        ));
        if hover_grid {
            // Compute current grid geometry before scroll so hovering a note
            // with plain mouse wheel adjusts its velocity instead of scrolling.
            let pre_h_avail = (body.height() - fixed).max(v.row * 4.0);
            let pre_rows =
                ((pre_h_avail / v.row).floor() as usize).clamp(4, (HIGHEST - LOWEST + 1) as usize);
            let pre_span = pre_rows as f32 - 1.0;
            let pre_well = Rect::from_min_size(
                body.min + vec2(0.0, 4.0),
                vec2(body.width(), RULER_H + v.row * pre_rows as f32 + 3.0),
            );
            let pre_inner = pre_well.shrink(1.5);
            let pre_grid = Rect::from_min_max(
                pos2(pre_inner.left() + KEYS_W, pre_inner.top() + RULER_H),
                pos2(
                    pre_inner.right(),
                    pre_inner.top() + RULER_H + v.row * pre_rows as f32,
                ),
            );
            let pre_top = v
                .top
                .clamp(LOWEST as f32 + pre_span, HIGHEST as f32)
                .round() as u8;
            let pre_g = Geom {
                grid: pre_grid,
                cell: v.cell,
                row: v.row,
                lane: Rect::NOTHING,
                top: pre_top,
                bottom: pre_top - pre_span as u8,
                len: plen,
                x0: v.x0 as Tick,
            };
            self.roll_wheel(
                ui,
                &mut v,
                &pre_g,
                body.left() + 3.0 + KEYS_W,
                body.top() + 4.0 + RULER_H,
            );
        }
        // Middle-button drag pans pitch and time (FL: drag with the wheel button).
        let pan_area = Rect::from_min_size(
            body.min,
            vec2(body.width(), body.height() - lane_h - lane_gap),
        );
        if let Some(d) = kit::middle_pan(ui, pan_area, ui.id().with("roll-pan")) {
            v.top += d.y / v.row;
            v.x0 = (v.x0 - d.x / v.cell * STEP as f32).max(0.0);
        }
        let grid_h_avail = (body.height() - fixed).max(v.row * 4.0);
        let n_rows =
            ((grid_h_avail / v.row).floor() as usize).clamp(4, (HIGHEST - LOWEST + 1) as usize);
        let well = Rect::from_min_size(
            body.min + vec2(0.0, 4.0),
            vec2(body.width(), RULER_H + v.row * n_rows as f32 + 3.0),
        );
        let inner = kit::sunken(&p, well, 8.0).shrink(1.5);
        let grid = Rect::from_min_max(
            pos2(inner.left() + KEYS_W, inner.top() + RULER_H),
            pos2(inner.right(), inner.top() + RULER_H + v.row * n_rows as f32),
        );
        let lane = Rect::from_min_max(
            pos2(well.left(), well.bottom() + lane_gap),
            pos2(well.right(), well.bottom() + lane_gap + lane_h),
        );
        let span = n_rows as f32 - 1.0;
        v.top = v.top.clamp(LOWEST as f32 + span, HIGHEST as f32);
        // Time scrolls up to two bars past the pattern end.
        let view_ticks = grid.width() / v.cell * STEP as f32;
        v.x0 =
            v.x0.clamp(0.0, ((plen + 2 * BAR) as f32 - view_ticks).max(0.0));
        // Follow the playhead (Pattern and Song modes): keep it on screen.
        if self.follow
            && self.is_playing()
            && let Some(play_tick) = self.roll_playhead()
        {
            let tick = play_tick as f32;
            if tick < v.x0 + 8.0 || tick > v.x0 + view_ticks - v.cell * 2.0 {
                v.x0 = (tick - view_ticks * 0.3)
                    .clamp(0.0, ((plen + 2 * BAR) as f32 - view_ticks).max(0.0));
            }
        }
        self.roll_view.insert(me, v);
        let top_i = v.top.round() as u8;
        let g = Geom {
            grid,
            cell: v.cell,
            row: v.row,
            lane,
            top: top_i,
            bottom: top_i - span as u8,
            len: plen,
            x0: v.x0 as Tick,
        };
        #[cfg(test)]
        {
            self.probe.roll = Some(g);
        }

        // Keys play while held; sliding across them plays each key (FL).
        // Handle interaction before painting so mouse-held and MIDI-held keys render in one pass.
        let keys = Rect::from_min_max(
            pos2(inner.left(), grid.top()),
            pos2(grid.left(), grid.bottom()),
        );
        let kr = ui.interact(keys, ui.id().with("roll-keys"), Sense::click_and_drag());
        if kr.is_pointer_button_down_on()
            && let Some(q) = ui.input(|i| i.pointer.interact_pos())
        {
            let (_, pitch) = g.locate_clamped(pos2(
                grid.left() + 1.0,
                q.y.clamp(grid.top(), grid.bottom() - 1.0),
            ));
            // Velocity from where the key is struck: further right is louder (FL).
            let vel = (40.0 + 87.0 * ((q.x - keys.left()) / keys.width()).clamp(0.0, 1.0)) as u8;
            self.hold_note(me, pitch, vel);
            self.key_down = Some(pitch);
        } else if self.key_down.take().is_some() {
            self.release_note();
        }
        self.paint_keys_and_grid(&p, &g, inner);
        // The ruler (pattern mode): click moves the playhead there; drag
        // selects a span the pattern then loops (FL); double-click clears it.
        let ruler = Rect::from_min_max(
            pos2(grid.left(), inner.top()),
            pos2(grid.right(), grid.top()),
        );
        let rr = ui.interact(ruler, ui.id().with("roll-ruler"), Sense::click_and_drag());
        let alt = ui.input(|i| i.modifiers.alt);
        let snap_grid = self.snap.grid();
        let ruler_tick = |x: f32| {
            snap_round(
                g.locate_clamped(pos2(x, grid.top() + 1.0)).0,
                snap_grid,
                alt,
            )
            .max(0)
        };
        if rr.double_clicked() {
            if self.pattern_mut().loop_range.take().is_some() {
                self.publish();
                self.say(Tone::Quiet, self.tr().roll_loop_cleared);
            }
        } else if rr.clicked()
            && let Some(q) = rr.interact_pointer_pos()
        {
            let (tick, _) = g.locate_clamped(pos2(q.x, grid.top() + 1.0));
            self.seek_tick(snap_floor(tick, self.snap.grid(), false));
        }
        if rr.dragged_by(egui::PointerButton::Primary)
            && let (Some(from), Some(to)) = (
                ui.input(|i| i.pointer.press_origin()),
                rr.interact_pointer_pos(),
            )
        {
            let (a, b) = (ruler_tick(from.x), ruler_tick(to.x));
            if a != b {
                self.pattern_mut().loop_range = Some((a.min(b), a.max(b)));
            }
        }
        if rr.drag_stopped_by(egui::PointerButton::Primary)
            && let Some((a, b)) = self.pattern().loop_range
        {
            // Grow the pattern when the span runs past its end.
            let p = self.pattern_mut();
            if b > p.length {
                p.length = ((b + BAR - 1) / BAR * BAR).min(MAX_BARS * BAR);
            }
            self.set_song_mode(false);
            self.publish();
            self.seek_tick(a);
            let msg = crate::i18n::fill(
                self.tr().roll_looping_span,
                &[("a", &bar_pos(a)), ("b", &bar_pos(b))],
            );
            self.say(Tone::Quiet, msg);
        }
        if rr.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let resp = ui.interact(grid, ui.id().with("roll-grid"), Sense::click_and_drag());
        let scrollbar_busy = self.roll_scrollbars(ui, &p, &g, plen);
        let ghost_key = ui.id().with("roll-ghost-click");
        let pointer = resp.interact_pointer_pos();
        let ghost = pointer.and_then(|q| {
            self.ghosts
                .then(|| self.roll_index.ghost_at(&self.pattern().notes, me, &g, q))
                .flatten()
        });
        let now = ui.input(|i| i.time);
        let prior: Option<(u64, u64, u64, u64, f64)> = ui.data(|d| d.get_temp(ghost_key));
        let switch = if resp.double_clicked() && !scrollbar_busy {
            pointer.and_then(|q| {
                let own = self.note_at(&g, q);
                let created = prior.filter(|(pattern, channel, _, target, time)| {
                    *pattern == self.selected
                        && *channel == me
                        && Some(*target) == ghost
                        && now - time < 1.0
                });
                if own.is_none()
                    || own.is_some_and(|n| created.is_some_and(|(_, _, id, _, _)| n.id == id))
                {
                    ghost.map(|target| (target, created.map(|(_, _, id, _, _)| id)))
                } else {
                    None
                }
            })
        } else {
            None
        };
        if let Some((target, created)) = switch {
            if let Some(id) = created {
                self.pattern_mut().notes.retain(|n| n.id != id);
                for song in self.history.iter_mut().rev().take(2) {
                    if let Some(pattern) = song.pattern_mut(self.selected) {
                        pattern.notes.retain(|n| n.id != id);
                    }
                }
            }
            self.roll_gesture = None;
            self.release_note();
            self.clear_roll_sel();
            if self.focus == Some(Tab::Roll { instrument: me }) {
                self.focus = Some(Tab::Roll { instrument: target });
            }
            self.roll_inst = target;
            *inst = target;
            ui.data_mut(|d| d.remove::<(u64, u64, u64, u64, f64)>(ghost_key));
            ui.ctx().request_repaint();
            return;
        }
        let new_on_ghost = ui.is_enabled()
            && !self.welcome_open
            && !scrollbar_busy
            && ui.input(|i| i.pointer.primary_pressed())
            && resp.hovered()
            && ghost.is_some()
            && pointer.is_some_and(|q| self.note_at(&g, q).is_none());
        let count = self.pattern().notes.len();
        self.roll_input(ui, &p, &g, &resp, scrollbar_busy);
        self.sync_roll_index();
        if new_on_ghost
            && self.pattern().notes.len() > count
            && let (Some(target), Some(&id)) = (ghost, self.roll_sel.first())
        {
            ui.data_mut(|d| d.insert_temp(ghost_key, (self.selected, me, id, target, now)));
        }
        self.paint_notes(&p.with_clip_rect(grid), &g);
        if matches!(self.tool, Tool::Draw | Tool::Paint | Tool::Select)
            || matches!(
                self.roll_gesture,
                Some((owner, Gesture::Stretch { .. })) if owner == me
            )
        {
            let sel = self.selected_notes();
            let active_ratio = match &self.roll_gesture {
                Some((
                    owner,
                    Gesture::Stretch {
                        origin, orig_span, ..
                    },
                )) if *owner == me && *orig_span > 0 => {
                    crate::ui::roll_stretch::selection_bounds(&sel)
                        .map(|b| (b.end - *origin) as f64 / *orig_span as f64)
                }
                _ => None,
            };
            crate::ui::roll_stretch::paint_handle(
                &p.with_clip_rect(grid),
                &g,
                &sel,
                resp.hover_pos(),
                active_ratio,
            );
        }
        if resp.double_clicked()
            && !scrollbar_busy
            && let Some(q) = resp.interact_pointer_pos()
            && let Some(n) = self.note_at(&g, q)
        {
            if self.roll_gesture.take().is_some() {
                self.history.pop();
            }
            self.release_note();
            if self.is_vocal(me) {
                self.start_lyric_edit(n.id);
            } else {
                self.roll_sel = vec![n.id];
                self.roll_slide_sel.clear();
                self.note_props = Some(NotePropsDialog {
                    pattern: self.selected,
                    note_id: n.id,
                    orig: n,
                });
            }
        }
        if self.is_vocal(me) {
            self.lyric_overlay(ui, &g);
        }
        if let Some((
            owner,
            Gesture::Select {
                from_tick,
                from_pitch,
                ..
            },
        )) = &self.roll_gesture
            && *owner == me
            && ui.input(|i| i.pointer.primary_down())
            && let Some(now) = ui.input(|i| i.pointer.interact_pos())
        {
            let from = pos2(g.x(*from_tick), g.y_f32(*from_pitch));
            let r = Rect::from_two_pos(from, now).intersect(grid);
            if r.is_positive() {
                p.rect_filled(r, 2.0, t::text().gamma_multiply(0.06));
                p.rect_stroke(
                    r,
                    2.0,
                    Stroke::new(1.0_f32, t::text()),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if self.focus == Some(Tab::Roll { instrument: me })
            || (self.focus.is_none() && self.roll_inst == me)
        {
            self.roll_keys(ui, &g);
        }
        if lane_gap > 0.0 {
            let split = Rect::from_min_max(
                pos2(well.left(), well.bottom()),
                pos2(well.right(), well.bottom() + lane_gap),
            );
            Self::lane_splitter(
                ui,
                &p,
                split,
                body.bottom() - 2.0,
                lane_h,
                lane_key,
                self.tr().lane_target_label(self.lane_target),
            );
        }
        if g.lane.height() > 0.0 {
            self.event_lane(ui, &p, &g);
        }
        prof.finish(self.pattern().notes.len());
    }
}
