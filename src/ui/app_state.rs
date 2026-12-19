//! Status line, undo history, publishing to the audio engine, and patterns.

use super::*;

impl App {
    // ------------------------------------------------------------ state

    pub(crate) fn say(&mut self, tone: Tone, text: impl Into<String>) {
        self.status = (tone, text.into());
    }

    pub(crate) fn checkpoint(&mut self) {
        self.edits += 1;
        self.history.push(self.song.clone());
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.future.clear();
    }

    pub(crate) fn dirty(&self) -> bool {
        self.edits != self.saved_edits
    }

    pub(crate) fn undo(&mut self) -> bool {
        let tr = self.tr();
        self.settle_plugin_states();
        if let Some(prev) = self.history.pop() {
            self.edits += 1;
            self.future.push(std::mem::replace(&mut self.song, prev));
            if let Some(left) = self.future.pop() {
                self.restore_plugin_states(&left);
                self.future.push(left);
            }
            self.fix_selection();
            self.clear_roll_sel();
            self.publish();
            self.say(Tone::Quiet, tr.status_undone);
            true
        } else {
            self.say(Tone::Quiet, tr.edit_nothing_undo);
            false
        }
    }

    pub(crate) fn redo(&mut self) -> bool {
        let tr = self.tr();
        self.settle_plugin_states();
        if let Some(next) = self.future.pop() {
            self.edits += 1;
            self.history.push(std::mem::replace(&mut self.song, next));
            if let Some(left) = self.history.pop() {
                self.restore_plugin_states(&left);
                self.history.push(left);
            }
            self.fix_selection();
            self.clear_roll_sel();
            self.publish();
            self.say(Tone::Quiet, tr.status_redone);
            true
        } else {
            self.say(Tone::Quiet, tr.edit_nothing_redo);
            false
        }
    }

    fn fix_selection(&mut self) {
        if !self.song.patterns.iter().any(|p| p.id == self.selected) {
            self.selected = self.song.patterns[0].id;
        }
        if self.clip.is_some_and(|i| i >= self.song.clips.len()) {
            self.clip = None;
        }
    }

    pub(crate) fn publish(&self) {
        if let Some(a) = &self.audio {
            a.send_song(self.song.clone());
            a.pattern.store(self.selected, Ordering::Relaxed);
        }
    }

    /// Stream a single live parameter tweak lock-free over `rtrb` without cloning the song.
    /// Falls back to a full song snapshot only if the parameter ring is full.
    pub(crate) fn publish_param(&self, target: keyframexl::automation::Target, value: f32) {
        if let Some(a) = &self.audio
            && !a.send_param(target, value)
        {
            a.send_song(self.song.clone());
        }
    }

    pub(crate) fn pattern(&self) -> &keyframexl::sequence::Pattern {
        self.song
            .patterns
            .iter()
            .find(|p| p.id == self.selected)
            .expect("selected pattern exists")
    }

    pub(crate) fn pattern_mut(&mut self) -> &mut keyframexl::sequence::Pattern {
        let id = self.selected;
        self.song.pattern_mut(id).expect("selected pattern exists")
    }

    pub(crate) fn pattern_index(&self, id: u64) -> usize {
        self.song
            .patterns
            .iter()
            .position(|p| p.id == id)
            .unwrap_or(0)
    }

    pub(crate) fn select_pattern(&mut self, id: u64) {
        self.last_clip = None;
        self.select_pattern_keep_clip(id);
    }

    /// Switch the selected pattern without cloning/re-publishing `Song`
    /// (so scrolling patterns while Song mode plays never glitches audio).
    pub(crate) fn select_pattern_keep_clip(&mut self, id: u64) {
        if self.selected == id {
            return;
        }
        self.selected = id;
        self.clear_roll_sel();
        if let Some(a) = &self.audio {
            a.pattern.store(self.selected, Ordering::Relaxed);
        }
    }

    pub(crate) fn new_pattern(&mut self) {
        let tr = self.tr();
        self.checkpoint();
        let id = self.song.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        self.song
            .patterns
            .push(keyframexl::sequence::Pattern::new(id, &format!("Pattern {id}")).into());
        // Keep the new pattern right after the current one.
        let at = self.pattern_index(self.selected) + 1;
        let p = self.song.patterns.pop().expect("pushed");
        self.song
            .patterns
            .insert(at.min(self.song.patterns.len()), p);
        self.selected = id;
        self.clear_roll_sel();
        self.publish();
        self.say(
            Tone::Quiet,
            crate::i18n::fill(tr.status_pattern_added, &[("id", &id.to_string())]),
        );
    }

    /// FL F4: the next pattern without notes after the current one, else a new one.
    pub(crate) fn next_empty_pattern(&mut self) {
        let tr = self.tr();
        let from = self.pattern_index(self.selected);
        let empty = self
            .song
            .patterns
            .iter()
            .skip(from + 1)
            .find(|p| {
                p.notes.is_empty()
                    && p.slides.is_empty()
                    && p.automation.is_none()
                    && p.audio_clip.is_none()
            })
            .map(|p| p.id);
        match empty {
            Some(id) => {
                self.select_pattern(id);
                let name = self.pattern().name.clone();
                self.say(
                    Tone::Quiet,
                    crate::i18n::fill(tr.status_pattern_empty_selected, &[("name", &name)]),
                );
            }
            None => self.new_pattern(),
        }
    }

    pub(crate) fn start_rename(&mut self) {
        self.renaming = Some((self.selected, self.pattern().name.clone()));
    }

    pub(crate) fn clone_pattern(&mut self) {
        let tr = self.tr();
        self.checkpoint();
        let mut p = self.pattern().clone();
        p.id = self.song.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        p.name = format!("{} copy", p.name);
        p.renumber_notes(self.song.next_note_id());
        let at = self.pattern_index(self.selected) + 1;
        let (id, name) = (p.id, p.name.clone());
        self.song.patterns.insert(at, p.into());
        self.select_pattern(id);
        self.publish();
        self.say(
            Tone::Quiet,
            crate::i18n::fill(tr.status_pattern_copy_added, &[("name", &name)]),
        );
    }

    /// Delete the selected pattern and its clips. The last pattern stays.
    pub(crate) fn delete_pattern(&mut self) {
        let tr = self.tr();
        if self.song.patterns.len() < 2 {
            self.say(Tone::Bad, tr.status_pattern_last_stays);
            return;
        }
        self.checkpoint();
        let id = self.selected;
        let at = self.pattern_index(id);
        let name = self.pattern().name.clone();
        let clips = self.song.clips.iter().filter(|c| c.pattern == id).count();
        self.song.patterns.remove(at);
        self.song.clips.retain(|c| c.pattern != id);
        self.clip = None;
        self.selected = self.song.patterns[at.min(self.song.patterns.len() - 1)].id;
        self.clear_roll_sel();
        self.publish();
        self.say(
            Tone::Quiet,
            tr.pattern_deleted_clips
                .fmt_with(tr.lang, clips, &[("name", &name)]),
        );
    }
}
