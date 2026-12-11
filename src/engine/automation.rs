use super::Engine;
use crate::sequence::{InstrumentKind, Song};

/// Time constant of the parameter smoothers (faders, slot mixes, channel
/// gains, effect parameters): ~5 ms, independent of rate and block size.
pub(super) const SMOOTH_TAU_SEC: f64 = 0.005;
/// Offline renders stop this long after the last voice at the latest.
pub(super) const MAX_TAIL_SECONDS: f64 = 30.0;

/// Per-sample one-pole coefficient toward a new parameter target.
pub(super) fn smooth_alpha(rate: f64) -> f64 {
    1.0 - (-1.0 / (SMOOTH_TAU_SEC * rate)).exp()
}

/// Distinct controls the UI may override live at once (reserved up front).
pub const MAX_LIVE_PARAMS: usize = 256;

/// One live override: the control and the value it holds until the next song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveParam {
    pub target: crate::automation::Target,
    pub value: f32,
}

/// The value of `target` from automation, else from a live override.
pub(super) fn override_of(
    auto: &[crate::automation::ValueAt],
    live: &[LiveParam],
    target: crate::automation::Target,
) -> Option<f32> {
    crate::automation::find(auto, target)
        .or_else(|| live.iter().find(|p| p.target == target).map(|p| p.value))
}

/// Synth channels that can hold live controller state at once.
pub(super) const MAX_LIVE_CTL: usize = 64;

/// The MIDI controllers a synth channel last got: per MIDI channel (MPE),
/// and the latest from any channel (an ordinary keyboard).
#[derive(Clone, Copy)]
pub(super) struct LiveCtl {
    pub(super) inst: u64,
    /// Pitch wheel −1..1, pressure and slide 0..1, per MIDI channel.
    pub(super) bend: [f64; 16],
    pub(super) pressure: [f64; 16],
    pub(super) slide: [f64; 16],
    pub(super) any_bend: f64,
    pub(super) any_pressure: f64,
    pub(super) any_slide: f64,
    pub(super) wheel: f64,
}

impl LiveCtl {
    pub(super) fn new(inst: u64) -> Self {
        Self {
            inst,
            bend: [0.0; 16],
            pressure: [0.0; 16],
            slide: [0.0; 16],
            any_bend: 0.0,
            any_pressure: 0.0,
            any_slide: 0.0,
            wheel: 0.0,
        }
    }

    /// Take one MIDI message (status with its channel).
    pub(super) fn take(&mut self, [status, d1, d2]: [u8; 3]) {
        let ch = (status & 0x0F) as usize;
        match status & 0xF0 {
            0xE0 => {
                let v = ((((d2 as i32) << 7) | d1 as i32) - 8192) as f64 / 8192.0;
                self.bend[ch] = v;
                self.any_bend = v;
            }
            0xD0 => {
                self.pressure[ch] = d1 as f64 / 127.0;
                self.any_pressure = self.pressure[ch];
            }
            0xB0 if d1 == 1 => self.wheel = d2 as f64 / 127.0,
            0xB0 if d1 == 74 => {
                self.slide[ch] = d2 as f64 / 127.0;
                self.any_slide = self.slide[ch];
            }
            // Reset all controllers.
            0xB0 if d1 == 121 => *self = Self::new(self.inst),
            _ => {}
        }
    }

    /// (bend in semitones, pressure, slide) for a note on MIDI channel `ch`.
    pub(super) fn for_note(&self, ch: u8, p: &crate::synth::SynthPatch) -> (f64, f64, f64) {
        let ch = (ch & 15) as usize;
        if p.mpe {
            // Channel 1 is the master: it bends every note; the others their own.
            let own = if ch == 0 { 0.0 } else { self.bend[ch] * 48.0 };
            (
                self.bend[0] * p.bend_range + own,
                self.pressure[ch],
                self.slide[ch],
            )
        } else {
            (
                self.any_bend * p.bend_range,
                self.any_pressure,
                self.any_slide,
            )
        }
    }
}

impl Engine {
    /// A raw MIDI message (controller, pitch bend) to a plugin channel now.
    pub fn live_midi(&mut self, song: &Song, inst: u64, bytes: [u8; 3]) {
        match song.instrument(inst).map(|i| &i.kind) {
            Some(InstrumentKind::Synth { .. }) => {
                let at = match self.ctl.iter().position(|c| c.inst == inst) {
                    Some(i) => i,
                    None if self.ctl.len() < self.ctl.capacity() => {
                        self.ctl.push(LiveCtl::new(inst));
                        self.ctl.len() - 1
                    }
                    None => return,
                };
                self.ctl[at].take(bytes);
            }
            Some(InstrumentKind::Plugin { plugin }) => {
                // Plugins get channel 1, as before MPE reached the synth.
                let bytes = [bytes[0] & 0xF0, bytes[1], bytes[2]];
                if let Some(pl) = self.plugins.iter_mut().find(|p| p.id == plugin.id) {
                    pl.push(crate::plugin::PluginEvent::Midi { at: 0, bytes });
                }
            }
            _ => {}
        }
    }

    /// Hold `target` at `value` until a newer song supersedes it (a fader or
    /// effect knob the UI moved). Never allocates once `reserve` has run; a
    /// full list drops the newest control instead of growing.
    pub fn apply_live_param(&mut self, target: crate::automation::Target, value: f32) {
        if let Some(p) = self.live_params.iter_mut().find(|p| p.target == target) {
            p.value = value;
            return;
        }
        // `reserve` holds `MAX_LIVE_PARAMS`; an offline engine that never
        // reserved grows up to the same count.
        if self.live_params.len() < MAX_LIVE_PARAMS {
            self.live_params.push(LiveParam { target, value });
        }
    }

    /// The live override held for `target`, if any.
    pub fn live_param(&self, target: crate::automation::Target) -> Option<f32> {
        override_of(&[], &self.live_params, target)
    }

    /// Forget every live override (a newer song snapshot carries them). Keeps
    /// the reserved capacity. Stopping the transport does not call this: a
    /// fader moved while stopped still holds when Play is hit.
    pub fn clear_live_params(&mut self) {
        self.live_params.clear();
    }
}
