//! Piano roll note operations: selection edits, clipboard, legato, chop and glue.

use super::*;
use crate::ui::{App, Tone};
use keyframexl::sequence::{Glide, Note, Tick};

impl App {
    // ---------------------------------------------------------------- note commands

    /// Toggle porta on the selection (all on unless all already are).
    pub(crate) fn porta_notes(&mut self) {
        if self.roll_sel.is_empty() {
            self.say(Tone::Quiet, self.tr().roll_porta_select_first);
            return;
        }
        self.checkpoint();
        let sel = self.roll_sel.clone();
        let on = !self
            .pattern()
            .notes
            .iter()
            .filter(|n| sel.contains(&n.id))
            .all(|n| n.porta);
        for n in self
            .pattern_mut()
            .notes
            .iter_mut()
            .filter(|n| sel.contains(&n.id))
        {
            n.porta = on;
        }
        self.publish();
        let tr = self.tr();
        let msg = if on {
            tr.roll_porta_on_notes.fmt(tr.lang, sel.len())
        } else {
            tr.roll_porta_off_notes.fmt(tr.lang, sel.len())
        };
        self.say(Tone::Quiet, msg);
    }

    /// Colour for new notes; recolours the selection too (one undo step).
    pub(crate) fn set_note_color(&mut self, c: u8) {
        self.note_color = c;
        let tr = self.tr();
        let color = tr.note_color_name(c).to_lowercase();
        if self.roll_sel.is_empty() {
            let msg = crate::i18n::fill(tr.roll_new_notes_color, &[("color", &color)]);
            self.say(Tone::Quiet, msg);
            return;
        }
        self.checkpoint();
        let sel = self.roll_sel.clone();
        for n in self
            .pattern_mut()
            .notes
            .iter_mut()
            .filter(|n| sel.contains(&n.id))
        {
            n.color = c;
        }
        self.publish();
        let msg = tr
            .roll_notes_coloured
            .fmt_with(tr.lang, sel.len(), &[("color", &color)]);
        self.say(Tone::Quiet, msg);
    }

    /// Cut this channel's notes that cross `at` in two (Slice tool). Returns the count.
    pub(crate) fn slice_notes_at(
        &mut self,
        at: Tick,
        pitches: std::ops::RangeInclusive<u8>,
    ) -> usize {
        let me = self.roll_inst;
        let pid = self.selected;
        let cut: Vec<Note> = self
            .pattern()
            .notes
            .iter()
            .filter(|n| {
                n.instrument == me && pitches.contains(&n.pitch) && n.start < at && n.end() > at
            })
            .copied()
            .collect();
        for n in &cut {
            if let Some(m) = self.note_mut(n.id) {
                m.length = at - n.start;
            }
            self.song.add_note(
                pid,
                Note {
                    start: at,
                    length: n.end() - at,
                    ..*n
                },
            );
        }
        cut.len()
    }

    pub(crate) fn select_all_notes(&mut self) {
        let me = self.roll_inst;
        self.roll_sel = self
            .pattern()
            .notes
            .iter()
            .filter(|n| n.instrument == me)
            .map(|n| n.id)
            .collect();
        self.roll_slide_sel = self
            .pattern()
            .slides
            .iter()
            .enumerate()
            .filter(|(_, s)| s.instrument == me)
            .map(|(i, _)| i)
            .collect();
    }

    /// Valid selected slides of this roll's channel: `(index, slide)`,
    /// deduped and in index order.
    pub(crate) fn selected_slides(&self) -> Vec<(usize, Glide)> {
        let me = self.roll_inst;
        let mut idxs = self.roll_slide_sel.clone();
        idxs.sort_unstable();
        idxs.dedup();
        idxs.into_iter()
            .filter_map(|i| self.pattern().slides.get(i).map(|s| (i, *s)))
            .filter(|(_, s)| s.instrument == me)
            .collect()
    }

    /// This channel's slides starting inside `[a, b)`: the slides a phrase of
    /// selected notes carries along even when only the notes were clicked.
    fn slides_in_span(&self, a: Tick, b: Tick) -> Vec<(usize, Glide)> {
        let me = self.roll_inst;
        self.pattern()
            .slides
            .iter()
            .enumerate()
            .filter(|(_, s)| s.instrument == me && s.start >= a && s.start < b)
            .map(|(i, s)| (i, *s))
            .collect()
    }

    /// The slides an operation on the selection includes: the selected ones,
    /// or (when only notes are selected) the ones starting inside the notes'
    /// span, so a clicked phrase keeps its glide markers.
    fn operation_slides(&self, notes: &[Note]) -> Vec<(usize, Glide)> {
        let sel = self.selected_slides();
        if !sel.is_empty() || notes.is_empty() {
            return sel;
        }
        let a = notes.iter().map(|n| n.start).min().unwrap_or(0);
        let b = notes.iter().map(|n| n.end()).max().unwrap_or(0);
        self.slides_in_span(a, b)
    }

    pub(crate) fn delete_selected_notes(&mut self) {
        let slides = self.selected_slides();
        if self.roll_sel.is_empty() && slides.is_empty() {
            return;
        }
        self.checkpoint();
        let sel = std::mem::take(&mut self.roll_sel);
        let idxs: Vec<usize> = slides.iter().map(|(i, _)| *i).collect();
        self.pattern_mut().notes.retain(|n| !sel.contains(&n.id));
        for i in idxs.iter().rev() {
            self.pattern_mut().slides.remove(*i);
        }
        self.roll_slide_sel.clear();
        self.publish();
        let tr = self.tr();
        let msg = tr.roll_notes_deleted.fmt(tr.lang, sel.len() + idxs.len());
        self.say(Tone::Quiet, msg);
    }

    pub(crate) fn copy_notes(&mut self, cut: bool) {
        let notes = self.selected_notes();
        let slides = self.operation_slides(&notes);
        if notes.is_empty() && slides.is_empty() {
            return;
        }
        let count = notes.len() + slides.len();
        self.note_clip = notes.clone();
        self.slide_clip = slides.iter().map(|(_, s)| *s).collect();
        self.pending_clip_sync = true;
        let tr = self.tr();
        if cut {
            self.checkpoint();
            let ids: Vec<u64> = notes.iter().map(|n| n.id).collect();
            self.pattern_mut().notes.retain(|n| !ids.contains(&n.id));
            for (i, _) in slides.iter().rev() {
                self.pattern_mut().slides.remove(*i);
            }
            self.clear_roll_sel();
            self.publish();
            let msg = tr.roll_notes_deleted.fmt(tr.lang, count);
            self.say(Tone::Quiet, msg);
        } else {
            let msg = tr.roll_notes_copied.fmt(tr.lang, count);
            self.say(Tone::Quiet, msg);
        }
    }

    /// Put the clipboard marker on the OS clipboard when the note clipboard
    /// changed (or a copy/cut is pending): while it holds no text the host
    /// swallows Ctrl+V before egui can see it. The rack's copy path
    /// reaches this too, through the signature check in `App::update`.
    pub(crate) fn flush_clip_sync(&mut self, ctx: &eframe::egui::Context) {
        if !self.has_note_or_slide_clip() {
            self.clip_sync_sig = 0;
            self.pending_clip_sync = false;
            return;
        }
        let sig = clip_signature(&self.note_clip, &self.slide_clip);
        if self.pending_clip_sync || sig != self.clip_sync_sig {
            self.clip_sync_sig = sig;
            self.pending_clip_sync = false;
            ctx.copy_text(NOTE_CLIP_MARKER.to_string());
        }
    }

    /// Paste where the notes were copied from, into this roll's channel; the
    /// pasted notes become the selection.
    pub(crate) fn paste_notes(&mut self) {
        if !self.has_note_or_slide_clip() {
            self.say(Tone::Quiet, self.tr().roll_nothing_to_paste);
            return;
        }
        self.checkpoint();
        let me = self.roll_inst;
        let pid = self.selected;
        let mut ids = Vec::new();
        for n in self.note_clip.clone() {
            ids.push(self.song.add_note(
                pid,
                Note {
                    instrument: me,
                    ..n
                },
            ));
        }
        let first_slide = self.pattern().slides.len();
        let clip = self.slide_clip.clone();
        self.pattern_mut().slides.extend(clip.iter().map(|s| Glide {
            instrument: me,
            ..*s
        }));
        self.fit_pattern();
        self.roll_sel = ids;
        self.roll_slide_sel = (first_slide..self.pattern().slides.len()).collect();
        self.publish();
        let tr = self.tr();
        let count = self.roll_sel.len() + self.roll_slide_sel.len();
        let msg = tr.roll_notes_pasted.fmt(tr.lang, count);
        self.say(Tone::Quiet, msg);
    }

    /// FL Ctrl+B: copy the selection right after itself.
    pub(crate) fn duplicate_notes(&mut self) {
        let notes = self.selected_notes();
        let slides = self.operation_slides(&notes);
        let a = notes
            .iter()
            .map(|n| n.start)
            .chain(slides.iter().map(|(_, s)| s.start))
            .min();
        let b = notes
            .iter()
            .map(|n| n.end())
            .chain(slides.iter().map(|(_, s)| s.start + s.length))
            .max();
        let (Some(a), Some(b)) = (a, b) else {
            return;
        };
        let grid = self.snap.grid().max(1);
        let span = ((b - a + grid - 1) / grid) * grid;
        self.checkpoint();
        let pid = self.selected;
        let mut ids = Vec::new();
        for n in notes {
            ids.push(self.song.add_note(
                pid,
                Note {
                    start: n.start + span,
                    ..n
                },
            ));
        }
        let first_slide = self.pattern().slides.len();
        self.pattern_mut()
            .slides
            .extend(slides.iter().map(|(_, s)| Glide {
                start: s.start + span,
                ..*s
            }));
        self.fit_pattern();
        self.roll_sel = ids;
        self.roll_slide_sel = (first_slide..self.pattern().slides.len()).collect();
        self.publish();
        let tr = self.tr();
        let count = self.roll_sel.len() + self.roll_slide_sel.len();
        let msg = tr
            .roll_notes_duplicated
            .fmt_with(tr.lang, count, &[("pos", &bar_pos(a + span))]);
        self.say(Tone::Quiet, msg);
    }

    /// Move the selection by ticks and semitones; `dlen` changes lengths.
    pub(crate) fn nudge_notes(&mut self, dt: Tick, dp: i16, dlen: Tick) {
        let notes = self.selected_notes();
        let slides = self.selected_slides();
        if notes.is_empty() && slides.is_empty() {
            return;
        }
        let lo_start = notes
            .iter()
            .map(|n| n.start)
            .chain(slides.iter().map(|(_, s)| s.start))
            .min()
            .unwrap_or(0);
        let dt = dt.max(-lo_start);
        let lo_p = notes
            .iter()
            .map(|n| n.pitch as i16)
            .chain(slides.iter().map(|(_, s)| s.target as i16))
            .min()
            .unwrap_or(0);
        let hi_p = notes
            .iter()
            .map(|n| n.pitch as i16)
            .chain(slides.iter().map(|(_, s)| s.target as i16))
            .max()
            .unwrap_or(127);
        let dp = dp.clamp(-lo_p, 127 - hi_p);
        if dt == 0 && dp == 0 && dlen == 0 {
            return;
        }
        self.checkpoint();
        for o in notes {
            if let Some(n) = self.note_mut(o.id) {
                n.start = o.start + dt;
                n.pitch = (o.pitch as i16 + dp) as u8;
                n.length = (o.length + dlen).max(1);
            }
        }
        for (i, o) in &slides {
            if let Some(s) = self.pattern_mut().slides.get_mut(*i) {
                s.start = o.start + dt;
                s.target = (o.target as i16 + dp) as u8;
                s.length = (o.length + dlen).max(1);
            }
        }
        self.fit_pattern();
        self.publish();
    }

    /// Ctrl+Q: note starts to the snap grid (the selection, else every note of the channel).
    pub(crate) fn quantize_notes(&mut self) {
        let grid = self.snap.grid();
        if grid <= 1 {
            self.say(Tone::Quiet, self.tr().roll_snap_off_quantize);
            return;
        }
        let me = self.roll_inst;
        let sel = self.roll_sel.clone();
        self.checkpoint();
        let mut moved = 0;
        for n in self
            .pattern_mut()
            .notes
            .iter_mut()
            .filter(|n| n.instrument == me && (sel.is_empty() || sel.contains(&n.id)))
        {
            let q = snap_round(n.start, grid, false);
            if q != n.start {
                n.start = q;
                moved += 1;
            }
        }
        if moved == 0 {
            self.history.pop();
            self.say(Tone::Quiet, self.tr().roll_already_on_grid);
            return;
        }
        self.fit_pattern();
        self.publish();
        let tr = self.tr();
        let msg =
            tr.roll_notes_quantized
                .fmt_with(tr.lang, moved, &[("snap", tr.snap_label(self.snap))]);
        self.say(Tone::Quiet, msg);
    }

    pub(crate) fn mute_notes(&mut self) {
        let sel = self.roll_sel.clone();
        if sel.is_empty() {
            return;
        }
        self.checkpoint();
        let all_muted = self.selected_notes().iter().all(|n| n.muted);
        for n in self
            .pattern_mut()
            .notes
            .iter_mut()
            .filter(|n| sel.contains(&n.id))
        {
            n.muted = !all_muted;
        }
        self.publish();
        let tr = self.tr();
        let msg = if all_muted {
            tr.roll_notes_unmuted_n.fmt(tr.lang, sel.len())
        } else {
            tr.roll_notes_muted_n.fmt(tr.lang, sel.len())
        };
        self.say(Tone::Quiet, msg);
    }

    /// The selection, or every note of the roll's channel when nothing is selected.
    pub(super) fn target_notes(&self) -> Vec<Note> {
        let me = self.roll_inst;
        let sel = &self.roll_sel;
        self.pattern()
            .notes
            .iter()
            .filter(|n| n.instrument == me && (sel.is_empty() || sel.contains(&n.id)))
            .copied()
            .collect()
    }

    /// Write edited copies back by id.
    pub(super) fn put_notes(&mut self, edited: &[Note]) {
        for e in edited {
            if let Some(n) = self.note_mut(e.id) {
                *n = *e;
            }
        }
    }

    /// Ctrl+L (FL: quick legato).
    pub(crate) fn legato_notes(&mut self) {
        let mut v = self.target_notes();
        self.checkpoint();
        let n = keyframexl::note_ops::legato(&mut v);
        if n == 0 {
            self.history.pop();
            self.say(Tone::Quiet, self.tr().roll_legato_none);
            return;
        }
        self.put_notes(&v);
        self.fit_pattern();
        self.publish();
        let tr = self.tr();
        let msg = tr.roll_legato_n.fmt(tr.lang, n);
        self.say(Tone::Quiet, msg);
    }

    /// Ctrl+U (FL: chop): notes cut into pieces of the snap grid.
    pub(crate) fn chop_notes(&mut self) {
        let grid = self.snap.grid();
        if grid <= 1 {
            self.say(Tone::Quiet, self.tr().roll_snap_off_chop);
            return;
        }
        let v = self.target_notes();
        if !v.iter().any(|n| n.length > grid) {
            let tr = self.tr();
            let msg = crate::i18n::fill(
                tr.roll_chop_none_longer,
                &[("snap", tr.snap_label(self.snap))],
            );
            self.say(Tone::Quiet, msg);
            return;
        }
        self.checkpoint();
        let pid = self.selected;
        let mut sel = Vec::new();
        let mut pieces = 0;
        for n in v {
            let parts = keyframexl::note_ops::chop(&n, grid);
            pieces += parts.len();
            for part in parts {
                if part.id == n.id {
                    self.put_notes(&[part]);
                    sel.push(part.id);
                } else {
                    sel.push(self.song.add_note(pid, part));
                }
            }
        }
        if !self.roll_sel.is_empty() {
            self.roll_sel = sel;
        }
        self.publish();
        let tr = self.tr();
        let msg =
            tr.roll_chopped_n
                .fmt_with(tr.lang, pieces, &[("snap", tr.snap_label(self.snap))]);
        self.say(Tone::Quiet, msg);
    }

    /// Ctrl+G (FL: glue): touching notes of one pitch become one.
    pub(crate) fn glue_notes(&mut self) {
        let v = self.target_notes();
        let (keep, gone) = keyframexl::note_ops::glue(&v);
        if gone.is_empty() {
            self.say(Tone::Quiet, self.tr().roll_glue_none);
            return;
        }
        self.checkpoint();
        self.put_notes(&keep);
        self.pattern_mut().notes.retain(|n| !gone.contains(&n.id));
        self.roll_sel.retain(|id| !gone.contains(id));
        self.publish();
        let tr = self.tr();
        let msg = tr.roll_glued_n.fmt(tr.lang, gone.len());
        self.say(Tone::Quiet, msg);
    }
}

/// Cheap fingerprint of a note clipboard: the count and, per note in order,
/// its id, start, pitch and length, then the same per slide. 0 only for an
/// empty clipboard.
fn clip_signature(notes: &[Note], slides: &[Glide]) -> u64 {
    if notes.is_empty() && slides.is_empty() {
        return 0;
    }
    let mut sig = (notes.len() as u64) ^ ((slides.len() as u64) << 32);
    for n in notes {
        let part =
            n.id ^ ((n.start as u64) << 8) ^ ((n.pitch as u64) << 32) ^ ((n.length as u64) << 40);
        sig = sig.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(part);
    }
    for s in slides {
        let part = ((s.start as u64) << 8)
            ^ ((s.target as u64) << 32)
            ^ ((s.length as u64) << 40)
            ^ ((s.group as u64) << 56);
        sig = sig.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(part);
    }
    if sig == 0 { 1 } else { sig }
}
