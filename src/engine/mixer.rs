use super::Engine;
use super::automation::{LiveParam, SMOOTH_TAU_SEC, override_of, smooth_alpha};
use crate::sampler::ProgramFx;
use crate::sequence::{InstrumentKind, Song};

/// Mixer tracks recorded at once (FL: armed tracks).
pub const MAX_TAPS: usize = 16;

/// Frames the analyser ring holds (a power of two).
pub const SCOPE_LEN: usize = 4096;

/// The last frames (mono, post-fader) of one mixer track, for an EQ's
/// spectrum: the UI sets `track` (`usize::MAX`: off) and reads `ring`
/// ending at `pos`. Lock-free; a torn read only blurs one frame of the view.
pub struct Scope {
    pub track: std::sync::atomic::AtomicUsize,
    pub pos: std::sync::atomic::AtomicUsize,
    pub ring: Vec<std::sync::atomic::AtomicU32>,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            track: usize::MAX.into(),
            pos: 0.into(),
            ring: (0..SCOPE_LEN).map(|_| 0.into()).collect(),
        }
    }
}

impl Scope {
    /// The newest `out.len()` frames, oldest first.
    pub fn read(&self, out: &mut [f32]) {
        use std::sync::atomic::Ordering::Relaxed;
        let end = self.pos.load(Relaxed);
        let n = out.len().min(SCOPE_LEN);
        for (i, o) in out[..n].iter_mut().enumerate() {
            *o = f32::from_bits(self.ring[(end + SCOPE_LEN - n + i) % SCOPE_LEN].load(Relaxed));
        }
    }
}

/// A recording tap: post-fader frames of mixer `track` go into `tx`. Frames
/// that do not fit (the reader fell behind) are counted in `dropped`.
pub struct Tap {
    pub track: usize,
    pub tx: rtrb::Producer<[f32; 2]>,
    pub dropped: u64,
}

/// Synth channels that can have their own effects at once.
pub(super) const MAX_SYNTH_FX: usize = 32;

/// One synth channel's own effect chain (see `Engine::run_synth_fx`).
pub(super) struct SynthFx {
    /// The channel; `None`: a free entry.
    pub(super) inst: Option<u64>,
    pub(super) buf: Vec<f32>,
    pub(super) states: Vec<Option<crate::fx::FxState>>,
}

/// Sampler channels whose program has built-in effects at once.
pub(super) const MAX_SAMPLER_FX: usize = 16;
/// How long a program's delay and reverb sends keep running after the last input.
const DELAY_TAIL_SECONDS: f64 = 4.0;
const REVERB_TAIL_SECONDS: f64 = 3.5;
/// Programs/trigger groups remembered for round robin (reserved up front).
pub(super) const MAX_TRIGGER_STATES: usize = 64;

/// One sampler channel's program effects (`ProgramFx`): its voices render
/// into `buf`, the chain runs once per block, the result joins the channel's bus.
pub(super) struct SamplerFx {
    /// The channel; `None`: a free entry.
    pub(super) inst: Option<u64>,
    pub(super) buf: Vec<f32>,
    /// Still sounding after the voices: a delay or reverb tail is due or audible.
    pub(super) ringing: bool,
    /// Frames since the effects last had input.
    pub(super) quiet: u64,
    pub(super) dsp: ProgFxDsp,
}

/// Fixed-size buffers of the program effects, sized once for the sample
/// rate (zeroed memory, so untouched pages cost nothing).
pub(super) struct ProgFxDsp {
    chorus: [Vec<f32>; 2],
    chorus_w: usize,
    chorus_phase: f32,
    delay: [Vec<f32>; 2],
    delay_w: [usize; 2],
    delay_lp: [f32; 2],
    comb: [[Vec<f32>; 4]; 2],
    comb_i: [[usize; 4]; 2],
    comb_lp: [[f32; 4]; 2],
    allpass: [[Vec<f32>; 2]; 2],
    allpass_i: [[usize; 2]; 2],
    rate: f32,
}

impl ProgFxDsp {
    const COMBS: [usize; 4] = [1116, 1188, 1277, 1356];
    const ALLPASSES: [usize; 2] = [556, 441];
    const SPREAD: usize = 23;

    pub(super) fn new(rate: f64) -> Self {
        let rate = rate.max(8000.0);
        let secs = |s: f64| (s * rate).round() as usize;
        let tuned = |n: usize| ((n as f64 * rate / 44_100.0).round() as usize).max(8);
        Self {
            chorus: [vec![0.0; secs(0.03) + 4], vec![0.0; secs(0.03) + 4]],
            chorus_w: 0,
            chorus_phase: 0.0,
            delay: [vec![0.0; secs(0.35).max(2)], vec![0.0; secs(0.26).max(2)]],
            delay_w: [0; 2],
            delay_lp: [0.0; 2],
            comb: std::array::from_fn(|ch| {
                std::array::from_fn(|i| vec![0.0; tuned(Self::COMBS[i] + ch * Self::SPREAD)])
            }),
            comb_i: [[0; 4]; 2],
            comb_lp: [[0.0; 4]; 2],
            allpass: std::array::from_fn(|ch| {
                std::array::from_fn(|i| vec![0.0; tuned(Self::ALLPASSES[i] + ch * Self::SPREAD)])
            }),
            allpass_i: [[0; 2]; 2],
            rate: rate as f32,
        }
    }

    /// Forget everything the effects remember (memset, no allocation).
    pub(super) fn clear(&mut self) {
        for v in self
            .chorus
            .iter_mut()
            .chain(self.delay.iter_mut())
            .chain(self.comb.iter_mut().flatten())
            .chain(self.allpass.iter_mut().flatten())
        {
            v.fill(0.0);
        }
        self.chorus_w = 0;
        self.chorus_phase = 0.0;
        self.delay_w = [0; 2];
        self.delay_lp = [0.0; 2];
        self.comb_i = [[0; 4]; 2];
        self.comb_lp = [[0.0; 4]; 2];
        self.allpass_i = [[0; 2]; 2];
    }

    /// Run drive, then the chorus, delay and reverb sends over interleaved stereo.
    pub(super) fn process(&mut self, fx: &ProgramFx, buf: &mut [f32]) {
        let (drive, chorus, delay, reverb) = (
            fx.drive as f32,
            fx.chorus as f32,
            fx.delay as f32,
            fx.reverb as f32,
        );
        let k = 1.0 + drive * 8.0;
        let norm = k.tanh();
        let cho_inc = 0.65 / self.rate;
        for frame in buf.as_chunks_mut::<2>().0 {
            let mut dry = [frame[0], frame[1]];
            if drive > 0.0 {
                for x in dry.iter_mut() {
                    *x += ((*x * k).tanh() / norm - *x) * drive;
                }
            }
            let mut y = dry;
            if chorus > 0.0 {
                // 8..22 ms, left and right a quarter cycle apart.
                let (sn, cs) = (std::f32::consts::TAU * self.chorus_phase).sin_cos();
                let len = self.chorus[0].len();
                for (ch, lfo) in [sn, cs].into_iter().enumerate() {
                    let buf = &mut self.chorus[ch];
                    buf[self.chorus_w] = dry[ch];
                    let d = (0.015 + 0.007 * lfo) * self.rate;
                    let pos = self.chorus_w as f32 - d;
                    let pos = if pos < 0.0 { pos + len as f32 } else { pos };
                    let i = pos as usize;
                    let f = pos - i as f32;
                    let (a, b) = (buf[i % len], buf[(i + 1) % len]);
                    y[ch] += (a + (b - a) * f) * chorus * 0.5;
                }
                self.chorus_w = (self.chorus_w + 1) % len;
                self.chorus_phase = (self.chorus_phase + cho_inc).fract();
            }
            if delay > 0.0 {
                for ch in 0..2 {
                    let w = self.delay_w[ch];
                    let buf = &mut self.delay[ch];
                    let o = buf[w];
                    self.delay_lp[ch] += (o - self.delay_lp[ch]) * 0.45;
                    buf[w] = dry[ch] + self.delay_lp[ch] * 0.42;
                    self.delay_w[ch] = (w + 1) % buf.len();
                    y[ch] += o * delay * 0.55;
                }
            }
            if reverb > 0.0 {
                let input = (dry[0] + dry[1]) * 0.5 * 0.5;
                for ch in 0..2 {
                    let mut sum = 0.0;
                    for i in 0..4 {
                        let buf = &mut self.comb[ch][i];
                        let at = self.comb_i[ch][i];
                        let o = buf[at];
                        self.comb_lp[ch][i] = o * 0.8 + self.comb_lp[ch][i] * 0.2;
                        buf[at] = input + self.comb_lp[ch][i] * 0.88;
                        self.comb_i[ch][i] = (at + 1) % buf.len();
                        sum += o;
                    }
                    let mut x = sum * 0.25;
                    for i in 0..2 {
                        let buf = &mut self.allpass[ch][i];
                        let at = self.allpass_i[ch][i];
                        let b = buf[at];
                        buf[at] = x + b * 0.5;
                        self.allpass_i[ch][i] = (at + 1) % buf.len();
                        x = b - x;
                    }
                    y[ch] += x * reverb * 0.6;
                }
            }
            frame[0] = y[0];
            frame[1] = y[1];
        }
    }
}

impl Engine {
    /// Install a slot state built off the audio thread. Returns the state it
    /// replaces so the caller can free it elsewhere.
    pub fn adopt_fx(
        &mut self,
        track: usize,
        slot: usize,
        state: crate::fx::FxState,
    ) -> Option<crate::fx::FxState> {
        let Some(slots) = self.fx.get_mut(track) else {
            return Some(state);
        };
        if slot >= slots.len() {
            if slot >= slots.capacity() {
                return Some(state);
            }
            slots.resize_with(slot + 1, || None);
        }
        reset_fx_smoothers(
            &mut self.fx_mix_state,
            &mut self.fx_mix_plugin,
            &mut self.fx_param_state,
            track * crate::sequence::FX_SLOTS + slot,
        );
        slots[slot].replace(state)
    }

    /// The analyser the UI reads (see [`Scope`]).
    pub fn scope(&self) -> std::sync::Arc<Scope> {
        self.scope.clone()
    }

    /// Dedicated post-fader Master analyser for the Deck monitor.
    pub fn master_scope(&self) -> std::sync::Arc<Scope> {
        self.master_scope.clone()
    }

    /// Push `frames` of silence into active scopes when the transport is stopped
    /// and idle, so oscilloscope / spectrum displays decay cleanly to zero
    /// instead of freezing on the last audio block.
    pub fn push_silence_scopes(&self, frames: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        let zero = 0.0_f32.to_bits();
        if self.master_scope.track.load(Relaxed) == 0 {
            let mut at = self.master_scope.pos.load(Relaxed);
            for _ in 0..frames {
                self.master_scope.ring[at].store(zero, Relaxed);
                at = (at + 1) % SCOPE_LEN;
            }
            self.master_scope.pos.store(at, Relaxed);
        }
        if self.scope.track.load(Relaxed) != usize::MAX {
            let mut at = self.scope.pos.load(Relaxed);
            for _ in 0..frames {
                self.scope.ring[at].store(zero, Relaxed);
                at = (at + 1) % SCOPE_LEN;
            }
            self.scope.pos.store(at, Relaxed);
        }
    }

    /// Start recording a mixer track. Gives the tap back when all are in use.
    pub fn add_tap(&mut self, tap: Tap) -> Result<(), Tap> {
        if self.taps.len() >= MAX_TAPS {
            return Err(tap);
        }
        self.taps.push(tap);
        Ok(())
    }

    /// Stop recording: hand back one tap (call until `None`).
    pub fn take_tap(&mut self) -> Option<Tap> {
        self.taps.pop()
    }

    /// Post-fader peak of each mixer track over the last block (0 = Master).
    /// Frames the output lags the timeline after latency compensation (the
    /// slowest instrument plus the slowest insert chain and Master's own).
    pub fn latency(&self) -> usize {
        self.src_latency + self.fx_latency_max + self.fx_latency.first().copied().unwrap_or(0)
    }

    /// Gain reduction in dB of each built-in effect slot in the last block,
    /// at `track * FX_SLOTS + slot` (0 for effects that do not reduce).
    pub fn reductions(&self) -> &[f32] {
        &self.reduction
    }

    pub fn peaks(&self) -> &[f32] {
        &self.peaks
    }

    /// Grow (never shrink) the per-track buffers; shrinking would free memory
    /// on the audio thread.
    pub(super) fn grow_buses(&mut self, tracks: usize, frames: usize) {
        if self.buses.len() < tracks {
            let rate = self.rate as f32;
            self.buses.resize_with(tracks, Vec::new);
            self.fx
                .resize_with(tracks, || Vec::with_capacity(crate::sequence::FX_SLOTS));
            self.eq.resize_with(tracks, || {
                Some(crate::fx::FxState::new(crate::fx::FxKind::Eq, rate))
            });
            self.gain_state.resize(tracks, None);
            self.fx_mix_state
                .resize(tracks * crate::sequence::FX_SLOTS, None);
            self.fx_mix_plugin
                .resize(tracks * crate::sequence::FX_SLOTS, None);
            self.fx_param_state
                .resize_with(tracks * crate::sequence::FX_SLOTS, || {
                    Some((crate::fx::FxKind::Eq, Vec::with_capacity(64)))
                });
            self.peaks.resize(tracks, 0.0);
            self.mix_order
                .reserve(tracks.saturating_sub(self.mix_order.capacity()));
            self.mix_done.resize(tracks, false);
            self.mix_feeds.resize(tracks, 0);
            self.bus_pdc.resize_with(tracks, Default::default);
            self.track_pdc.resize_with(tracks, Default::default);
            self.fx_latency.resize(tracks, 0);
            self.reduction
                .resize(tracks * crate::sequence::FX_SLOTS, 0.0);
        }
        for b in &mut self.buses {
            if b.len() < frames * 2 {
                b.resize(frames * 2, 0.0);
            }
        }
        if self.scratch.len() < frames * 2 {
            self.scratch.resize(frames * 2, 0.0);
        }
    }

    /// Size and clear the per-track buffers for a block.
    pub(super) fn prepare_buses(&mut self, tracks: usize, frames: usize) {
        self.grow_buses(tracks, frames);
        for b in &mut self.buses[..tracks] {
            b[..frames * 2].fill(0.0);
        }
        for c in self.synth_fx.iter_mut().filter(|c| c.inst.is_some()) {
            if c.buf.len() < frames * 2 {
                // Once per larger block (like the buses).
                c.buf.resize(frames * 2, 0.0);
            }
            c.buf[..frames * 2].fill(0.0);
        }
        // Tracks past the song's mixer read as silent.
        for p in &mut self.peaks[tracks..] {
            *p = 0.0;
        }
    }

    /// Synth channels' own effect chains, then each into its channel's bus.
    /// Runs every block while the entry lives, so delay and reverb tails ring on.
    pub(super) fn run_synth_fx(&mut self, song: &Song, frames: usize) {
        let n = frames * 2;
        let (rate, tempo) = (self.rate as f32, song.tempo as f32);
        for c in &mut self.synth_fx {
            let Some(id) = c.inst else { continue };
            let Some(inst) = song.instrument(id) else {
                c.inst = None;
                continue;
            };
            let InstrumentKind::Synth { patch } = &inst.kind else {
                c.inst = None;
                continue;
            };
            if c.buf.len() < n {
                continue;
            }
            let buf = &mut c.buf[..n];
            for (k, slot) in patch.fx.iter().enumerate() {
                if k >= c.states.capacity() {
                    break;
                }
                if c.states.len() <= k {
                    // Within the capacity reserved at start: no allocation.
                    c.states.resize_with(k + 1, || None);
                }
                if !slot.enabled {
                    continue;
                }
                if c.states[k].as_ref().is_none_or(|st| st.kind() != slot.kind) {
                    // Offline renders build here; live, the UI thread sends it first (`adopt_synth_fx`).
                    c.states[k] = Some(crate::fx::FxState::new(slot.kind, rate));
                }
                let st = c.states[k].as_mut().expect("built");
                let fx_idx = crate::synth::FX_KINDS
                    .iter()
                    .position(|fk| *fk == slot.kind)
                    .map(|i| i as u8);
                let has_ov = fx_idx.is_some_and(|fi| {
                    let is_fx = |t: crate::automation::Target| {
                        matches!(
                            t,
                            crate::automation::Target::SynthFxParam { inst: ci, fx, .. }
                                if ci == id && fx == fi
                        )
                    };
                    self.auto.iter().any(|a| is_fx(a.target))
                        || self.live_params.iter().any(|l| is_fx(l.target))
                });
                let params: &[f32] = if has_ov && let Some(fi) = fx_idx {
                    self.auto_params.clear();
                    for &p in slot.params.iter().take(self.auto_params.capacity()) {
                        self.auto_params.push(p);
                    }
                    for l in &self.live_params {
                        if let crate::automation::Target::SynthFxParam {
                            inst: ci,
                            fx,
                            param,
                        } = l.target
                            && ci == id
                            && fx == fi
                            && let Some(p) = self.auto_params.get_mut(param as usize)
                        {
                            *p = l.value;
                        }
                    }
                    for a in &self.auto {
                        if let crate::automation::Target::SynthFxParam {
                            inst: ci,
                            fx,
                            param,
                        } = a.target
                            && ci == id
                            && fx == fi
                            && let Some(p) = self.auto_params.get_mut(param as usize)
                        {
                            *p = a.value;
                        }
                    }
                    &self.auto_params
                } else {
                    &slot.params
                };
                if slot.mix >= 1.0 {
                    st.process(params, buf, rate, tempo);
                } else {
                    let dry = &mut self.scratch[..n];
                    dry.copy_from_slice(buf);
                    st.process(params, buf, rate, tempo);
                    for (w, d) in buf.iter_mut().zip(dry.iter()) {
                        *w = *d + (*w - *d) * slot.mix;
                    }
                }
            }
            let bus = (inst.mixer as usize).min(self.buses.len() - 1);
            for (d, s) in self.buses[bus][..n].iter_mut().zip(buf.iter()) {
                *d += *s;
            }
        }
    }

    /// Give every sampler channel whose program has effects an entry, and
    /// size and clear the buffers of the entries in use. Nothing to do (and
    /// nothing touched) while no program uses effects.
    pub(super) fn prepare_sampler_fx(&mut self, song: &Song, frames: usize) {
        for i in &song.instruments {
            let Some(p) = i.sampler_preset() else {
                continue;
            };
            if !p.program.fx.active() || self.sampler_fx.iter().any(|c| c.inst == Some(i.id)) {
                continue;
            }
            if let Some(c) = self.sampler_fx.iter_mut().find(|c| c.inst.is_none()) {
                c.inst = Some(i.id);
            }
        }
        let n = frames * 2;
        for c in self.sampler_fx.iter_mut().filter(|c| c.inst.is_some()) {
            if c.buf.len() < n {
                // Once per larger block (like the buses); `reserve` does it up front.
                c.buf.resize(n, 0.0);
            }
            c.buf[..n].fill(0.0);
        }
    }

    /// Program effects of each sampler channel, then into its channel's bus.
    /// Runs while voices sound or the tail rings.
    pub(super) fn run_sampler_fx(&mut self, song: &Song, frames: usize) {
        let n = frames * 2;
        for c in &mut self.sampler_fx {
            let Some(id) = c.inst else { continue };
            let inst = song.instrument(id);
            let Some(fx) = inst
                .and_then(|i| i.sampler_preset())
                .map(|p| &p.program.fx)
                .filter(|fx| fx.active())
            else {
                // Effects turned off, or the channel changed: free the entry.
                c.inst = None;
                c.ringing = false;
                c.quiet = 0;
                c.dsp.clear();
                continue;
            };
            if c.buf.len() < n {
                continue;
            }
            let buf = &mut c.buf[..n];
            let heard = buf.iter().any(|s| *s != 0.0);
            if !heard && !c.ringing {
                continue;
            }
            c.dsp.process(fx, buf);
            c.quiet = if heard { 0 } else { c.quiet + frames as u64 };
            // Echoes and reverb keep coming for a while after the last input
            // (silent gaps included); then it rings until the output is inaudible.
            let tail = [
                (fx.delay > 0.0, DELAY_TAIL_SECONDS),
                (fx.reverb > 0.0, REVERB_TAIL_SECONDS),
                (fx.chorus > 0.0, 0.05),
            ]
            .iter()
            .filter(|t| t.0)
            .fold(0.0, |a: f64, t| a.max(t.1));
            c.ringing = (c.quiet as f64) < tail * self.rate || buf.iter().any(|s| s.abs() > 1e-5);
            if !c.ringing {
                c.dsp.clear();
            }
            let bus = (inst.map_or(0, |i| i.mixer as usize)).min(self.buses.len() - 1);
            for (d, s) in self.buses[bus][..n].iter_mut().zip(buf.iter()) {
                *d += *s;
            }
        }
    }

    /// A synth channel's effect state built on the UI thread. Gives back the
    /// state it replaces (or the new one when no room is left).
    pub fn adopt_synth_fx(
        &mut self,
        inst: u64,
        slot: usize,
        state: crate::fx::FxState,
    ) -> Option<crate::fx::FxState> {
        let n = match self.synth_fx.iter().position(|c| c.inst == Some(inst)) {
            Some(n) => n,
            None => {
                let Some(n) = self.synth_fx.iter().position(|c| c.inst.is_none()) else {
                    return Some(state);
                };
                self.synth_fx[n].inst = Some(inst);
                self.synth_fx[n].states.clear();
                n
            }
        };
        let c = &mut self.synth_fx[n];
        if slot >= c.states.capacity() {
            return Some(state);
        }
        if c.states.len() <= slot {
            c.states.resize_with(slot + 1, || None);
        }
        c.states[slot].replace(state)
    }

    /// Inserts in order (each feeds Master and later inserts), then Master into `out`.
    pub(super) fn mix(&mut self, song: &Song, frames: usize, out: &mut [f32]) {
        let n = frames * 2;
        let rate = self.rate as f32;
        let tempo = song.tempo as f32;
        let count = self.buses.len().min(song.mixer.len().max(1));
        self.reduction.fill(0.0);
        // Each insert's hosted-effect latency (PDC), and the slowest chain.
        self.fx_latency_max = 0;
        for t in 0..count {
            let mut sum = 0;
            for slot in song.mixer[t].fx.iter().filter(|s| s.enabled) {
                if let Some(pref) = &slot.plugin
                    && let Some(pl) = self.plugins.iter().find(|p| p.id == pref.id)
                {
                    sum += pl.proc.lock().map(|p| p.latency(frames)).unwrap_or(0);
                }
            }
            self.fx_latency[t] = sum.min(crate::plugin::MAX_PDC - 1);
            if t > 0 {
                self.fx_latency_max = self.fx_latency_max.max(self.fx_latency[t]);
            }
        }
        // Inserts in routing order: each after every insert that sends to it
        // (ties in index order, so forward-only songs mix exactly as before),
        // Master last. `validate` rejects loops; a loop left anyway falls back
        // to index order for the rest.
        self.mix_order.clear();
        let done = &mut self.mix_done[..count];
        let feeds = &mut self.mix_feeds[..count];
        done.fill(false);
        feeds.fill(0);
        // A sidechain key (FL) must be mixed before the insert listening to it.
        let key_of = |c: usize, f: &crate::fx::FxSlot| {
            f.sidechain
                .map(|k| k as usize)
                .filter(|&k| k > 0 && k < count && k != c)
        };
        let mut keyed = false;
        for (c, m) in song.mixer[..count].iter().enumerate().skip(1) {
            for send in &m.sends {
                if let Some(f) = feeds.get_mut(send.to as usize) {
                    *f += 1;
                }
            }
            for _ in m.fx.iter().filter_map(|f| key_of(c, f)) {
                feeds[c] += 1;
                keyed = true;
            }
        }
        for _ in 1..count {
            let ready = (1..count).find(|&c| !done[c] && feeds[c] == 0);
            let pick = ready
                .or_else(|| (1..count).find(|&c| !done[c]))
                .unwrap_or(1);
            done[pick] = true;
            for send in &song.mixer[pick].sends {
                if let Some(f) = feeds.get_mut(send.to as usize) {
                    *f = f.saturating_sub(1);
                }
            }
            if keyed {
                for c in 1..count {
                    for _ in song.mixer[c]
                        .fx
                        .iter()
                        .filter(|f| key_of(c, f) == Some(pick))
                    {
                        feeds[c] = feeds[c].saturating_sub(1);
                    }
                }
            }
            self.mix_order.push(pick);
        }
        self.mix_order.push(0);
        for oi in 0..self.mix_order.len() {
            let t = self.mix_order[oi];
            let Some(track) = song.mixer.get(t) else {
                continue;
            };
            let bus = &mut self.buses[t][..n];
            if track.muted {
                bus.fill(0.0);
                self.peaks[t] = 0.0;
                // A muted armed track records silence: the take keeps its timing.
                for tap in self.taps.iter_mut().filter(|tap| tap.track == t) {
                    for _ in 0..frames {
                        if tap.tx.push([0.0; 2]).is_err() {
                            tap.dropped += 1;
                        }
                    }
                }
                continue;
            }
            // Effect chain.
            let slots = &mut self.fx[t];
            if slots.len() < track.fx.len() {
                // Within the reserved capacity on the live engine: no allocation.
                slots.resize_with(track.fx.len(), || None);
            }
            for (k, slot) in track.fx.iter().enumerate() {
                let si = t * crate::sequence::FX_SLOTS + k;
                let enabled = override_of(
                    &self.auto,
                    &self.live_params,
                    crate::automation::Target::FxEnabled {
                        track: t as u16,
                        slot: k as u8,
                    },
                )
                .map_or(slot.enabled, |v| v >= 0.5);
                if !enabled {
                    // A bypassed slot forgets its smoothers: re-enabling snaps.
                    reset_fx_smoothers(
                        &mut self.fx_mix_state,
                        &mut self.fx_mix_plugin,
                        &mut self.fx_param_state,
                        si,
                    );
                    continue;
                }
                let mix_target = override_of(
                    &self.auto,
                    &self.live_params,
                    crate::automation::Target::FxMix {
                        track: t as u16,
                        slot: k as u8,
                    },
                )
                .unwrap_or(slot.mix);
                // A fresh slot starts at its mix, not gliding to it.
                let mut mix = self
                    .fx_mix_state
                    .get(si)
                    .copied()
                    .flatten()
                    .unwrap_or(mix_target);
                // This insert's signal, and the sidechain key's (mixed earlier).
                let (bus, key) = bus_and_key(
                    &mut self.buses,
                    t,
                    slot.sidechain
                        .map(|k| k as usize)
                        .filter(|&k| k > 0 && k < count),
                    n,
                );
                if let Some(pref) = &slot.plugin {
                    // Hosted effect: the instance runs in place, with the slot mix.
                    if self.fx_mix_plugin.get(si).copied().flatten() != Some(pref.id) {
                        // A different plugin in the slot: start the smoothers fresh.
                        reset_fx_smoothers(
                            &mut self.fx_mix_state,
                            &mut self.fx_mix_plugin,
                            &mut self.fx_param_state,
                            si,
                        );
                        if let Some(p) = self.fx_mix_plugin.get_mut(si) {
                            *p = Some(pref.id);
                        }
                        mix = mix_target;
                    }
                    let Some(pl) = self.plugins.iter_mut().find(|p| p.id == pref.id) else {
                        continue;
                    };
                    let blending = mix < 1.0 || mix != mix_target;
                    let dry = &mut self.scratch[..n];
                    if blending {
                        dry.copy_from_slice(bus);
                    }
                    let mut lag = 0;
                    if let Ok(mut proc) = pl.proc.lock() {
                        lag = proc.latency(frames);
                        match key {
                            Some(key) => {
                                proc.process_keyed(&pl.events, bus, key, &self.plugin_transport)
                            }
                            None => proc.process(&pl.events, bus, &self.plugin_transport),
                        }
                    }
                    pl.events.clear();
                    if blending {
                        // The dry signal waits for the wet one (no comb filter).
                        pl.pdc.run(dry, lag);
                        if mix != mix_target {
                            // f64 travel (an f32 curve stalls short of the
                            // snap threshold), once per frame for both sides.
                            let (mut cur, to) = (mix as f64, mix_target as f64);
                            let alpha = smooth_alpha(rate as f64);
                            for (w, d) in bus
                                .as_chunks_mut::<2>()
                                .0
                                .iter_mut()
                                .zip(dry.chunks_exact(2))
                            {
                                cur += (to - cur) * alpha;
                                if (to - cur).abs() < 1e-6 {
                                    cur = to;
                                }
                                let m = cur as f32;
                                w[0] = d[0] + (w[0] - d[0]) * m;
                                w[1] = d[1] + (w[1] - d[1]) * m;
                            }
                            mix = cur as f32;
                        } else {
                            for (w, d) in bus.iter_mut().zip(dry.iter()) {
                                *w = *d + (*w - *d) * mix;
                            }
                        }
                    }
                    if let Some(m) = self.fx_mix_state.get_mut(si) {
                        *m = Some(mix);
                    }
                    continue;
                }
                if self.fx_mix_plugin.get(si).copied().flatten().is_some() {
                    // The slot was a hosted plugin: start the smoothers fresh.
                    reset_fx_smoothers(
                        &mut self.fx_mix_state,
                        &mut self.fx_mix_plugin,
                        &mut self.fx_param_state,
                        si,
                    );
                    mix = mix_target;
                }
                if slots[k].as_ref().is_none_or(|s| s.kind() != slot.kind) {
                    // Offline renders build here; the live engine gets states
                    // built on the UI thread (`adopt_fx`) before the song arrives.
                    slots[k] = Some(crate::fx::FxState::for_slot(slot, rate));
                    reset_fx_smoothers(
                        &mut self.fx_mix_state,
                        &mut self.fx_mix_plugin,
                        &mut self.fx_param_state,
                        si,
                    );
                    mix = mix_target;
                }
                let st = slots[k].as_mut().expect("built");
                // Overridden parameters: a copy with the live values in it, then
                // the envelope values on top (automation wins).
                let mut params: &[f32] = &slot.params;
                let is_slot = |target: crate::automation::Target| matches!(target, crate::automation::Target::FxParam { track: at, slot: s, .. } if at as usize == t && s as usize == k);
                let automated = self.auto.iter().any(|sample| is_slot(sample.target))
                    || self.live_params.iter().any(|sample| is_slot(sample.target));
                if automated {
                    self.auto_params.clear();
                    self.auto_params
                        .extend(slot.params.iter().take(self.auto_params.capacity()));
                    let live = self.live_params.iter().map(|p| (p.target, p.value));
                    let auto = self.auto.iter().map(|p| (p.target, p.value));
                    for (target, value) in live.chain(auto) {
                        if let crate::automation::Target::FxParam {
                            track: at,
                            slot: s,
                            param,
                        } = target
                            && at as usize == t
                            && s as usize == k
                            && let Some(p) = self.auto_params.get_mut(param as usize)
                        {
                            *p = value;
                        }
                    }
                    params = &self.auto_params;
                }
                // Continuous parameters glide ~5 ms toward the target, once per
                // block; discrete ones (Steps, fixed ranges) snap. While nothing
                // is automated and the state matches the slot, `slot.params`
                // passes straight through.
                if let Some(Some((kind, vals))) = self.fx_param_state.get_mut(si) {
                    if *kind != slot.kind || (!vals.is_empty() && vals.len() != slot.params.len()) {
                        vals.clear();
                        *kind = slot.kind;
                    }
                    if automated || (!vals.is_empty() && vals.as_slice() != slot.params) {
                        if vals.is_empty() {
                            // First smoothed block: start at the target, no lag.
                            vals.extend_from_slice(params);
                        } else {
                            let alpha_block =
                                1.0 - (-(frames as f32) / (SMOOTH_TAU_SEC as f32 * rate)).exp();
                            let specs = slot.kind.params();
                            for (i, cur) in vals.iter_mut().enumerate() {
                                let Some(&target) = params.get(i) else { break };
                                match specs.get(i) {
                                    Some(spec)
                                        if spec.unit != crate::fx::Unit::Steps
                                            && spec.max > spec.min =>
                                    {
                                        *cur += (target - *cur) * alpha_block;
                                        if (target - *cur).abs()
                                            <= 1e-5 * (spec.max - spec.min).max(1.0)
                                        {
                                            *cur = target;
                                        }
                                    }
                                    _ => *cur = target,
                                }
                            }
                            params = vals.as_slice();
                        }
                    }
                }
                let dry = &mut self.scratch[..n];
                let blending = mix < 1.0 || mix != mix_target;
                if blending {
                    dry.copy_from_slice(bus);
                }
                match key {
                    Some(key) => st.process_keyed(params, bus, key, rate, tempo),
                    None => st.process(params, bus, rate, tempo),
                }
                if blending {
                    if mix != mix_target {
                        // f64 travel (an f32 curve stalls short of the snap
                        // threshold), once per frame for both sides.
                        let (mut cur, to) = (mix as f64, mix_target as f64);
                        let alpha = smooth_alpha(rate as f64);
                        for (w, d) in bus
                            .as_chunks_mut::<2>()
                            .0
                            .iter_mut()
                            .zip(dry.chunks_exact(2))
                        {
                            cur += (to - cur) * alpha;
                            if (to - cur).abs() < 1e-6 {
                                cur = to;
                            }
                            let m = cur as f32;
                            w[0] = d[0] + (w[0] - d[0]) * m;
                            w[1] = d[1] + (w[1] - d[1]) * m;
                        }
                        mix = cur as f32;
                    } else {
                        for (w, d) in bus.iter_mut().zip(dry.iter()) {
                            *w = *d + (*w - *d) * mix;
                        }
                    }
                }
                if let Some(m) = self.fx_mix_state.get_mut(si) {
                    *m = Some(mix);
                }
                if let Some(g) = self.reduction.get_mut(t * crate::sequence::FX_SLOTS + k) {
                    *g = st.reduction();
                }
            }
            let bus = &mut self.buses[t][..n];
            // PDC: inserts with faster effect chains wait for the slowest
            // (Master is shared by all, so it needs none).
            if t > 0 {
                let d = self.fx_latency_max.saturating_sub(self.fx_latency[t]);
                self.track_pdc[t].run(bus, d);
            }
            // Built-in EQ, skipped while flat.
            let eq_gains = [0u8, 1, 2].map(|band| {
                override_of(
                    &self.auto,
                    &self.live_params,
                    crate::automation::Target::MixerEq {
                        track: t as u16,
                        band,
                    },
                )
                .unwrap_or(track.eq[band as usize])
            });
            if eq_gains != [0.0; 3] {
                let st = self.eq[t]
                    .get_or_insert_with(|| crate::fx::FxState::new(crate::fx::FxKind::Eq, rate));
                let eq_params = [
                    crate::sequence::EQ_FREQS[0],
                    eq_gains[0],
                    crate::sequence::EQ_FREQS[1],
                    eq_gains[1],
                    0.8,
                    crate::sequence::EQ_FREQS[2],
                    eq_gains[2],
                ];
                st.process(&eq_params, bus, rate, tempo);
            }
            // Stereo separation (FL: the SEP knob), skipped at 0.
            let sep = override_of(
                &self.auto,
                &self.live_params,
                crate::automation::Target::MixerSep { track: t as u16 },
            )
            .unwrap_or(track.sep);
            if sep != 0.0 {
                let width = 1.0 + sep;
                for f in bus.as_chunks_mut::<2>().0 {
                    let (m, s) = ((f[0] + f[1]) * 0.5, (f[0] - f[1]) * 0.5 * width);
                    f[0] = m + s;
                    f[1] = m - s;
                }
            }
            // Fader and pan, smoothed per sample (~5 ms); skipped at unity.
            let target = mixer_gains(&self.auto, &self.live_params, t, track);
            // A fresh engine starts at the fader, not at unity.
            let start = self.gain_state[t].unwrap_or(target);
            let mut end = start;
            if start != [1.0; 2] || target != [1.0; 2] {
                if start == target {
                    for f in bus.as_chunks_mut::<2>().0 {
                        f[0] *= start[0];
                        f[1] *= start[1];
                    }
                } else {
                    // f64 travel: an f32 curve stalls a few ulps short of the
                    // target and never reaches the snap threshold.
                    let mut cur = [start[0] as f64, start[1] as f64];
                    let to = [target[0] as f64, target[1] as f64];
                    let alpha = smooth_alpha(self.rate);
                    for f in bus.as_chunks_mut::<2>().0 {
                        cur[0] += (to[0] - cur[0]) * alpha;
                        cur[1] += (to[1] - cur[1]) * alpha;
                        if (to[0] - cur[0]).abs() < 1e-6 {
                            cur[0] = to[0];
                        }
                        if (to[1] - cur[1]).abs() < 1e-6 {
                            cur[1] = to[1];
                        }
                        f[0] *= cur[0] as f32;
                        f[1] *= cur[1] as f32;
                    }
                    end = [cur[0] as f32, cur[1] as f32];
                }
            }
            self.gain_state[t] = Some(end);
            self.peaks[t] = bus.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            if self.scope.track.load(std::sync::atomic::Ordering::Relaxed) == t {
                use std::sync::atomic::Ordering::Relaxed;
                let mut at = self.scope.pos.load(Relaxed);
                for f in bus.as_chunks::<2>().0 {
                    self.scope.ring[at].store(((f[0] + f[1]) * 0.5).to_bits(), Relaxed);
                    at = (at + 1) % SCOPE_LEN;
                }
                self.scope.pos.store(at, Relaxed);
            }
            if t == 0
                && self
                    .master_scope
                    .track
                    .load(std::sync::atomic::Ordering::Relaxed)
                    == 0
            {
                use std::sync::atomic::Ordering::Relaxed;
                let mut at = self.master_scope.pos.load(Relaxed);
                for f in bus.as_chunks::<2>().0 {
                    self.master_scope.ring[at].store(((f[0] + f[1]) * 0.5).to_bits(), Relaxed);
                    at = (at + 1) % SCOPE_LEN;
                }
                self.master_scope.pos.store(at, Relaxed);
            }
            for tap in self.taps.iter_mut().filter(|tap| tap.track == t) {
                for f in bus.as_chunks::<2>().0 {
                    if tap.tx.push([f[0], f[1]]).is_err() {
                        tap.dropped += 1;
                    }
                }
            }
            if t == 0 {
                break;
            }
            // Route: post-fader into Master and sends.
            let (lo, hi) = self.buses.split_at_mut(t);
            let src = &hi[0][..n];
            if track.to_master {
                for (d, s) in lo[0][..n].iter_mut().zip(src) {
                    *d += *s;
                }
            }
            for send in &track.sends {
                let to = send.to as usize;
                let level = override_of(
                    &self.auto,
                    &self.live_params,
                    crate::automation::Target::SendLevel {
                        track: t as u16,
                        to: send.to,
                    },
                )
                .unwrap_or(send.level);
                if to > t && to < count {
                    let (a, b) = hi.split_at_mut(to - t);
                    for (d, s) in b[0][..n].iter_mut().zip(&a[0][..n]) {
                        *d += *s * level;
                    }
                } else if to > 0 && to < t {
                    // A send back to an earlier insert (it mixes after this one).
                    for (d, s) in lo[to][..n].iter_mut().zip(&hi[0][..n]) {
                        *d += *s * level;
                    }
                }
            }
        }
        out[..n].copy_from_slice(&self.buses[0][..n]);
    }

    /// Track whether mixer or synth effects still have ringing tails so
    /// `process_live` keeps draining them while the transport is stopped.
    pub(super) fn update_fx_tail(
        &mut self,
        song: &Song,
        frames: usize,
        had_sources: bool,
        out: &[f32],
    ) {
        let mut tail = 0.0f64;
        for track in &song.mixer {
            for slot in track.fx.iter().filter(|s| s.enabled) {
                tail = tail.max(slot.kind.tail_seconds());
            }
        }
        for c in self.synth_fx.iter().filter(|c| c.inst.is_some()) {
            if let Some(InstrumentKind::Synth { patch }) =
                c.inst.and_then(|id| song.instrument(id)).map(|i| &i.kind)
            {
                for slot in patch.fx.iter().filter(|s| s.enabled) {
                    tail = tail.max(slot.kind.tail_seconds());
                }
            }
        }
        if tail <= 0.0 {
            self.fx_ringing = false;
            self.fx_quiet = 0;
            return;
        }
        let audible = out.iter().any(|s| s.abs() > 1e-5) || self.peaks.iter().any(|&p| p > 1e-5);
        if had_sources || audible {
            self.fx_quiet = 0;
            self.fx_ringing = true;
        } else {
            self.fx_quiet = self.fx_quiet.saturating_add(frames as u64);
            self.fx_ringing = (self.fx_quiet as f64) < tail * self.rate;
        }
    }
}

/// Insert `t`'s buffer to process, and insert `key`'s to listen to (not `t` itself).
pub(super) fn bus_and_key(
    buses: &mut [Vec<f32>],
    t: usize,
    key: Option<usize>,
    n: usize,
) -> (&mut [f32], Option<&[f32]>) {
    match key {
        Some(k) if k < t => {
            let (lo, hi) = buses.split_at_mut(t);
            (&mut hi[0][..n], Some(&lo[k][..n]))
        }
        Some(k) if k > t && k < buses.len() => {
            let (lo, hi) = buses.split_at_mut(k);
            (&mut lo[t][..n], Some(&hi[0][..n]))
        }
        _ => (&mut buses[t][..n], None),
    }
}

/// Forget one slot's smoothers (bypassed, or a different effect in it): the
/// next block starts at the slot's own values. The parameter vectors stay
/// allocated; only their contents clear.
pub(super) fn reset_fx_smoothers(
    mix: &mut [Option<f32>],
    plugin: &mut [Option<u64>],
    params: &mut [Option<(crate::fx::FxKind, Vec<f32>)>],
    si: usize,
) {
    if let Some(m) = mix.get_mut(si) {
        *m = None;
    }
    if let Some(p) = plugin.get_mut(si) {
        *p = None;
    }
    if let Some(Some((_, vals))) = params.get_mut(si) {
        vals.clear();
    }
}

/// A channel's left/right gains with automated volume or pan, if either is automated.
pub(super) fn channel_gains(
    auto: &[crate::automation::ValueAt],
    live: &[LiveParam],
    inst: &crate::sequence::Instrument,
) -> Option<[f64; 2]> {
    use crate::automation::Target;
    let vol = override_of(auto, live, Target::ChannelVolume { inst: inst.id });
    let pan = override_of(auto, live, Target::ChannelPan { inst: inst.id });
    if vol.is_none() && pan.is_none() {
        return None;
    }
    let (v, p) = (
        vol.unwrap_or(inst.volume) as f64,
        pan.unwrap_or(inst.pan) as f64,
    );
    Some([v * (1.0 - p.max(0.0)), v * (1.0 + p.min(0.0))])
}

/// A mixer track's fader and pan gains, automation applied.
pub(super) fn mixer_gains(
    auto: &[crate::automation::ValueAt],
    live: &[LiveParam],
    t: usize,
    track: &crate::sequence::MixerTrack,
) -> [f32; 2] {
    use crate::automation::Target;
    if auto.is_empty() && live.is_empty() {
        return track.gains();
    }
    let v =
        override_of(auto, live, Target::MixerVolume { track: t as u16 }).unwrap_or(track.volume);
    let p = override_of(auto, live, Target::MixerPan { track: t as u16 }).unwrap_or(track.pan);
    [v * (1.0 - p.max(0.0)), v * (1.0 + p.min(0.0))]
}
