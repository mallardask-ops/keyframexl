use super::Engine;
use super::automation::smooth_alpha;
use super::mixer::channel_gains;
use super::process::{Hit, note_slide};
use crate::sampler::{
    FilterKind, FilterRouting, GlideMode, LoopMode, ModSource, ModTarget, PlayMode, Program,
    SamplePreset, TriggerMode, Zone,
};
use crate::sequence::{InstrumentKind, Note, Pattern, Song, Tick, drum, steps};

pub(super) const MAX_VOICES: usize = 128;
/// Fade used when a voice is stolen or cut by its group.
const KILL_SECONDS: f64 = 0.005;

/// Topology-preserving state-variable filter (Simper/Cytomic). Stable under
/// fast cutoff modulation, which a sampler's envelopes and LFOs need.
#[derive(Clone, Copy, Default)]
pub(super) struct Svf {
    ic1: f64,
    ic2: f64,
}
impl Svf {
    /// Returns (low, band, high).
    pub(super) fn tick(&mut self, x: f64, g: f64, k: f64) -> (f64, f64, f64) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1, x - k * v1 - v2)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source {
    Drum {
        row: usize,
    },
    Synth,
    /// A sampler channel without a preset plays a sine so notes stay audible.
    Tone,
    Zone {
        zone: usize,
    },
    /// A Forge channel's rendered sound, played as a one-shot.
    Forge,
}

#[derive(Clone, Copy)]
pub(super) struct Voice {
    pub(super) inst: u64,
    pub(super) note: u64,
    pub(super) source: Source,
    pub(super) key: u8,
    pub(super) vel: u8,
    pub(super) group: u8,
    pub(super) cut_group: u8,
    /// Seconds since the voice started.
    pub(super) t: f64,
    /// Seconds the key is held; infinite for one-shots.
    pub(super) gate: f64,
    /// Seconds the note itself lasts (a one-shot sample rings past it): what
    /// the channel rack lights as "playing"; after it, the tail.
    pub(super) key_until: f64,
    /// Sample position (zones) or oscillator phase in cycles (tone).
    pub(super) pos: f64,
    pub(super) phases: [f64; 7],
    pub(super) phases_b: [f64; 7],
    /// Spectral oscillator: phase (cycles), partial amplitudes, how many,
    /// and frames until they are worked out again.
    pub(super) phase_c: f64,
    pub(super) spec: [f64; crate::synth::MAX_PARTIALS],
    pub(super) spec_n: usize,
    pub(super) spec_wait: u32,
    /// MIDI channel 0..15 of a live note (MPE: its own controllers).
    pub(super) ch: u8,
    /// Synth caches, refilled only when their inputs change (most frames
    /// they do not): unison pitch ratios of oscillators A and B, the note's
    /// frequency, the warp exponents, and the filter coefficient.
    pub(super) tide: TideCache,
    /// Live pitch bend in semitones: where it heads, and where it is now
    /// (smoothed per frame so the wheel never steps).
    pub(super) bend_to: f64,
    pub(super) bend_now: f64,
    /// Live mod wheel, pressure and slide (CC74), 0..1.
    pub(super) wheel: f64,
    pub(super) pressure: f64,
    pub(super) cc74: f64,
    pub(super) noise_state: u32,
    pub(super) dir: f64,
    /// Note slide: (start s, duration s, semitones).
    pub(super) slide: Option<(f64, f64, f64)>,
    /// Portamento: semitones still to travel and over how long, starting at `glide_t0`.
    pub(super) glide_from: f64,
    pub(super) glide_time: f64,
    pub(super) glide_t0: f64,
    /// Per filter, per channel.
    pub(super) filter: [[Svf; 2]; 2],
    /// Song time (s) when the voice started, for free-running LFOs.
    pub(super) clock: f64,
    /// Per-note random value in -1..1 (matrix source "Random").
    pub(super) rnd: f64,
    /// Note pan -1..1 and fine pitch in semitones.
    pub(super) pan: f64,
    pub(super) fine: f64,
    /// Fade-out start time when stolen or cut.
    pub(super) kill: Option<f64>,
    pub(super) done: bool,
    /// Last pitch (semitones) and its playback ratio: `powf` only when the
    /// pitch moves (slides, glides, LFO). Same input, same result: renders
    /// stay bit-identical.
    pub(super) ratio_cache: (f64, f64),
    /// Per filter: last (cutoff mod, emphasis mod) and its (g, k).
    pub(super) coeff_cache: [(f64, f64, (f64, f64)); 2],
    /// Channel volume/pan gains reached at the last rendered frame
    /// (smoothing); `None` starts at the next block's target.
    pub(super) gain_state: Option<[f64; 2]>,
    /// Per-voice effects (`VoiceFx`): ring-mod carrier phase, decimator
    /// countdown and held frame, phaser LFO phase and its 4 allpass states
    /// per channel. Untouched while the effects are off.
    pub(super) rm_phase: f64,
    pub(super) dec_acc: f64,
    pub(super) dec_hold: [f64; 2],
    pub(super) ph_phase: f64,
    pub(super) ph_ap: [[f64; 4]; 2],
}

impl Voice {
    pub(super) fn new(inst: u64, note: u64, source: Source, key: u8, vel: u8, gate: f64) -> Self {
        Self {
            inst,
            note,
            source,
            key,
            vel,
            group: 0,
            cut_group: 0,
            t: 0.0,
            gate,
            key_until: gate,
            pos: 0.0,
            phases: [0.0; 7],
            phases_b: [0.0; 7],
            phase_c: 0.0,
            spec: [0.0; crate::synth::MAX_PARTIALS],
            spec_n: 0,
            spec_wait: 0,
            ch: 0,
            tide: TideCache::default(),
            bend_to: 0.0,
            bend_now: 0.0,
            wheel: 0.0,
            pressure: 0.0,
            cc74: 0.0,
            noise_state: (note as u32)
                .wrapping_mul(747796405)
                .wrapping_add(2891336453),
            dir: 1.0,
            slide: None,
            glide_from: 0.0,
            glide_time: 0.0,
            glide_t0: 0.0,
            filter: [[Svf::default(); 2]; 2],
            clock: 0.0,
            rnd: 0.0,
            pan: 0.0,
            fine: 0.0,
            kill: None,
            done: false,
            ratio_cache: (f64::NAN, 0.0),
            coeff_cache: [(f64::NAN, f64::NAN, (0.0, 0.0)); 2],
            gain_state: None,
            rm_phase: 0.0,
            dec_acc: 0.0,
            dec_hold: [0.0; 2],
            ph_phase: 0.0,
            ph_ap: [[0.0; 4]; 2],
        }
    }

    pub(super) fn held(&self) -> bool {
        self.kill.is_none() && self.t < self.gate
    }

    pub(super) fn kill_now(&mut self) {
        if self.kill.is_none() {
            self.kill = Some(self.t);
        }
    }

    pub(super) fn kill_gain(&mut self) -> f64 {
        match self.kill {
            Some(k) => {
                let g = 1.0 - (self.t - k) / KILL_SECONDS;
                if g <= 0.0 {
                    self.done = true;
                }
                g.max(0.0)
            }
            None => 1.0,
        }
    }

    /// Semitone offset from slides and portamento at the current time.
    pub(super) fn bend(&self) -> f64 {
        let mut s = 0.0;
        if let Some((start, dur, delta)) = self.slide {
            let x = ((self.t - start) / dur.max(1e-9)).clamp(0.0, 1.0);
            s += delta * x;
        }
        if self.glide_from != 0.0 {
            let x = if self.glide_time > 0.0 {
                ((self.t - self.glide_t0) / self.glide_time).clamp(0.0, 1.0)
            } else {
                1.0
            };
            s += self.glide_from * (1.0 - x);
        }
        s
    }

    pub(super) fn render_drum(&mut self, row: usize, dt: f64) -> [f64; 2] {
        // Pitched like a sample (FL): C5 (60) plays as recorded, an octave
        // up runs twice as fast. Exactly 1.0 at 60 keeps old renders identical.
        let ratio = if self.key == 60 {
            1.0
        } else {
            2f64.powf((self.key as f64 - 60.0) / 12.0)
        };
        let ts = self.t * ratio;
        if ts >= 0.25 {
            self.done = true;
            return [0.0; 2];
        }
        let v = drum(row, ts) * self.vel as f64 / 100.0 * self.kill_gain();
        self.t += dt;
        if self.pan != 0.0 {
            [v * (1.0 - self.pan.max(0.0)), v * (1.0 + self.pan.min(0.0))]
        } else {
            [v, v]
        }
    }

    /// Matrix source values for this voice, in `SynthPatch::source_index` order.
    pub(super) fn mod_sources(
        &self,
        p: &crate::synth::SynthPatch,
        tempo: f64,
    ) -> [f64; crate::synth::MOD_SOURCES] {
        let seed = self.rnd.to_bits() ^ self.note.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let m = |i: usize| p.macros[i].value;
        [
            p.lfos[0].at(self.t, self.clock, tempo, seed),
            p.lfos[1].at(self.t, self.clock, tempo, seed ^ 0xA5A5),
            p.filter_env.value(self.t, self.gate),
            self.vel as f64 / 127.0,
            m(0),
            m(1),
            m(2),
            m(3),
            self.wheel,
            self.pressure,
            self.cc74,
        ]
    }

    pub(super) fn render_synth(
        &mut self,
        p: &crate::synth::SynthPatch,
        bank: &crate::synth::TableBank,
        rate: f64,
    ) -> [f64; 2] {
        use crate::synth::{Filter, Warp};
        if self.t >= self.gate + p.amp_env.release {
            self.done = true;
            return [0.0; 2];
        }
        if self.bend_now != self.bend_to {
            // About 3 ms to follow the wheel.
            let k = (-1.0 / (0.003 * rate)).exp();
            self.bend_now = self.bend_to + (self.bend_now - self.bend_to) * k;
            if (self.bend_now - self.bend_to).abs() < 1e-6 {
                self.bend_now = self.bend_to;
            }
        }
        let semis = self.key as f64 + self.bend() + self.bend_now + self.fine - 69.0;
        if semis.to_bits() != self.tide.hz_key.to_bits() {
            self.tide.hz_key = semis;
            self.tide.hz = 440.0 * 2f64.powf(semis / 12.0);
        }
        let hz = self.tide.hz;
        let sub = (self.pos * std::f64::consts::TAU).sin();
        let mut out = [0.0; 2];
        let count = p.unison as usize;
        // Unison pitch ratios (A and B): only when detune or tuning moves.
        let key = [
            p.detune,
            p.coarse,
            p.fine,
            p.osc_b.coarse,
            p.osc_b.fine,
            count as f64,
        ];
        if key
            .iter()
            .zip(&self.tide.uni_key)
            .any(|(a, b)| a.to_bits() != b.to_bits())
        {
            self.tide.uni_key = key;
            self.tide.levels_hz = f64::NAN;
            for i in 0..count {
                let side = if count == 1 {
                    0.0
                } else {
                    i as f64 * 2.0 / (count - 1) as f64 - 1.0
                };
                self.tide.uni_a[i] =
                    2f64.powf((side * p.detune + p.coarse + p.fine / 100.0) / 12.0);
                self.tide.uni_b[i] =
                    2f64.powf((side * p.detune + p.osc_b.coarse + p.osc_b.fine / 100.0) / 12.0);
            }
        }
        // Bend warp exponents, per oscillator.
        for (k, w) in [p.warp_amount, p.osc_b.warp_amount].into_iter().enumerate() {
            if w.to_bits() != self.tide.warp_key[k].to_bits() {
                self.tide.warp_key[k] = w;
                self.tide.warp_exp[k] = 2f64.powf(w * 2.0);
            }
        }
        let [exp_a, exp_b] = self.tide.warp_exp;
        // Mip levels follow the pitch: refreshed when it or the ratios move.
        if hz.to_bits() != self.tide.levels_hz.to_bits() {
            self.tide.levels_hz = hz;
            for i in 0..count {
                self.tide.lvl_a[i] = crate::synth::TableBank::level(hz * self.tide.uni_a[i], rate);
                self.tide.lvl_b[i] = crate::synth::TableBank::level(hz * self.tide.uni_b[i], rate);
            }
        }
        for i in 0..count {
            let side = if count == 1 {
                0.0
            } else {
                i as f64 * 2.0 / (count - 1) as f64 - 1.0
            };
            let freq = hz * self.tide.uni_a[i];
            let phase = self.phases[i];
            let warped = match p.warp {
                Warp::Bend => {
                    if exp_a == 1.0 {
                        phase
                    } else {
                        phase.powf(exp_a)
                    }
                }
                Warp::Sync => (phase * (1.0 + p.warp_amount.abs() * 3.0)).fract(),
                Warp::PwmMirror => {
                    let split = (0.5 + p.warp_amount * 0.45).clamp(0.05, 0.95);
                    let mirrored = if phase < split {
                        phase / split
                    } else {
                        (1.0 - phase) / (1.0 - split)
                    };
                    phase * (1.0 - p.warp_amount.abs()) + mirrored * p.warp_amount.abs()
                }
                Warp::FmSub => phase + sub * p.warp_amount * 0.25,
            };
            let mut s =
                bank.sample_at(p.table, p.position, warped, self.tide.lvl_a[i]) / count as f64;
            if p.level != 1.0 {
                s *= p.level;
            }
            if p.osc_b.level != 0.0 {
                let b = &p.osc_b;
                let freq_b = hz * self.tide.uni_b[i];
                let phase_b = self.phases_b[i];
                let warped_b = match b.warp {
                    Warp::Bend => {
                        if exp_b == 1.0 {
                            phase_b
                        } else {
                            phase_b.powf(exp_b)
                        }
                    }
                    Warp::Sync => (phase_b * (1.0 + b.warp_amount.abs() * 3.0)).fract(),
                    Warp::PwmMirror => {
                        let split = (0.5 + b.warp_amount * 0.45).clamp(0.05, 0.95);
                        let mirrored = if phase_b < split {
                            phase_b / split
                        } else {
                            (1.0 - phase_b) / (1.0 - split)
                        };
                        phase_b * (1.0 - b.warp_amount.abs()) + mirrored * b.warp_amount.abs()
                    }
                    Warp::FmSub => phase_b + sub * b.warp_amount * 0.25,
                };
                s += bank.sample_at(b.table, b.position, warped_b, self.tide.lvl_b[i]) * b.level
                    / count as f64;
                self.phases_b[i] = (phase_b + freq_b / rate).fract();
            }
            let pan = side * p.spread;
            out[0] += s * (1.0 - pan.max(0.0));
            out[1] += s * (1.0 + pan.min(0.0));
            self.phases[i] = (phase + freq / rate).fract();
        }
        if p.spectral.level > 0.0 {
            let c = &p.spectral;
            let freq_c = hz * 2f64.powf(c.coarse / 12.0);
            // Amplitudes every 32 frames (like the modulation): shimmer and
            // routes move slowly, and the sum below stays cheap.
            if self.spec_wait == 0 {
                self.spec_n = c.amplitudes(freq_c, rate, self.t, &mut self.spec);
                self.spec_wait = 32;
            }
            self.spec_wait -= 1;
            // sin(kφ) by the Chebyshev recurrence: one sin and cos per frame.
            let ph = self.phase_c * std::f64::consts::TAU;
            let (s1, c1) = ph.sin_cos();
            let two_cos = 2.0 * c1;
            let (mut prev, mut cur) = (0.0, s1);
            let mut sum = self.spec[0] * s1;
            for a in &self.spec[1..self.spec_n] {
                let next = two_cos * cur - prev;
                prev = cur;
                cur = next;
                sum += a * cur;
            }
            let v = sum * c.level;
            out[0] += v;
            out[1] += v;
            self.phase_c = (self.phase_c + freq_c / rate).fract();
        }
        self.pos = (self.pos + hz * 0.5 / rate).fract();
        self.noise_state ^= self.noise_state << 13;
        self.noise_state ^= self.noise_state >> 17;
        self.noise_state ^= self.noise_state << 5;
        let noise = self.noise_state as f64 / u32::MAX as f64 * 2.0 - 1.0;
        let cutoff = (p.cutoff
            * 2f64.powf(
                p.keytrack * (self.key as f64 - 60.0) / 12.0
                    + p.env_amount * p.filter_env.value(self.t, self.gate) * 6.0,
            ))
        .clamp(20.0, rate * 0.45);
        if cutoff.to_bits() != self.tide.cut_key.to_bits() {
            self.tide.cut_key = cutoff;
            self.tide.g = (std::f64::consts::PI * cutoff / rate).tan();
        }
        let g = self.tide.g;
        let k = 2.0 - p.resonance * 1.95;
        let amp =
            p.amp_env.value(self.t, self.gate) * self.vel as f64 / 100.0 * 0.3 * self.kill_gain();
        // One-pole high-pass at ~8 Hz.
        let pole = 1.0 - std::f64::consts::TAU * 8.0 / rate;
        for (ch, sample) in out.iter_mut().enumerate() {
            let (low, band, high) =
                self.filter[0][ch].tick(*sample + sub * p.sub + noise * p.noise, g, k);
            let x = match p.filter {
                Filter::LowPass => low,
                Filter::HighPass => high,
                Filter::BandPass => band,
            };
            let [x1, y1] = self.tide.dc[ch];
            let y = x - x1 + pole * y1;
            self.tide.dc[ch] = [x, y];
            *sample = y * amp;
        }
        out[0] *= 1.0 - self.pan.max(0.0);
        out[1] *= 1.0 + self.pan.min(0.0);
        self.t += 1.0 / rate;
        out
    }

    pub(super) fn render_tone(&mut self, dt: f64) -> [f64; 2] {
        let env = crate::sampler::Adsr::default();
        if self.t >= self.gate + env.release {
            self.done = true;
            return [0.0; 2];
        }
        let hz = 440.0 * 2f64.powf((self.key as f64 + self.bend() + self.fine - 69.0) / 12.0);
        let v = (self.pos * std::f64::consts::TAU).sin()
            * 0.16
            * env.value(self.t, self.gate)
            * self.vel as f64
            / 100.0
            * self.kill_gain();
        self.pos += hz * dt;
        self.t += dt;
        if self.pan != 0.0 {
            [v * (1.0 - self.pan.max(0.0)), v * (1.0 + self.pan.min(0.0))]
        } else {
            [v, v]
        }
    }

    /// A Forge sound: its frames at a speed set by the key (C5 = as rendered),
    /// note fine pitch and slides; velocity sets the level.
    pub(super) fn render_forge(&mut self, r: &crate::forge::Rendered, rate: f64) -> [f64; 2] {
        let n = r.frames.len();
        if self.pos < 0.0 || self.pos + 1.0 >= n as f64 {
            self.done = true;
            return [0.0; 2];
        }
        let semis = self.key as f64 + self.bend() + self.fine - crate::forge::ROOT_KEY as f64;
        if self.ratio_cache.0 != semis {
            self.ratio_cache = (semis, 2f64.powf(semis / 12.0));
        }
        let i = self.pos as usize;
        let f = self.pos - i as f64;
        let (a, b) = (r.frames[i], r.frames[i + 1]);
        let g = self.vel as f64 / 100.0 * self.kill_gain();
        let l = (a[0] as f64 + (b[0] - a[0]) as f64 * f) * g;
        let rr = (a[1] as f64 + (b[1] - a[1]) as f64 * f) * g;
        self.pos += self.ratio_cache.1 * r.rate as f64 / rate;
        self.t += 1.0 / rate;
        if self.pan != 0.0 {
            [
                l * (1.0 - self.pan.max(0.0)),
                rr * (1.0 + self.pan.min(0.0)),
            ]
        } else {
            [l, rr]
        }
    }

    pub(super) fn render_zone(&mut self, z: &Zone, program: &Program, rate: f64) -> [f64; 2] {
        self.render_zone_with(
            z,
            &z.params,
            &z.adsr,
            z.gain,
            z.pan,
            z.tune_cents,
            z.velocity_tracking,
            program,
            rate,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_zone_with(
        &mut self,
        z: &Zone,
        p: &crate::sampler::ZoneParams,
        adsr: &crate::sampler::Adsr,
        zone_gain: f64,
        zone_pan: f64,
        tune_cents: f64,
        velocity_tracking: f64,
        program: &Program,
        rate: f64,
    ) -> [f64; 2] {
        let gate = self.gate;
        if self.t >= gate + adsr.release {
            self.done = true;
            return [0.0; 2];
        }
        // Modulation matrix: sources, then per-target sums (DirectWave Modulation Matrix).
        let mut m = [0.0f64; 9];
        let active = p.matrix.iter().any(|s| s.source != ModSource::None);
        let target = |t: ModTarget| t as usize;
        let mut lfo = [0.0; 2];
        if active {
            // Program LFOs: only worked out when a slot reads one.
            let mut plfo = [0.0; 2];
            for s in p.matrix.iter() {
                match s.source {
                    ModSource::ProgLfo1 => plfo[0] = program.lfo[0].at(self.t, self.clock, 1.0),
                    ModSource::ProgLfo2 => plfo[1] = program.lfo[1].at(self.t, self.clock, 1.0),
                    _ => {}
                }
            }
            // LFO rate is itself a target, so resolve it from non-LFO sources first.
            let mut rate_oct = [0.0; 2];
            for s in p
                .matrix
                .iter()
                .filter(|s| matches!(s.target, ModTarget::Lfo1Rate | ModTarget::Lfo2Rate))
            {
                let v = self.mod_source(s.source, p, gate, [0.0; 2], plfo);
                rate_oct[(s.target == ModTarget::Lfo2Rate) as usize] +=
                    v * s.amount * s.target.full_scale();
            }
            for (i, l) in p.lfo.iter().enumerate() {
                lfo[i] = l.at(self.t, self.clock, 2f64.powf(rate_oct[i]));
            }
            for s in p.matrix.iter().filter(|s| s.source != ModSource::None) {
                m[target(s.target)] += self.mod_source(s.source, p, gate, lfo, plfo)
                    * s.amount
                    * s.target.full_scale();
            }
        }

        // Pitch.
        let semis = (self.key as f64 - z.root as f64) * p.key_track
            + tune_cents / 100.0
            + program.transpose as f64
            + self.bend()
            + m[target(ModTarget::Pitch)];
        let semis = if self.fine != 0.0 {
            semis + self.fine
        } else {
            semis
        };
        let ratio = if self.ratio_cache.0 == semis {
            self.ratio_cache.1
        } else {
            let r = 2f64.powf(semis / 12.0) * z.sample_rate as f64 / rate;
            self.ratio_cache = (semis, r);
            r
        };

        // Read the sample (linear interpolation, loop-aware) and advance:
        // the zone's own, or its stretch.
        let zv = z.view();
        let looping = !p.reverse
            && !p.one_shot
            && z.loop_mode != LoopMode::None
            && zv.loop_end > zv.loop_start + 1
            && (z.loop_mode != LoopMode::Sustain || self.t < gate);
        let Some((s, next_pos, next_dir)) =
            crate::sampler::read_zone_frame(&zv, z.loop_mode, looping, ratio, self.pos, self.dir)
        else {
            self.done = true;
            return [0.0; 2];
        };
        self.pos = next_pos;
        self.dir = next_dir;

        // Two filters, serial or parallel (DirectWave Filter 1 & 2).
        let mut out = s;
        let on = [
            p.filters[0].kind != FilterKind::Off,
            p.filters[1].kind != FilterKind::Off,
        ];
        if on[0] || on[1] {
            let mut coeff = |fi: usize, cut: f64, emph: f64| {
                let cache = &mut self.coeff_cache[fi];
                if !on[fi] {
                    return (0.0, 0.0);
                }
                let f = &p.filters[fi];
                let fc = (f.cutoff * 2f64.powf(cut)).clamp(20.0, rate * 0.45);
                let em = (f.emphasis + emph).clamp(0.0, 1.0);
                if cache.0 == fc && cache.1 == em {
                    return cache.2;
                }
                let g = (std::f64::consts::PI * fc / rate).tan();
                let k = 2.0 - 1.96 * em;
                *cache = (fc, em, (g, k));
                (g, k)
            };
            let c = [
                coeff(
                    0,
                    m[target(ModTarget::Cutoff1)],
                    m[target(ModTarget::Emphasis1)],
                ),
                coeff(
                    1,
                    m[target(ModTarget::Cutoff2)],
                    m[target(ModTarget::Emphasis2)],
                ),
            ];
            for (ch, x) in out.iter_mut().enumerate() {
                let mut run = |fi: usize, input: f64| -> f64 {
                    let (g, k) = c[fi];
                    let (lp, bp, hp) = self.filter[fi][ch].tick(input, g, k);
                    match p.filters[fi].kind {
                        FilterKind::Lowpass => lp,
                        FilterKind::Highpass => hp,
                        FilterKind::Bandpass => bp,
                        FilterKind::Notch => lp + hp,
                        FilterKind::Allpass => input - 2.0 * k * bp,
                        FilterKind::Off => input,
                    }
                };
                *x = match p.routing {
                    FilterRouting::Serial => {
                        let y = if on[0] { run(0, *x) } else { *x };
                        if on[1] { run(1, y) } else { y }
                    }
                    FilterRouting::Parallel => match on {
                        [true, true] => run(0, *x) + run(1, *x),
                        [true, false] => run(0, *x),
                        _ => run(1, *x),
                    },
                };
            }
        }

        if p.voice_fx.active() {
            out = self.voice_fx(&p.voice_fx, out, rate);
        }

        // Amplitude and pan.
        let vel_gain = (1.0 - velocity_tracking) + velocity_tracking * (self.vel as f64 / 127.0);
        let mut amp = adsr.value(self.t, gate) * zone_gain * vel_gain * program.gain();
        amp *= (1.0 + m[target(ModTarget::Gain)]).clamp(0.0, 2.0);
        let pan = zone_pan + program.pan + m[target(ModTarget::Pan)];
        let pan = if self.pan != 0.0 { pan + self.pan } else { pan }.clamp(-1.0, 1.0);
        amp *= self.kill_gain();
        self.t += 1.0 / rate;
        [
            out[0] * amp * (1.0 - pan.max(0.0)),
            out[1] * amp * (1.0 + pan.min(0.0)),
        ]
    }

    pub(super) fn mod_source(
        &self,
        source: ModSource,
        p: &crate::sampler::ZoneParams,
        gate: f64,
        lfo: [f64; 2],
        plfo: [f64; 2],
    ) -> f64 {
        match source {
            ModSource::None => 0.0,
            ModSource::Lfo1 => lfo[0],
            ModSource::Lfo2 => lfo[1],
            ModSource::Env1 => p.env[0].value(self.t, gate),
            ModSource::Env2 => p.env[1].value(self.t, gate),
            ModSource::Velocity => self.vel as f64 / 127.0,
            ModSource::Key => (self.key as f64 - 60.0) / 60.0,
            ModSource::Random => self.rnd,
            ModSource::ProgLfo1 => plfo[0],
            ModSource::ProgLfo2 => plfo[1],
        }
    }

    /// Per-voice effects on one stereo frame (`VoiceFx`): ring modulator,
    /// decimator, quantizer, phaser, each crossfaded by its own mix.
    pub(super) fn voice_fx(
        &mut self,
        fx: &crate::sampler::VoiceFx,
        mut out: [f64; 2],
        rate: f64,
    ) -> [f64; 2] {
        if fx.ringmod_mix > 0.0 {
            let c = (std::f64::consts::TAU * self.rm_phase).sin();
            self.rm_phase = (self.rm_phase + fx.ringmod_rate / rate).fract();
            let m = fx.ringmod_mix;
            for x in out.iter_mut() {
                *x = *x * (1.0 - m) + *x * c * m;
            }
        }
        if fx.decimator_mix > 0.0 {
            let step = 1.0 + 63.0 * fx.decimator_rate * fx.decimator_rate;
            // Counts down to the next captured frame; the first frame is captured at once.
            if self.dec_acc <= 0.0 {
                self.dec_hold = out;
                self.dec_acc += step;
            }
            self.dec_acc -= 1.0;
            let m = fx.decimator_mix;
            for (x, h) in out.iter_mut().zip(self.dec_hold) {
                *x = *x * (1.0 - m) + h * m;
            }
        }
        if fx.quantizer_mix > 0.0 {
            let levels = 2.0_f64.powf(fx.quantizer_bits.clamp(1.0, 16.0) - 1.0);
            let m = fx.quantizer_mix;
            for x in out.iter_mut() {
                *x = *x * (1.0 - m) + (*x * levels).round() / levels * m;
            }
        }
        if fx.phaser_mix > 0.0 {
            // The LFO sweeps the allpass corner over ~200..3000 Hz (exponentially).
            let sweep = 0.5 + 0.5 * (std::f64::consts::TAU * self.ph_phase).sin();
            self.ph_phase = (self.ph_phase + fx.phaser_freq / rate).fract();
            let hz = 200.0 * 15.0_f64.powf(sweep);
            let t = (std::f64::consts::PI * hz.min(rate * 0.45) / rate).tan();
            let a = (t - 1.0) / (t + 1.0);
            let m = fx.phaser_mix;
            for (ch, x) in out.iter_mut().enumerate() {
                let mut y = *x;
                for z in self.ph_ap[ch].iter_mut() {
                    let o = a * y + *z;
                    *z = y - a * o;
                    y = o;
                }
                *x = *x * (1.0 - m) + 0.5 * (*x + y) * m;
            }
        }
        out
    }
}

/// Per-voice synth values worked out once and reused while their inputs
/// stay put (see `Voice::render_synth`). NaN keys: nothing cached yet.
#[derive(Clone, Copy)]
pub(super) struct TideCache {
    uni_key: [f64; 6],
    uni_a: [f64; 7],
    uni_b: [f64; 7],
    /// Table mip levels per unison voice (A, B), for `levels_hz`.
    lvl_a: [usize; 7],
    lvl_b: [usize; 7],
    levels_hz: f64,
    hz_key: f64,
    hz: f64,
    warp_key: [f64; 2],
    warp_exp: [f64; 2],
    cut_key: f64,
    g: f64,
    /// DC blocker (previous input, previous output) per channel: sync and
    /// pulse warps are lopsided waves, and their offset would eat headroom
    /// and click at note on and off.
    dc: [[f64; 2]; 2],
}

impl Default for TideCache {
    fn default() -> Self {
        Self {
            uni_key: [f64::NAN; 6],
            uni_a: [1.0; 7],
            uni_b: [1.0; 7],
            lvl_a: [0; 7],
            lvl_b: [0; 7],
            levels_hz: f64::NAN,
            hz_key: f64::NAN,
            hz: 0.0,
            warp_key: [f64::NAN; 2],
            warp_exp: [1.0; 2],
            cut_key: f64::NAN,
            g: 0.0,
            dc: [[0.0; 2]; 2],
        }
    }
}

/// A rendered vocal phrase playing: a mono buffer read from `pos`.
pub(super) struct PhraseVoice {
    pub(super) inst: u64,
    pub(super) phrase: std::sync::Arc<crate::vocal::Phrase>,
    /// The live note that holds it (keyboard), else 0.
    pub(super) live: u64,
    pub(super) pos: usize,
    /// Frames of fade-out left once cut (transport change), else `None`.
    pub(super) fade: Option<(usize, usize)>,
    /// Channel volume/pan gains reached at the last rendered frame
    /// (smoothing); `None` starts at the next block's target.
    pub(super) gain_state: Option<[f64; 2]>,
}

/// `KFXL_VOCAL_TRACE=1`: log vocal triggers (debugging only; prints on the audio thread).
pub(super) fn trace_vocal() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("KFXL_VOCAL_TRACE").is_some())
}

/// Vocal phrases sounding at once (reserved up front).
pub(super) const MAX_PHRASES: usize = 16;

/// Note ids of live (keyboard / preview) notes carry this bit.
pub const LIVE: u64 = 1 << 62;

impl Engine {
    pub(super) fn push(&mut self, v: Voice) {
        if self.voices.len() >= MAX_VOICES {
            // Steal the oldest voice outright; the pool is full.
            if let Some(i) = (0..self.voices.len())
                .max_by(|a, b| self.voices[*a].t.total_cmp(&self.voices[*b].t))
            {
                self.voices.swap_remove(i);
            }
        }
        self.voices.push(v);
    }

    pub(super) fn trigger(&mut self, song: &Song, clock: f64, hit: Hit) {
        self.next_note += 1;
        let note_id = self.next_note;
        let p = &song.patterns[hit.pattern];
        let n = &p.notes[hit.note];
        self.hit_skip = hit.skip;
        self.start_note(song, clock, note_id, n, Some((p, hit.tick)));
        self.hit_skip = 0;
    }

    /// A note played from the keyboard or the piano roll (FL: preview while
    /// held). It sounds through its channel and mixer insert until `live_off`.
    pub fn live_on(&mut self, song: &Song, id: u64, inst: u64, pitch: u8, velocity: u8) {
        self.live_on_ch(song, id, inst, pitch, velocity, 0);
    }

    /// A live note from MIDI channel `ch` (0..15): MPE gives each its own controllers.
    pub fn live_on_ch(&mut self, song: &Song, id: u64, inst: u64, pitch: u8, velocity: u8, ch: u8) {
        let n = Note::new(inst, 0, Tick::MAX / 1024, pitch, velocity.max(1));
        self.start_note(song, 0.0, LIVE | id, &n, None);
        let ctl = self.ctl.iter().find(|c| c.inst == inst).copied();
        let patch = song.instrument(inst).and_then(|i| match &i.kind {
            InstrumentKind::Synth { patch } => Some(patch),
            _ => None,
        });
        for v in self.voices.iter_mut().filter(|v| v.note == LIVE | id) {
            v.ch = ch & 15;
            // A note starts at the wheel's pitch, not gliding to it.
            if let (Some(c), Some(p)) = (ctl, patch) {
                let (b, pr, sl) = c.for_note(v.ch, p);
                (v.bend_to, v.bend_now, v.pressure, v.cc74, v.wheel) = (b, b, pr, sl, c.wheel);
            }
        }
    }

    /// Release a live note: its envelope goes to release.
    pub fn live_off(&mut self, id: u64) {
        for v in self.voices.iter_mut().filter(|v| v.note == LIVE | id) {
            v.gate = v.gate.min(v.t);
            v.key_until = v.key_until.min(v.t);
        }
        for pv in self.phrases.iter_mut().filter(|pv| pv.live == LIVE | id) {
            // The key is up: the note dies away over ~60 ms.
            pv.fade.get_or_insert((2880, 2880));
        }
        for pl in &mut self.plugins {
            for n in pl.notes.iter_mut().filter(|n| n.0 == LIVE | id) {
                // Released at the start of the next block.
                n.2 = 0;
            }
        }
    }

    /// Render only what sounds (live notes, ringing tails) with the transport stopped.
    pub fn process_live(&mut self, song: &Song, out: &mut [f32]) {
        crate::denormal::flush_to_zero();
        out.fill(0.0);
        self.auto.clear();
        let frames = out.len() / 2;
        let had_sources = !self.voices.is_empty() || !self.phrases.is_empty();
        self.prepare_buses(song.mixer.len().max(1), frames);
        self.prepare_sampler_fx(song, frames);
        self.render_voices(song, 0, frames);
        self.render_phrases(song, 0, frames);
        self.run_synth_fx(song, frames);
        self.run_sampler_fx(song, frames);
        self.plugin_transport = crate::plugin::Transport {
            rate: self.rate as u32,
            tempo: song.tempo,
            playing: false,
            frame: 0,
        };
        let clock = self.clock;
        self.run_plugins(song, frames, clock);
        self.mix(song, frames, out);
        self.update_fx_tail(song, frames, had_sources, out);
        for s in out.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
    }

    pub(super) fn start_note(
        &mut self,
        song: &Song,
        clock: f64,
        note_id: u64,
        n: &Note,
        score: Option<(&Pattern, Tick)>,
    ) {
        let Some(instrument) = song.instrument(n.instrument) else {
            return;
        };
        let p = score.map(|(p, _)| p);
        match &instrument.kind {
            InstrumentKind::Plugin { plugin } => {
                let is_native = plugin.format == "fl-native";
                let live = note_id & LIVE != 0;
                let on = if live { self.clock } else { self.hit_clock };
                let sps = self.sps_now(song);
                let relative_frame = |delta| {
                    if let (Some(table), Some((_, tick))) = (&self.tempo, score) {
                        (table.frames_at(tick + delta) - table.frames_at(tick)).max(0.0)
                    } else {
                        steps(delta) * sps * self.rate
                    }
                };
                let off = if note_id & LIVE != 0 {
                    u64::MAX
                } else {
                    let frames = if is_native {
                        relative_frame(n.length)
                    } else {
                        steps(n.length) * sps * self.rate
                    };
                    on + (frames as u64).max(1)
                };
                let at = self.cursor as u32;
                let Some(pl) = self.plugins.iter_mut().find(|x| x.id == plugin.id) else {
                    return;
                };
                // The same key again: end the old note first (plugins pair on/off by key).
                if let Some(i) = pl.notes.iter().position(|x| x.1 == n.pitch) {
                    pl.notes.swap_remove(i);
                    pl.push(crate::plugin::PluginEvent::NoteOff { at, pitch: n.pitch });
                }
                if pl.notes.len() < crate::plugin::MAX_NOTES {
                    if is_native {
                        let slides = p.into_iter().flat_map(|p| {
                            p.slides.iter().filter_map(move |slide| {
                                if slide.instrument != n.instrument
                                    || slide.group != n.group
                                    || !(n.start..n.end()).contains(&slide.start)
                                {
                                    return None;
                                }
                                let highest = p
                                    .notes
                                    .iter()
                                    .filter(|other| {
                                        other.instrument == n.instrument
                                            && other.group == n.group
                                            && !other.muted
                                            && other.start <= slide.start
                                            && other.end() > slide.start
                                    })
                                    .map(|other| other.pitch)
                                    .max()
                                    .unwrap_or(n.pitch);
                                let delta = slide.start - n.start;
                                let start = on + relative_frame(delta).round() as u64;
                                let end = on + relative_frame(delta + slide.length).round() as u64;
                                Some(crate::plugin::PitchSlide {
                                    start,
                                    end,
                                    cents: f64::from(i16::from(slide.target) - i16::from(highest))
                                        * 100.0,
                                })
                            })
                        });
                        pl.start_fl_pitch(
                            on.saturating_sub(u64::from(at)),
                            on,
                            off,
                            f64::from(n.fine),
                            (self.rate as u64 / 240).max(1),
                            slides,
                        );
                    }
                    pl.notes.push((note_id, n.pitch, off));
                    pl.push(crate::plugin::PluginEvent::NoteOn {
                        at,
                        pitch: n.pitch,
                        velocity: n.velocity.max(1),
                    });
                }
            }
            InstrumentKind::Vocal { .. } => {
                // Sequenced notes only: a phrase is rendered ahead from the score.
                let vm = self.vocal.load();
                let key = (n.id, score.map_or(0, |(_, t)| t));
                if note_id & LIVE != 0 {
                    // A held key: the channel's default lyric on that pitch, from just before its consonant ends.
                    let want = self.live_lyric.load(std::sync::atomic::Ordering::Relaxed);
                    if let Some(ph) = vm
                        .previews
                        .get(&(n.instrument, n.pitch, want))
                        .or_else(|| vm.previews.get(&(n.instrument, n.pitch, 0)))
                        && self.phrases.len() < MAX_PHRASES
                    {
                        self.phrases.push(PhraseVoice {
                            inst: n.instrument,
                            phrase: ph.clone(),
                            live: note_id,
                            pos: 0,
                            fade: None,
                            gain_state: None,
                        });
                    }
                    return;
                }
                if trace_vocal() {
                    eprintln!(
                        "vocal: note {} pitch {} hit at frame {} (block {}) phrase {}",
                        n.id,
                        n.pitch,
                        self.hit_clock,
                        self.block_at,
                        vm.placed(self.vocal_song_mode).starts.contains_key(&key)
                    );
                }
                if let Some(ph) = vm.placed(self.vocal_song_mode).starts.get(&key)
                    && self.phrases.len() < MAX_PHRASES
                {
                    self.phrases.push(PhraseVoice {
                        inst: n.instrument,
                        phrase: ph.clone(),
                        live: 0,
                        pos: self.hit_skip,
                        fade: None,
                        gain_state: None,
                    });
                }
            }
            InstrumentKind::Forge { sound } => {
                let r = &sound.rendered;
                let mut v = Voice::new(
                    n.instrument,
                    note_id,
                    Source::Forge,
                    n.pitch,
                    n.velocity,
                    f64::INFINITY,
                );
                // A one-shot: the rack lights it while the sound lasts.
                v.key_until = r.seconds();
                v.pan = n.pan as f64;
                v.fine = n.fine as f64 / 100.0;
                v.slide = p
                    .and_then(|p| note_slide(p, n, self.sps_now(song), song.swing.clamp(0.0, 0.6)));
                self.push(v);
            }
            InstrumentKind::Drum { voice } => {
                let mut v = Voice::new(
                    n.instrument,
                    note_id,
                    Source::Drum {
                        row: *voice as usize,
                    },
                    n.pitch,
                    n.velocity,
                    0.25,
                );
                v.pan = n.pan as f64;
                self.push(v);
            }
            InstrumentKind::Synth { patch } => {
                let sps = self.sps_now(song);
                let mut v = Voice::new(
                    n.instrument,
                    note_id,
                    Source::Synth,
                    n.pitch,
                    n.velocity,
                    steps(n.length) * sps,
                );
                v.clock = clock;
                v.pan = n.pan as f64;
                v.fine = n.fine as f64 / 100.0;
                v.slide = p.and_then(|p| note_slide(p, n, sps, song.swing.clamp(0.0, 0.6)));
                if let Some(last) = self
                    .last_key
                    .iter()
                    .find(|(i, _)| *i == n.instrument)
                    .map(|x| x.1)
                    && (patch.glide > 0.0 || n.porta)
                {
                    v.glide_from = last as f64 - n.pitch as f64;
                    v.glide_time = if patch.glide > 0.0 { patch.glide } else { sps };
                }
                self.remember_key(n.instrument, n.pitch);
                self.push(v);
            }
            InstrumentKind::Sampler { preset } => {
                if preset.is_none() && instrument.fl_plugin.is_some() {
                    return;
                }
                let preset = preset.as_deref();
                let sps = self.sps_now(song);
                let gate = steps(n.length) * sps;
                let slide = p.and_then(|p| note_slide(p, n, sps, song.swing.clamp(0.0, 0.6)));
                let program = preset.map(|p| p.program.clone()).unwrap_or_default();
                // Play Mode and Glide (DirectWave Program tab).
                let held = self
                    .voices
                    .iter()
                    .any(|v| v.inst == n.instrument && v.held());
                let last = self
                    .last_key
                    .iter()
                    .find(|(i, _)| *i == n.instrument)
                    .map(|k| k.1);
                let mut glide_from = 0.0;
                if program.glide > 0.0
                    && let Some(last) = last
                    && (program.glide_mode == GlideMode::Fixed || held)
                {
                    glide_from = last as f64 - n.pitch as f64;
                }
                // A porta note glides in even when the channel has no glide.
                let mut glide_time = program.glide;
                if n.porta
                    && glide_from == 0.0
                    && let Some(last) = last
                {
                    glide_from = last as f64 - n.pitch as f64;
                    if glide_time <= 0.0 {
                        glide_time = sps;
                    }
                }
                match program.play_mode {
                    PlayMode::Legato if held => {
                        // Overlapping note: retarget the sounding voice, no retrigger.
                        for v in self
                            .voices
                            .iter_mut()
                            .filter(|v| v.inst == n.instrument && v.held())
                        {
                            v.glide_from = v.key as f64 + v.bend() - n.pitch as f64;
                            v.glide_time = program.glide;
                            v.glide_t0 = v.t;
                            v.key = n.pitch;
                            v.gate = v.t + gate;
                            v.key_until = v.gate;
                            v.slide = None;
                        }
                        self.remember_key(n.instrument, n.pitch);
                        return;
                    }
                    PlayMode::Mono | PlayMode::Legato => {
                        for v in self.voices.iter_mut().filter(|v| v.inst == n.instrument) {
                            v.kill_now();
                        }
                    }
                    PlayMode::Poly => loop {
                        // Steal the oldest notes past the polyphony limit. Fixed buffer: no allocation here.
                        let mut notes = [0u64; MAX_VOICES];
                        let mut count = 0;
                        for v in self
                            .voices
                            .iter()
                            .filter(|v| v.inst == n.instrument && v.kill.is_none())
                        {
                            if !notes[..count].contains(&v.note) {
                                notes[count] = v.note;
                                count += 1;
                            }
                        }
                        if count < program.polyphony as usize {
                            break;
                        }
                        let oldest = *notes[..count].iter().min().unwrap();
                        for v in self.voices.iter_mut().filter(|v| v.note == oldest) {
                            v.kill_now();
                        }
                    },
                }
                self.remember_key(n.instrument, n.pitch);
                let mut base = Voice::new(
                    n.instrument,
                    note_id,
                    Source::Tone,
                    n.pitch,
                    n.velocity,
                    gate,
                );
                base.group = n.group;
                base.pan = n.pan as f64;
                base.fine = n.fine as f64 / 100.0;
                base.slide = slide;
                base.glide_from = glide_from;
                base.glide_time = glide_time;
                base.clock = clock;
                base.rnd = {
                    let mut h = note_id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    h ^= h >> 29;
                    (h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
                };
                let Some(preset) = preset else {
                    self.push(base);
                    return;
                };
                self.start_zones(preset, base);
            }
        }
    }

    pub(super) fn start_zones(&mut self, preset: &SamplePreset, base: Voice) {
        // Trigger groups (round robin): one zone per group plays. Groups
        // already handled, as bits 0..16 of a stack word: no allocation.
        let mut done = 0u32;
        for (zi, z) in preset.zones.iter().enumerate() {
            if !z.matches(base.key, base.vel) {
                continue;
            }
            let g = z.params.trigger_group;
            let mode = z.params.trigger_mode;
            if g != 0 && mode != TriggerMode::Normal {
                let bit = 1u32 << (g.min(16) - 1);
                if done & bit != 0 {
                    continue;
                }
                done |= bit;
                // The first matching zone of the group sets its mode.
                let pick = self.pick_trigger_zone(preset, &base, g, mode);
                self.start_zone(preset, base, pick);
                continue;
            }
            self.start_zone(preset, base, zi);
        }
    }

    /// The zone that plays for trigger group `g` this note: among the zones
    /// matching the note in that group (not `Normal`), by cycling, a hash of
    /// the note, or a hash that skips the zone played last.
    pub(super) fn pick_trigger_zone(
        &mut self,
        preset: &SamplePreset,
        base: &Voice,
        g: u8,
        mode: TriggerMode,
    ) -> usize {
        let in_group = |z: &Zone| {
            z.matches(base.key, base.vel)
                && z.params.trigger_group == g
                && z.params.trigger_mode != TriggerMode::Normal
        };
        let count = preset.zones.iter().filter(|z| in_group(z)).count().max(1);
        let nth = |k: usize, skip: Option<usize>| {
            preset
                .zones
                .iter()
                .enumerate()
                .filter(|(zi, z)| in_group(z) && Some(*zi) != skip)
                .nth(k)
                .map_or(0, |(zi, _)| zi)
        };
        let at = match self
            .trigger_state
            .iter()
            .position(|s| s.0 == base.inst && s.1 == g)
        {
            Some(at) => at,
            None if self.trigger_state.len() < self.trigger_state.capacity() => {
                self.trigger_state.push((base.inst, g, 0, u32::MAX));
                self.trigger_state.len() - 1
            }
            // Table full: no memory of earlier notes, still deterministic.
            None => return nth(base.note as usize % count, None),
        };
        let (_, _, counter, last) = self.trigger_state[at];
        let mut h = base.note ^ base.inst.rotate_left(17) ^ (g as u64).rotate_left(33);
        h = (h ^ (counter as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93))
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 32;
        let pick = match mode {
            TriggerMode::Cycle => nth(counter as usize % count, None),
            TriggerMode::Random => nth(h as usize % count, None),
            _ => {
                let last = (last != u32::MAX).then_some(last as usize);
                let others = if count > 1 && last.is_some_and(|l| in_group(&preset.zones[l])) {
                    count - 1
                } else {
                    count
                };
                let skip = if others < count { last } else { None };
                nth(h as usize % others, skip)
            }
        };
        let s = &mut self.trigger_state[at];
        s.2 = counter.wrapping_add(1);
        s.3 = pick as u32;
        pick
    }

    pub(super) fn start_zone(&mut self, preset: &SamplePreset, base: Voice, zi: usize) {
        let z = &preset.zones[zi];
        let mut v = base;
        v.source = Source::Zone { zone: zi };
        v.cut_group = z.params.mute_group;
        if z.params.one_shot {
            v.gate = f64::INFINITY;
        }
        let zv = z.view();
        if z.params.reverse {
            v.pos = (zv.end - 1) as f64;
            v.dir = -1.0;
        } else {
            v.pos = zv.offset as f64;
        }
        if v.cut_group != 0 {
            for o in self
                .voices
                .iter_mut()
                .filter(|o| o.inst == v.inst && o.cut_group == v.cut_group)
            {
                o.kill_now();
            }
        }
        self.push(v);
    }

    pub(super) fn remember_key(&mut self, inst: u64, key: u8) {
        let room = self.last_key.len() < self.last_key.capacity();
        match self.last_key.iter_mut().find(|(i, _)| *i == inst) {
            Some(slot) => slot.1 = key,
            None if room => self.last_key.push((inst, key)),
            None => {}
        }
    }

    /// Mix active audio-clip patterns (`Pattern::audio_clip`) directly into their
    /// channels' mixer buses for the timeline slice `from .. from + frames`.
    /// Supports mid-clip seeking, slicing (`Clip::offset`), trimming, looping,
    /// reverse, tune/stretch, fade-in/out, and live/automated channel volume & pan
    /// with zero audio-thread allocation.
    pub(super) fn render_audio_clips(
        &mut self,
        song: &Song,
        pattern: u64,
        song_mode: bool,
        from: u64,
        at: usize,
        frames: usize,
    ) {
        if frames == 0 || !song.patterns.iter().any(|p| p.audio_clip.is_some()) {
            return;
        }
        let to = from + frames as u64;
        if song_mode {
            for c in song
                .clips
                .iter()
                .filter(|c| !c.muted && !song.track_muted(c.track))
            {
                let Some(pat) = song
                    .patterns
                    .iter()
                    .find(|p| p.id == c.pattern && p.audio_clip.is_some())
                else {
                    continue;
                };
                let Some(inst_id) = pat.audio_clip else {
                    continue;
                };
                let clip_start = self.clip_frame(song, c.start);
                let clip_end = self.clip_frame(song, c.start + song.clip_len(c));
                if clip_start >= to || clip_end <= from {
                    continue;
                }
                let offset_frames = self.clip_frame(song, c.offset);
                let pat_frames = self.clip_frame(song, pat.length).max(1);
                self.mix_audio_clip_span(
                    song,
                    inst_id,
                    from,
                    to,
                    at,
                    clip_start,
                    clip_end,
                    offset_frames,
                    pat_frames,
                );
            }
        } else if let Some(pat) = song
            .patterns
            .iter()
            .find(|p| p.id == pattern && p.audio_clip.is_some())
            && let Some(inst_id) = pat.audio_clip
        {
            let clip_end = self.clip_frame(song, pat.length);
            if clip_end > from {
                self.mix_audio_clip_span(
                    song,
                    inst_id,
                    from,
                    to,
                    at,
                    0,
                    clip_end,
                    0,
                    clip_end.max(1),
                );
            }
        }
    }

    pub(super) fn mix_audio_clip_span(
        &mut self,
        song: &Song,
        inst_id: u64,
        from: u64,
        to: u64,
        at: usize,
        clip_start: u64,
        clip_end: u64,
        offset_frames: u64,
        pat_frames: u64,
    ) {
        let Some(inst) = song.instrument(inst_id) else {
            return;
        };
        if inst.muted {
            return;
        }
        let Some(preset) = inst.sampler_preset() else {
            return;
        };
        let Some(z) = preset.zones.first() else {
            return;
        };
        let zv = z.view();
        if zv.end <= zv.offset || zv.frames.is_empty() {
            return;
        }
        let seg_from = from.max(clip_start);
        let seg_to = to.min(clip_end);
        if seg_from >= seg_to {
            return;
        }
        let bus = (inst.mixer as usize).min(self.buses.len().saturating_sub(1));
        let gains =
            channel_gains(&self.auto, &self.live_params, inst).unwrap_or_else(|| inst.gains());
        let gl = (gains[0] * z.gain * (1.0 - z.pan.max(0.0))) as f32;
        let gr = (gains[1] * z.gain * (1.0 + z.pan.min(0.0))) as f32;
        let ratio = (z.sample_rate as f64 / self.rate) * 2f64.powf(z.tune_cents / 1200.0);
        let out = &mut self.buses[bus];
        const EDGE: u64 = 64;
        for f in seg_from..seg_to {
            let rel = ((f - clip_start) + offset_frames) % pat_frames;
            let src = if z.params.reverse {
                (zv.end as f64 - 1.0) - rel as f64 * ratio
            } else {
                zv.offset as f64 + rel as f64 * ratio
            };
            if src < zv.offset as f64 || src >= zv.end as f64 {
                continue;
            }
            let i = src as usize;
            let frac = (src - i as f64) as f32;
            let a = zv.frames[i];
            let b = zv.frames[(i + 1).min(zv.end - 1)];
            let mut l = a[0] + (b[0] - a[0]) * frac;
            let mut r = a[1] + (b[1] - a[1]) * frac;
            let mut env = z.fade_gain(src) as f32;
            let from_start = f - clip_start;
            if from_start < EDGE {
                env *= from_start as f32 / EDGE as f32;
            }
            let to_end = clip_end - f;
            if to_end <= EDGE {
                env *= to_end.saturating_sub(1) as f32 / EDGE as f32;
            }
            l *= env * gl;
            r *= env * gr;
            let idx = (at + (f - from) as usize) * 2;
            out[idx] += l;
            out[idx + 1] += r;
        }
    }

    /// Mix the sounding vocal phrases into their channels' buses.
    pub(super) fn render_phrases(&mut self, song: &Song, at: usize, frames: usize) {
        if frames == 0 || self.phrases.is_empty() {
            return;
        }
        let auto = &self.auto;
        let live = &self.live_params;
        let alpha = smooth_alpha(self.rate);
        for pv in &mut self.phrases {
            let inst = song.instrument(pv.inst);
            let bus = inst
                .map(|i| i.mixer as usize)
                .filter(|b| *b < self.buses.len())
                .unwrap_or(0);
            let target = inst
                .map(|i| channel_gains(auto, live, i).unwrap_or_else(|| i.gains()))
                .unwrap_or([1.0, 1.0]);
            // A fresh phrase starts at the channel's gains, not gliding to them.
            let mut gain = pv.gain_state.unwrap_or(target);
            let out = &mut self.buses[bus][at * 2..(at + frames) * 2];
            let data = &pv.phrase.data;
            for frame in out.as_chunks_mut::<2>().0 {
                let Some(&s) = data.get(pv.pos) else { break };
                let mut s = s as f64;
                if let Some((total, left)) = &mut pv.fade {
                    s *= *left as f64 / *total as f64;
                    *left = left.saturating_sub(1);
                }
                if gain != target {
                    gain[0] += (target[0] - gain[0]) * alpha;
                    gain[1] += (target[1] - gain[1]) * alpha;
                    if (target[0] - gain[0]).abs() < 1e-6 {
                        gain[0] = target[0];
                    }
                    if (target[1] - gain[1]).abs() < 1e-6 {
                        gain[1] = target[1];
                    }
                }
                frame[0] += (s * gain[0]) as f32;
                frame[1] += (s * gain[1]) as f32;
                pv.pos += 1;
            }
            pv.gain_state = Some(gain);
        }
        self.phrases
            .retain(|pv| pv.pos < pv.phrase.data.len() && pv.fade.is_none_or(|(_, left)| left > 0));
    }

    /// Render the voices for `frames` frames at block offset `at`, each into
    /// the bus of its channel's mixer insert.
    pub(super) fn render_voices(&mut self, song: &Song, at: usize, frames: usize) {
        if frames == 0 || self.voices.is_empty() {
            return;
        }
        let rate = self.rate;
        let dt = 1.0 / rate;
        let alpha = smooth_alpha(rate);
        let buses = &mut self.buses;
        let chans = &mut self.synth_fx;
        let sfx = &mut self.sampler_fx;
        let auto = &self.auto;
        let live = &self.live_params;
        let ctl = &self.ctl;
        for v in &mut self.voices {
            let inst = song.instrument(v.inst);
            let bus = inst
                .map(|i| i.mixer as usize)
                .filter(|b| *b < buses.len())
                .unwrap_or(0);
            let orig = inst.and_then(|i| match &i.kind {
                InstrumentKind::Synth { patch } => Some(patch),
                _ => None,
            });
            // A synth with its own effects plays into its channel buffer.
            let mut chan = None;
            if orig.is_some_and(|p| p.fx.iter().any(|s| s.enabled)) {
                let found = chans.iter().position(|c| c.inst == Some(v.inst));
                let n = found.or_else(|| chans.iter().position(|c| c.inst.is_none()));
                if let Some(n) = n {
                    if found.is_none() {
                        // Its buffer is sized from the next block on.
                        chans[n].inst = Some(v.inst);
                    }
                    if chans[n].buf.len() >= (at + frames) * 2 {
                        chan = Some(n);
                    }
                }
            }
            let preset = match v.source {
                Source::Zone { .. } => inst.and_then(|i| i.sampler_preset()),
                _ => None,
            };
            // A program with effects plays into its channel's buffer.
            let schan = preset
                .filter(|p| p.program.fx.active())
                .and_then(|_| sfx.iter().position(|c| c.inst == Some(v.inst)))
                .filter(|n| sfx[*n].buf.len() >= (at + frames) * 2);
            let out = match (chan, schan) {
                (Some(n), _) => &mut chans[n].buf[at * 2..(at + frames) * 2],
                (None, Some(n)) => &mut sfx[n].buf[at * 2..(at + frames) * 2],
                _ => &mut buses[bus][at * 2..(at + frames) * 2],
            };
            let forge = match (v.source, inst.map(|i| &i.kind)) {
                (Source::Forge, Some(InstrumentKind::Forge { sound })) => Some(&*sound.rendered),
                _ => None,
            };
            // Live controllers for this note, once per block.
            if let (Some(p), Some(c)) = (orig, ctl.iter().find(|c| c.inst == v.inst)) {
                let (b, pr, sl) = c.for_note(v.ch, p);
                (v.bend_to, v.pressure, v.cc74, v.wheel) = (b, pr, sl, c.wheel);
            }
            let mut synth = orig.map(|p| {
                if crate::automation_params::has_synth_overrides(v.inst, auto, live) {
                    let mut s = p.copy_for_render();
                    crate::automation_params::apply_synth_overrides(v.inst, &mut s, auto, live);
                    s.apply_own_macros();
                    s
                } else {
                    p.modulated_for_render()
                }
            });
            // The modulation matrix re-applies every 32 frames on top of the
            // patch after macros (no allocation: `mods` stays empty in copies).
            let unmodulated = synth
                .as_ref()
                .filter(|_| orig.is_some_and(|o| !o.mods.is_empty()))
                .cloned();
            let sampler_override = match v.source {
                Source::Zone { zone }
                    if crate::automation_params::has_sampler_overrides(v.inst, auto, live) =>
                {
                    preset.and_then(|p| {
                        p.zones.get(zone).map(|z| {
                            crate::automation_params::resolve_sampler_runtime(
                                v.inst, zone, z, &p.program, auto, live,
                            )
                        })
                    })
                }
                _ => None,
            };
            let mut until_mod = 0usize;
            // Channel volume and pan, smoothed ~5 ms toward the block's target;
            // skipped at unity so old renders stay bit-exact.
            let target = inst
                .and_then(|i| channel_gains(auto, live, i))
                .or_else(|| {
                    inst.filter(|i| i.volume != 1.0 || i.pan != 0.0)
                        .map(|i| i.gains())
                })
                .unwrap_or([1.0; 2]);
            // A fresh voice starts at the channel's gains, not gliding to them.
            let mut gain = v.gain_state.unwrap_or(target);
            for frame in out.as_chunks_mut::<2>().0 {
                if v.done {
                    break;
                }
                let s = match v.source {
                    Source::Drum { row } => v.render_drum(row, dt),
                    Source::Synth => match synth.as_mut() {
                        Some(p) => {
                            if let (Some(base), Some(o)) = (&unmodulated, orig) {
                                if until_mod == 0 {
                                    *p = base.clone();
                                    let src = v.mod_sources(base, song.tempo);
                                    o.apply_mods(p, &src);
                                    until_mod = 32;
                                }
                                until_mod -= 1;
                            }
                            v.render_synth(p, self.tables, rate)
                        }
                        None => {
                            v.done = true;
                            [0.0; 2]
                        }
                    },
                    Source::Tone => v.render_tone(dt),
                    Source::Forge => match forge {
                        Some(r) => v.render_forge(r, rate),
                        // The channel changed type under the voice.
                        None => {
                            v.done = true;
                            [0.0; 2]
                        }
                    },
                    Source::Zone { zone } => {
                        match preset.and_then(|p| p.zones.get(zone).map(|z| (z, &p.program))) {
                            Some((z, program)) => match &sampler_override {
                                Some((rt, prog)) => v.render_zone_with(
                                    z,
                                    &rt.params,
                                    &rt.adsr,
                                    rt.gain,
                                    rt.pan,
                                    rt.tune_cents,
                                    rt.velocity_tracking,
                                    prog,
                                    rate,
                                ),
                                None => v.render_zone(z, program, rate),
                            },
                            // The preset changed under the voice: drop it.
                            None => {
                                v.done = true;
                                [0.0; 2]
                            }
                        }
                    }
                };
                let s = if gain != target {
                    gain[0] += (target[0] - gain[0]) * alpha;
                    gain[1] += (target[1] - gain[1]) * alpha;
                    if (target[0] - gain[0]).abs() < 1e-6 {
                        gain[0] = target[0];
                    }
                    if (target[1] - gain[1]).abs() < 1e-6 {
                        gain[1] = target[1];
                    }
                    [s[0] * gain[0], s[1] * gain[1]]
                } else if gain == [1.0; 2] {
                    s
                } else {
                    [s[0] * gain[0], s[1] * gain[1]]
                };
                frame[0] += s[0] as f32;
                frame[1] += s[1] as f32;
            }
            v.gain_state = Some(gain);
        }
        self.voices.retain(|v| !v.done);
    }
}
