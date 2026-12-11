//! Transport: playback position, tempo, looping, play/stop/seek.

use super::*;

impl App {
    pub(crate) fn is_playing(&self) -> bool {
        self.audio
            .as_ref()
            .is_some_and(|a| a.playing.load(Ordering::Relaxed))
    }

    pub(crate) fn position_frames(&self) -> u64 {
        self.audio
            .as_ref()
            .map(|a| a.position.load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    pub(crate) fn frames_per_step(&self) -> f64 {
        keyframexl::sequence::seconds_per_step(self.song.tempo) * self.rate() as f64
    }

    /// Step since the loop start, for the playhead and the LCD. The audio
    /// position itself runs monotonically (MIDI takes outgrow one loop), so
    /// the display wraps it by the current loop length.
    pub(crate) fn position_step(&self) -> usize {
        (self.frame_tick_at(self.loop_pos()) / keyframexl::sequence::STEP).max(0) as usize
    }

    /// The transport's loop as frames: the song's time selection in Song
    /// mode when there is one, else the whole pattern or song.
    pub(crate) fn loop_bounds(&self) -> (u64, u64) {
        let table = self.tempo_table();
        keyframexl::sequence::loop_bounds(
            &self.song,
            table.as_ref(),
            self.selected,
            self.song_mode,
            self.rate(),
        )
    }

    /// The audio position folded into the loop, as the engine plays it.
    pub(crate) fn loop_pos(&self) -> u64 {
        keyframexl::sequence::wrap_frame(self.position_frames(), self.loop_bounds())
    }

    /// The song's tempo map as frames, when it plays in Song mode with one.
    pub(crate) fn tempo_table(&self) -> Option<keyframexl::tempo::TempoTable> {
        if !self.song_mode {
            return None;
        }
        keyframexl::tempo::effective_tempo_map(&self.song)
            .map(|m| keyframexl::tempo::TempoTable::build(&m, self.song.tempo, self.rate()))
    }

    /// Frames since the start → tick, through the tempo map when there is one.
    pub(crate) fn frame_tick_at(&self, frame: u64) -> keyframexl::sequence::Tick {
        match self.tempo_table() {
            Some(t) => t.tick_at_frame(frame),
            None => {
                (frame as f64 / self.frames_per_step() * keyframexl::sequence::STEP as f64)
                    as keyframexl::sequence::Tick
            }
        }
    }

    /// Tick → frames since the start, through the tempo map when there is one.
    pub(crate) fn tick_frame_at(&self, t: keyframexl::sequence::Tick) -> u64 {
        match self.tempo_table() {
            Some(table) => table.frames_at(t) as u64,
            None => (keyframexl::sequence::steps(t) * self.frames_per_step()) as u64,
        }
    }

    /// The playhead as a song tick (Song mode, wrapped by the song length).
    pub(crate) fn playhead_tick(&self) -> keyframexl::sequence::Tick {
        self.frame_tick_at(self.loop_pos())
    }

    /// The tempo the transport edits: the song's, or with a tempo map the
    /// event in force at the playhead (FL: the tempo knob edits that event).
    pub(crate) fn edited_tempo(&self) -> f64 {
        if self.tempo_table().is_none() {
            return self.song.tempo;
        }
        let at = self.playhead_tick();
        let m = &self.song.tempo_map.points;
        m.iter()
            .rposition(|p| p.tick <= at)
            .map(|i| m[i].bpm)
            .unwrap_or(self.song.tempo)
    }

    /// Write the transport's tempo (see `edited_tempo`). Inside a ramp, the
    /// ramp splits: a step point at the playhead takes the new value.
    pub(crate) fn set_edited_tempo(&mut self, bpm: f64) {
        if self.tempo_table().is_none() {
            self.song.tempo = bpm;
            return;
        }
        let at = self.playhead_tick();
        self.set_tempo_at(at, bpm);
    }

    pub(super) fn set_tempo_at(&mut self, at: keyframexl::sequence::Tick, bpm: f64) {
        let m = &mut self.song.tempo_map.points;
        match m.iter().rposition(|p| p.tick <= at) {
            Some(i) if m[i].tick == at || m[i].shape == keyframexl::tempo::TempoShape::Step => {
                m[i].bpm = bpm
            }
            Some(i) => m.insert(
                i + 1,
                keyframexl::tempo::TempoPoint {
                    tick: at,
                    bpm,
                    shape: keyframexl::tempo::TempoShape::Step,
                },
            ),
            None => self.song.tempo = bpm,
        }
        if m.first().is_some_and(|p| p.tick == 0) {
            self.song.tempo = m[0].bpm;
        }
    }

    /// Tempo at the playhead (the map's when it has one).
    pub(crate) fn tempo_now(&self) -> f64 {
        match self.tempo_table() {
            Some(t) => t.bpm_at(t.tick_at_frame(self.loop_pos())),
            None => self.song.tempo,
        }
    }

    /// Current step inside the selected pattern while playing.
    pub(crate) fn playing_step(&self) -> Option<usize> {
        let n = self.pattern().step_count().max(1);
        self.is_playing().then(|| self.position_step() % n)
    }

    /// Move the playhead to tick `t` of the loop (pattern or song).
    pub(crate) fn seek_tick(&mut self, t: keyframexl::sequence::Tick) {
        let tr = self.tr();
        let frames = self.tick_frame_at(t);
        if let Some(a) = &self.audio {
            a.position.store(frames, Ordering::Relaxed);
        }
        let at = if self.song_mode {
            playlist::song_bar_pos(&self.song.meters, t)
        } else {
            roll::bar_pos(t)
        };
        self.say(
            Tone::Quiet,
            crate::i18n::fill(tr.status_playhead_at, &[("pos", &at)]),
        );
    }

    pub(crate) fn play_pause(&mut self) {
        let tr = self.tr();
        let (start, end) = self.loop_bounds();
        let at = self.loop_pos();
        let g = self.settings.general.clone();
        let bar = self.count_in_frames();
        let Some(a) = &self.audio else { return };
        let on = !a.playing.load(Ordering::Relaxed);
        // Play again while counting in or waiting: cancel, stay stopped.
        if self.waiting_input || a.count_in.load(Ordering::Relaxed) > 0 {
            a.count_in.store(0, Ordering::Relaxed);
            self.waiting_input = false;
            self.say(Tone::Quiet, tr.status_start_cancelled);
            return;
        }
        // With a time selection, play starts inside it (FL).
        if on && !(start..end).contains(&at) {
            a.position.store(start, Ordering::Relaxed);
        }
        if on && self.rec.on && g.wait_input {
            self.waiting_input = true;
            self.say(Tone::Wait, tr.status_waiting_input);
            return;
        }
        if on && g.count_in && (g.count_in_always || self.rec.on) {
            a.count_in_len.store(bar, Ordering::Relaxed);
            a.count_in.store(bar, Ordering::Relaxed);
            self.say(
                Tone::Wait,
                if self.rec.on {
                    tr.status_count_in_rec
                } else {
                    tr.status_count_in_play
                },
            );
            return;
        }
        a.playing.store(on, Ordering::Relaxed);
    }

    /// Frames in the bar the count-in clicks (the first bar's meter, the song tempo).
    pub(crate) fn count_in_frames(&self) -> u64 {
        let (_, _, blen, _, _) = keyframexl::tempo::bar_at(&self.song.meters, 0);
        let per_tick = 60.0 / self.song.tempo.clamp(10.0, 999.0)
            * self
                .audio
                .as_ref()
                .map_or(self.settings.audio.rate, |a| a.running.rate) as f64
            / keyframexl::sequence::PPQ as f64;
        (blen as f64 * per_tick).round().max(1.0) as u64
    }

    /// The first note while waiting for input starts the transport.
    pub(crate) fn input_arrived(&mut self) {
        if !self.waiting_input {
            return;
        }
        let tr = self.tr();
        self.waiting_input = false;
        if let Some(a) = &self.audio {
            a.playing.store(true, Ordering::Relaxed);
        }
        self.say(Tone::Quiet, tr.status_rec_from_first_note);
    }

    /// Where Stop rewinds to: the loop's start (bar 1, or the time
    /// selection), or in Song mode the start marker when it lies inside the loop.
    pub(crate) fn stop_position(&self) -> u64 {
        let (start, end) = self.loop_bounds();
        if self.song_mode
            && let Some(t) = self.song.play_start
        {
            let at = self.tick_frame_at(t);
            if (start..end).contains(&at) {
                return at;
            }
        }
        start
    }

    pub(crate) fn stop(&mut self) {
        let start = self.stop_position();
        self.waiting_input = false;
        if let Some(a) = &self.audio {
            a.count_in.store(0, Ordering::Relaxed);
            a.playing.store(false, Ordering::Relaxed);
            a.position.store(start, Ordering::Relaxed);
        }
    }

    pub(crate) fn set_song_mode(&mut self, on: bool) {
        if self.song_mode == on {
            return;
        }
        self.song_mode = on;
        if let Some(a) = &self.audio {
            a.song_mode.store(on, Ordering::Relaxed);
            a.position.store(0, Ordering::Relaxed);
        }
    }

    /// Make `id` the leading channel: rack selection indicator, MIDI input
    /// target, and default channel when opening the Piano Roll (F7).
    pub(crate) fn set_lead_channel(&mut self, id: u64) {
        if self.song.instrument(id).is_some() {
            self.instrument = id;
            self.rack_sel = vec![id];
        }
    }

    pub(crate) fn open_roll(&mut self, instrument: u64) {
        self.set_lead_channel(instrument);
        self.win(Cmd::Show(Tab::Roll { instrument }));
    }

    pub(crate) fn focus_kind(&self) -> Option<Kind> {
        self.focus.as_ref().map(Tab::kind)
    }
}
