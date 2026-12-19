use super::Engine;
use super::automation::{MAX_LIVE_PARAMS, MAX_TAIL_SECONDS, override_of};
use crate::sequence::{
    BAR, InstrumentKind, Note, Pattern, Song, Tick, loop_bounds, loop_frames, seconds_per_step,
    steps, swing_offset, wrap_frame,
};

#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub(crate) at: u64,
    pub(crate) tick: Tick,
    pub(crate) pattern: usize,
    pub(crate) note: usize,
    /// Frames of a vocal phrase that fall before the song's start.
    pub(crate) skip: usize,
    /// Tie-break key matching the original `(clip, note, rep)` scan order.
    pub(crate) clip: u32,
    pub(crate) rep: i64,
}

impl Engine {
    /// Anything that may sound while stopped: voices, or plugins (tails, held notes).
    /// The tempo map in frames for the block just processed (Song mode with a map).
    /// Where the last `process` block started in the loop, and the frame
    /// inside it where the loop restarted with the position it restarted at.
    pub fn block_timeline(&self) -> (u64, Option<(usize, u64)>) {
        (self.block_at, self.block_wrap)
    }

    pub fn tempo_table(&self) -> Option<&crate::tempo::TempoTable> {
        self.tempo.as_ref()
    }

    pub fn busy(&self) -> bool {
        !self.voices.is_empty()
            || !self.phrases.is_empty()
            || !self.plugins.is_empty()
            || self.sampler_fx.iter().any(|c| c.ringing)
            || self.fx_ringing
    }

    /// Size every mixer buffer up front (live use): after this, blocks of up
    /// to `frames` and mixers of up to `tracks` never allocate in `process`.
    pub fn reserve(&mut self, tracks: usize, frames: usize) {
        self.reserved = true;
        self.grow_buses(tracks, frames);
        self.live_params.reserve(MAX_LIVE_PARAMS);
        // Warm arc_swap's thread-local debt slot so the first audio block
        // does not allocate it lazily inside `collect_hits`.
        let _ = self.vocal.load();
        for c in &mut self.synth_fx {
            if c.buf.len() < frames * 2 {
                c.buf.resize(frames * 2, 0.0);
            }
        }
        for c in &mut self.sampler_fx {
            if c.buf.len() < frames * 2 {
                c.buf.resize(frames * 2, 0.0);
            }
        }
    }

    /// Silence everything now (transport stopped).
    pub fn stop(&mut self) {
        self.voices.clear();
        self.phrases.clear();
        self.last_key.clear();
        // Round robin starts over, program effect tails are cut.
        self.trigger_state.clear();
        for c in &mut self.sampler_fx {
            if c.inst.take().is_some() || c.ringing {
                c.dsp.clear();
            }
            c.ringing = false;
            c.quiet = 0;
        }
        // Sequenced plugin notes end now; live (held) ones keep sounding.
        for pl in &mut self.plugins {
            let mut i = 0;
            while i < pl.notes.len() {
                if pl.notes[i].2 != u64::MAX {
                    let pitch = pl.notes[i].1;
                    pl.notes.swap_remove(i);
                    pl.push(crate::plugin::PluginEvent::NoteOff { at: 0, pitch });
                } else {
                    i += 1;
                }
            }
            pl.stop_fl_pitch();
        }
    }

    /// Panic (FL: Ctrl+H "hush"): silence everything now, on the audio
    /// thread. Like [`Self::stop`], but also ends held live plugin notes
    /// (`u64::MAX`), sends every plugin the MIDI reset controllers
    /// (sustain off, all sound off, all notes off, pitch centred), and
    /// forgets every mixer/synth effect tail and latency delay line, so
    /// the next block is silent. No allocation: every buffer here was
    /// sized up front and is only cleared.
    pub fn panic(&mut self) {
        self.stop();
        self.hits.clear();
        self.fx_ringing = false;
        self.fx_quiet = 0;
        for pl in &mut self.plugins {
            while let Some((_, pitch, _)) = pl.notes.pop() {
                pl.push(crate::plugin::PluginEvent::NoteOff { at: 0, pitch });
            }
            for e in crate::plugin::reset_events() {
                pl.push(e);
            }
            pl.level = 0.0;
            pl.gain_state = None;
            pl.pdc.clear();
            for p in &mut pl.pdc_extra {
                p.clear();
            }
        }
        for slots in &mut self.fx {
            for st in slots.iter_mut().flatten() {
                st.reset();
            }
        }
        for st in self.eq.iter_mut().flatten() {
            st.reset();
        }
        for c in &mut self.synth_fx {
            c.buf.fill(0.0);
            for st in c.states.iter_mut().flatten() {
                st.reset();
            }
        }
        for c in &mut self.sampler_fx {
            c.buf.fill(0.0);
        }
        for b in &mut self.bus_pdc {
            b.clear();
        }
        for t in &mut self.track_pdc {
            t.clear();
        }
        for b in &mut self.buses {
            b.fill(0.0);
        }
        for m in &mut self.fx_mix_state {
            *m = None;
        }
        for p in &mut self.fx_mix_plugin {
            *p = None;
        }
        for st in self.fx_param_state.iter_mut().flatten() {
            st.1.clear();
        }
        for g in &mut self.gain_state {
            *g = None;
        }
        for c in &mut self.ctl {
            c.bend = [0.0; 16];
            c.pressure = [0.0; 16];
            c.slide = [0.0; 16];
            c.any_bend = 0.0;
            c.any_pressure = 0.0;
            c.any_slide = 0.0;
            c.wheel = 0.0;
        }
        self.peaks.fill(0.0);
        self.reduction.fill(0.0);
        self.plugin_transport.playing = false;
    }

    pub fn active_voices(&self) -> usize {
        self.voices.len()
            + self.phrases.len()
            + self.sampler_fx.iter().filter(|c| c.ringing).count()
    }

    /// What each channel (by its index in `song.instruments`, up to
    /// `out.len()`) sounds like now: 2 = a note is playing, 1 = only its
    /// tail rings on (release, a one-shot past its note, a plugin's decay),
    /// 0 = silent. No allocation.
    pub fn channel_activity(&self, song: &Song, out: &mut [u8]) {
        let n = song.instruments.len().min(out.len());
        out[..n].fill(0);
        let index = |id: u64| song.instruments[..n].iter().position(|i| i.id == id);
        for v in &self.voices {
            if let Some(i) = index(v.inst) {
                let s = if v.t < v.key_until && v.kill.is_none() {
                    2
                } else {
                    1
                };
                out[i] = out[i].max(s);
            }
        }
        for pv in &self.phrases {
            if let Some(i) = index(pv.inst) {
                out[i] = out[i].max(if pv.fade.is_some() { 1 } else { 2 });
            }
        }
        for pl in &self.plugins {
            if let Some(i) = song.instruments[..n]
                .iter()
                .position(|x| x.plugin().is_some_and(|p| p.id == pl.id))
            {
                let s = if !pl.notes.is_empty() {
                    2
                } else if pl.level > 1e-4 {
                    1
                } else {
                    0
                };
                out[i] = out[i].max(s);
            }
        }
    }

    /// Loop bounds in frames for `(song, pattern, song_mode)` using the engine's
    /// cached tempo table (allocation-free when the tempo map is unchanged).
    pub fn loop_bounds_for(&mut self, song: &Song, pattern: u64, song_mode: bool) -> (u64, u64) {
        self.sync_tempo(song, song_mode);
        loop_bounds(
            song,
            self.tempo.as_ref(),
            pattern,
            song_mode,
            self.rate as u32,
        )
    }

    /// Render interleaved stereo into `out` starting at loop position `start`.
    /// Returns the position after the block. With `looping`, the timeline wraps.
    pub fn process(
        &mut self,
        song: &Song,
        pattern: u64,
        song_mode: bool,
        start: u64,
        out: &mut [f32],
        looping: bool,
    ) -> u64 {
        self.process_inner(song, None, pattern, song_mode, start, out, looping)
    }

    /// Offline: [`Self::process`] with `input` (interleaved, as long as
    /// `out`) added to Master before its chain runs. A multi-core export
    /// renders the other tracks elsewhere and runs Master here once.
    pub fn process_master_input(
        &mut self,
        song: &Song,
        pattern: u64,
        song_mode: bool,
        start: u64,
        input: &[f32],
        out: &mut [f32],
    ) -> u64 {
        self.master_input.clear();
        self.master_input.extend_from_slice(input);
        let pos = self.process_inner(song, None, pattern, song_mode, start, out, false);
        self.master_input.clear();
        pos
    }

    /// Like [`Self::process`], using a [`crate::hit_index::HitIndex`] built off
    /// the audio thread so snapshot swaps never allocate, sort, or free on RT.
    #[allow(clippy::too_many_arguments)]
    pub fn process_with_index(
        &mut self,
        song: &Song,
        index: &crate::hit_index::HitIndex,
        pattern: u64,
        song_mode: bool,
        start: u64,
        out: &mut [f32],
        looping: bool,
    ) -> u64 {
        self.process_inner(song, Some(index), pattern, song_mode, start, out, looping)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn process_inner(
        &mut self,
        song: &Song,
        index: Option<&crate::hit_index::HitIndex>,
        pattern: u64,
        song_mode: bool,
        start: u64,
        out: &mut [f32],
        looping: bool,
    ) -> u64 {
        crate::denormal::flush_to_zero();
        out.fill(0.0);
        let frames = out.len() / 2;
        self.prepare_buses(song.mixer.len().max(1), frames);
        self.prepare_sampler_fx(song, frames);
        self.sync_tempo(song, song_mode);
        let length = match &self.tempo {
            Some(t) => t.frames_at(song.end_bar_tick()) as u64,
            None => loop_frames(song, pattern, song_mode, self.rate as u32),
        }
        .max(1);
        // The loop wraps to its start: 0, or the song's time selection.
        let bounds = if looping {
            loop_bounds(
                song,
                self.tempo.as_ref(),
                pattern,
                song_mode,
                self.rate as u32,
            )
        } else {
            (0, u64::MAX)
        };
        let active_pat = if song_mode { 0 } else { pattern };
        let transport_key = if song_mode {
            song.tempo.to_bits()
        } else {
            length
        };
        let transport = (song_mode, active_pat, transport_key);
        if transport != self.transport {
            // Mode, pattern, or tempo changed: let ringing voices fade, not click.
            // In Song mode, editing clips at the end of the playlist changes
            // `length` without interrupting currently playing patterns.
            for v in &mut self.voices {
                v.kill_now();
            }
            for pv in &mut self.phrases {
                pv.fade.get_or_insert((256, 256));
            }
            self.transport = transport;
        }
        let mut pos = if looping {
            wrap_frame(start, bounds)
        } else {
            start
        };
        self.block_at = pos;
        self.block_wrap = None;
        // Automation clips play in Song mode (FL), read once per block.
        let mut bpm = override_of(
            &self.auto,
            &self.live_params,
            crate::automation::Target::Tempo,
        )
        .map(|v| v as f64)
        .unwrap_or(song.tempo);
        if song_mode {
            let at = self.song_tick(song, pos);
            crate::automation::values_at(song, at, &mut self.auto);
            if let Some(t) = &self.tempo {
                bpm = t.bpm_at(at);
                self.sps_block = seconds_per_step(bpm);
            } else if let Some(v) = override_of(
                &self.auto,
                &self.live_params,
                crate::automation::Target::Tempo,
            ) {
                bpm = v as f64;
            }
        } else {
            self.auto.clear();
        }
        let block_clock = self.clock;
        self.plugin_transport = crate::plugin::Transport {
            rate: self.rate as u32,
            tempo: bpm,
            playing: true,
            frame: pos,
        };
        let mut had_sources = !self.voices.is_empty() || !self.phrases.is_empty();
        let mut done = 0;
        while done < frames {
            let span = if looping {
                ((bounds.1 - pos) as usize).min(frames - done)
            } else {
                frames - done
            };
            self.segment(song, index, pattern, song_mode, pos, done, span);
            had_sources |=
                !self.hits.is_empty() || !self.voices.is_empty() || !self.phrases.is_empty();
            done += span;
            pos += span as u64;
            if looping && pos >= bounds.1 {
                pos = bounds.0;
                if done < frames {
                    self.block_wrap = Some((done, pos));
                }
            }
        }
        self.cursor = 0;
        self.run_synth_fx(song, frames);
        self.run_sampler_fx(song, frames);
        self.run_plugins(song, frames, block_clock);
        if !self.master_input.is_empty() {
            for (d, s) in self.buses[0][..frames * 2]
                .iter_mut()
                .zip(&self.master_input)
            {
                *d += *s;
            }
        }
        self.mix(song, frames, out);
        self.update_fx_tail(song, frames, had_sources, out);
        if self.clip_output {
            for s in out.iter_mut() {
                *s = s.clamp(-1.0, 1.0);
            }
        }
        pos
    }

    /// Render `frames` frames of the timeline from `from` into the buses at block offset `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn segment(
        &mut self,
        song: &Song,
        index: Option<&crate::hit_index::HitIndex>,
        pattern: u64,
        song_mode: bool,
        from: u64,
        at: usize,
        frames: usize,
    ) {
        let to = from + frames as u64;
        self.collect_hits(song, index, pattern, song_mode, from, to);
        let mut cursor = from;
        let mut written = 0;
        for i in 0..self.hits.len() {
            let hit = self.hits[i];
            let n = (hit.at - cursor) as usize;
            self.render_voices(song, at + written, n);
            self.render_phrases(song, at + written, n);
            written += n;
            cursor = hit.at;
            let clock = (self.clock + written as u64) as f64 / self.rate;
            self.cursor = at + written;
            self.hit_clock = self.clock + written as u64;
            self.trigger(song, clock, hit);
        }
        self.render_voices(song, at + written, frames - written);
        self.render_phrases(song, at + written, frames - written);
        self.render_audio_clips(song, pattern, song_mode, from, at, frames);
        self.clock += frames as u64;
    }

    pub(super) fn sps(song: &Song) -> f64 {
        seconds_per_step(song.tempo)
    }

    /// Seconds per step now: the map's tempo at the playhead, else the song's.
    pub(super) fn sps_now(&self, song: &Song) -> f64 {
        if self.tempo.is_some() {
            self.sps_block
        } else {
            Self::sps(song)
        }
    }

    /// Keep the tempo table in step with the song's map + Tempo automation clips (song mode only).
    pub(super) fn sync_tempo(&mut self, song: &Song, song_mode: bool) {
        if !song_mode || !crate::tempo::has_tempo_automation(song) {
            self.tempo = None;
            return;
        }
        let sig = crate::tempo::tempo_signature(song);
        if self.tempo.is_none() || self.tempo_key != sig {
            self.tempo_key = sig;
            self.tempo = crate::tempo::effective_tempo_map(song)
                .map(|m| crate::tempo::TempoTable::build(&m, song.tempo, self.rate as u32));
        }
    }

    pub(super) fn swing_now(&self, song: &Song) -> f64 {
        override_of(
            &self.auto,
            &self.live_params,
            crate::automation::Target::Swing,
        )
        .map(|v| v as f64)
        .unwrap_or(song.swing)
        .clamp(0.0, 0.6)
    }

    /// Frames from the song start to playlist tick `t`. Whole bars count in
    /// truncated bar frames, as format 1 did, so old songs keep their timing.
    pub(super) fn clip_frame(&self, song: &Song, t: Tick) -> u64 {
        crate::hit_index::clip_frame(song, self.tempo.as_ref(), self.rate, t)
    }

    /// Playlist tick at song frame `f` (the inverse of `clip_frame`).
    pub(super) fn song_tick(&self, song: &Song, f: u64) -> Tick {
        if let Some(table) = &self.tempo {
            return table.tick_at_frame(f);
        }
        let bar = ((16.0 * Self::sps(song) * self.rate) as u64).max(1);
        let rest = (f % bar) as f64 / (Self::sps(song) * self.rate) * crate::sequence::STEP as f64;
        (f / bar) as Tick * BAR + rest as Tick
    }

    pub(super) fn collect_hits(
        &mut self,
        song: &Song,
        index: Option<&crate::hit_index::HitIndex>,
        pattern: u64,
        song_mode: bool,
        from: u64,
        to: u64,
    ) {
        self.vocal_song_mode = song_mode;
        let vocal = self.vocal.load();
        // Effective swing: automation/live overrides win over `song.swing`,
        // exactly as the old linear scan read it via `swing_now`.
        let swing = self.swing_now(song);
        if let Some(idx) = index {
            idx.collect_hits(
                song,
                self.tempo.as_ref(),
                self.rate,
                swing,
                &vocal,
                pattern,
                song_mode,
                from,
                to,
                &mut self.hits,
            );
        } else if self.reserved {
            crate::hit_index::collect_hits_unindexed(
                song,
                self.tempo.as_ref(),
                self.rate,
                swing,
                &vocal,
                pattern,
                song_mode,
                from,
                to,
                &mut self.hits,
            );
        } else {
            self.hit_index.sync(song);
            self.hit_index.collect_hits(
                song,
                self.tempo.as_ref(),
                self.rate,
                swing,
                &vocal,
                pattern,
                song_mode,
                from,
                to,
                &mut self.hits,
            );
        }
    }
}

/// The first slide that starts inside this note on its instrument and group,
/// as (start s, duration s, semitones) relative to the note.
pub(super) fn note_slide(p: &Pattern, n: &Note, sps: f64, swing: f64) -> Option<(f64, f64, f64)> {
    let s = p
        .slides
        .iter()
        .filter(|s| {
            s.instrument == n.instrument
                && s.group == n.group
                && s.start >= n.start
                && s.start < n.end()
        })
        .min_by_key(|s| s.start)?;
    let highest = p
        .notes
        .iter()
        .filter(|v| {
            v.instrument == s.instrument
                && v.group == s.group
                && v.start <= s.start
                && v.end() > s.start
        })
        .map(|v| v.pitch)
        .max()
        .unwrap_or(n.pitch);
    Some((
        steps(s.start - n.start) * sps + swing_offset(s.start, sps, swing)
            - swing_offset(n.start, sps, swing),
        steps(s.length) * sps,
        s.target as f64 - highest as f64,
    ))
}

/// Offline render: one pass of the pattern (or the playlist), then the tail
/// until every voice has finished.
pub fn render(song: &Song, pattern: u64, song_mode: bool, rate: u32) -> Vec<[f32; 2]> {
    // Stretched zones play what an export would: made now if stale.
    let fresh;
    let song = if crate::sampler::stale_stretches(song).is_empty() {
        song
    } else {
        let mut s = song.clone();
        crate::sampler::refresh_stretch(&mut s);
        fresh = s;
        &fresh
    };
    let mut engine = Engine::new(rate);
    if song
        .instruments
        .iter()
        .any(|i| matches!(i.kind, InstrumentKind::Vocal { .. }))
    {
        // Singing is rendered ahead; an export waits for it.
        engine.vocal.store(std::sync::Arc::new(
            crate::vocal::host::render_all(song, rate).0,
        ));
    }
    let length = loop_frames(song, pattern, song_mode, rate);
    let cap = length + (MAX_TAIL_SECONDS * rate as f64) as u64;
    let block = 512u64;
    let mut out: Vec<f32> = Vec::with_capacity(length as usize * 2);
    let mut buf = vec![0.0f32; block as usize * 2];
    let mut pos = 0u64;
    while pos < length || (engine.active_voices() > 0 && pos < cap) {
        let n = if pos < length {
            (length - pos).min(block)
        } else {
            block
        };
        let slice = &mut buf[..n as usize * 2];
        engine.process(song, pattern, song_mode, pos, slice, false);
        out.extend_from_slice(slice);
        pos += n;
    }
    out.as_chunks::<2>()
        .0
        .iter()
        .map(|c| [c[0], c[1]])
        .collect()
}
