use super::channels::{FlpChannel, FlpVst};
use super::report::FlpReport;
use crate::fx::{FxKind, FxSlot};
use crate::sequence::{FX_SLOTS, FlMixerSlot, FlPluginState, MixerTrack, PluginRef, Send, Song};
use std::collections::BTreeMap;

/// A mixer insert of the FL project (0 = Master).
#[derive(Debug, Clone, Default)]
pub struct FlpInsert {
    pub index: u32,
    pub name: String,
    pub enabled: bool,
    pub bypass_effects: bool,
    /// FL's fader 0..16000 (12800 = 0 dB) and pan -6400..6400.
    pub volume: Option<i32>,
    pub pan: Option<i32>,
    /// Byte `t` = 1: this insert feeds insert `t` (0 = Master).
    pub routes: Vec<u8>,
    /// Send level to insert `t`, 0..12800 (12800 = unity), when not unity.
    pub levels: BTreeMap<u32, i32>,
    pub slots: Vec<FlpSlot>,
    /// The insert's own EQ (raw): gains low/mid/high (0.01 dB), frequencies
    /// (0..65536), bandwidths. `None`: FL's defaults.
    pub eq: Option<[i32; 9]>,
    /// Stereo separation -64..64 (+64 = mono).
    pub sep: Option<i32>,
}

/// An effect in an insert slot.
#[derive(Debug, Clone, Default)]
pub struct FlpSlot {
    pub slot: u32,
    /// FL's own plugin name ("Fruity Reeverb 2", "Fruity Wrapper" for VST).
    pub plugin: String,
    pub name: String,
    pub vst: Option<FlpVst>,
    pub enabled: bool,
    pub mix: f32,
    /// The plugin's saved settings.
    pub data: Vec<u8>,
}

/// The built-in effect nearest to one of FL's own; `None` when there is none.
pub fn native_effect(fl: &str) -> Option<FxKind> {
    let n = fl.to_lowercase();
    let has = |w: &[&str]| w.iter().any(|x| n.contains(x));
    Some(if has(&["parametric eq"]) {
        FxKind::ParamEq
    } else if has(&["7 band eq", "fruity eq"]) {
        FxKind::Eq
    } else if has(&["soundgoodizer"]) {
        // The same four profiles and one big knob as Bloom.
        FxKind::Bloom
    } else if has(&["multiband comp", "maximus"]) {
        FxKind::Multiband
    } else if has(&["limiter"]) {
        FxKind::Limiter
    } else if has(&["compressor"]) {
        FxKind::Compressor
    } else if has(&["convolver"]) {
        FxKind::Convolution
    } else if n == "fruity reeverb 2" {
        FxKind::RoomReverb
    } else if has(&["reeverb", "reverb", "luxeverb"]) {
        FxKind::Reverb
    } else if matches!(n.as_str(), "fruity delay 2" | "fruity delay bank") {
        FxKind::StereoDelay
    } else if has(&["delay"]) {
        FxKind::Delay
    } else if has(&["hyper chorus"]) {
        FxKind::HyperChorus
    } else if has(&["chorus", "flang"]) {
        FxKind::Chorus
    } else if has(&["phaser"]) {
        FxKind::Phaser
    } else if has(&["vocodex", "vocoder"]) {
        FxKind::Vocoder
    } else if has(&["squeeze"]) {
        FxKind::Squeeze
    } else if has(&["gross beat"]) {
        FxKind::Time
    } else if has(&["stereo shaper"]) {
        FxKind::StereoShaper
    } else if has(&["balance", "panomatic"]) {
        FxKind::Balance
    } else if has(&["stereo", "spreader"]) {
        FxKind::Stereo
    } else if has(&["transient processor"]) {
        FxKind::Transient
    } else if has(&["waveshaper"]) {
        FxKind::Wavefolder
    } else if n == "fruity soft clipper" {
        FxKind::SoftClipper
    } else if has(&["overdrive", "fast dist", "soft clipper", "distructor"]) {
        FxKind::Drive
    } else if has(&["filter", "philter", "fast lp"]) {
        FxKind::Filter
    } else {
        return None;
    })
}

/// FL's inserts become the mixer: names, faders, pans, routing, effects. The
/// mixer grows to the last insert in use (FL has 125; KeyFrameXL keeps 16
/// unless more are needed). Channels play into the insert FL gave them.
pub(super) type MixerSlotMap = BTreeMap<(u32, u32), (usize, f32)>;

pub(super) fn build_mixer(
    song: &mut Song,
    channels: &[FlpChannel],
    inserts: &[FlpInsert],
    automated: u32,
    eq_automated: &[u32],
    report: &mut FlpReport,
) -> MixerSlotMap {
    // (insert, FL slot) → our slot index and its internal wet level.
    let mut placed = BTreeMap::new();
    if inserts.is_empty() {
        return placed;
    }
    let used = |i: &FlpInsert| {
        !i.name.is_empty()
            || !i.slots.is_empty()
            || i.volume.is_some_and(|v| v != 12800)
            || i.pan.is_some_and(|p| p != 0)
            || i.routes.iter().skip(1).any(|r| *r != 0)
    };
    let last_insert = inserts
        .iter()
        .filter(|i| i.index > 0 && i.index < 126 && used(i))
        .map(|i| i.index)
        .max()
        .unwrap_or(0);
    let last_channel = channels
        .iter()
        .filter_map(|c| c.insert)
        .filter(|i| *i < 126)
        .max()
        .unwrap_or(0);
    // Inserts that only receive a send count too.
    let last_target = inserts
        .iter()
        .filter(|i| used(i))
        .flat_map(|i| {
            i.routes
                .iter()
                .enumerate()
                .skip(1)
                .filter(|(_, r)| **r != 0)
                .map(|(t, _)| t as u32)
        })
        .filter(|t| *t < 126)
        .max()
        .unwrap_or(0);
    let len = (last_insert
        .max(last_channel)
        .max(last_target)
        .max(automated.min(125)) as usize
        + 1)
    .clamp(crate::sequence::INSERTS + 1, 126);
    song.mixer = crate::sequence::default_mixer();
    while song.mixer.len() < len {
        let n = song.mixer.len();
        song.mixer.push(MixerTrack::new(&format!("Insert {n}")));
    }
    for ins in inserts.iter().filter(|i| (i.index as usize) < len) {
        let t = &mut song.mixer[ins.index as usize];
        if !ins.name.is_empty() {
            t.name = ins.name.clone();
        }
        if let Some(v) = ins.volume {
            t.volume = fl_fader(v as f32);
        }
        if let Some(p) = ins.pan {
            t.pan = (p as f32 / 6400.0).clamp(-1.0, 1.0);
        }
        t.muted = !ins.enabled;
        t.fl_slots = ins
            .slots
            .iter()
            .map(|s| FlMixerSlot {
                index: s.slot,
                enabled: s.enabled,
                mix: s.mix,
                plugin: FlPluginState::new(&s.plugin, &s.data),
            })
            .collect();
        for s in &ins.slots {
            if s.slot as usize >= FX_SLOTS || t.fx.len() >= FX_SLOTS {
                continue;
            }
            let mut after = Vec::new();
            let fx = match (&s.vst, native_effect(&s.plugin)) {
                (Some(v), _) => {
                    // Resolved against the scanned plugins by the program (it
                    // knows them); the Windows path marks it as not yet found.
                    let mut plugin = PluginRef {
                        id: mixer_key(ins.index, t.fx.len()),
                        format: if v.vst3 { "vst3" } else { "vst2" }.into(),
                        path: v.path.clone(),
                        name: v.name.clone(),
                        vendor: v.vendor.clone(),
                        state: String::new(),
                        outs: vec![],
                    };
                    plugin.set_state(&v.state);
                    let mut fx = FxSlot::plugin(plugin);
                    fx.enabled = s.enabled && !ins.bypass_effects;
                    fx
                }
                (None, Some(_)) => {
                    let Some((mut fx, converted, extra)) =
                        crate::flp_fx::stand_in(&s.plugin, &s.data, &mut report.effect_notes)
                    else {
                        continue;
                    };
                    after = extra;
                    // Settings carried over: plays as in FL; otherwise off,
                    // our defaults would colour the sound.
                    if converted {
                        report.converted_effects += 1;
                        fx.enabled = s.enabled && !ins.bypass_effects;
                    } else {
                        report.stand_in_effects += 1;
                        report.stand_in_names.push(s.plugin.clone());
                        fx.enabled = false;
                    }
                    fx
                }
                (None, None) => {
                    report.skipped_effects.push(s.plugin.clone());
                    continue;
                }
            };
            placed.insert((ins.index, s.slot), (t.fx.len(), fx.mix));
            let on = fx.enabled;
            t.fx.push(FxSlot {
                mix: s.mix * fx.mix,
                ..fx
            });
            for f in after.drain(..) {
                if t.fx.len() >= FX_SLOTS {
                    report.effect_notes.push(format!(
                        "{}: no free slot for {}'s pass filter",
                        t.name, s.plugin
                    ));
                    break;
                }
                t.fx.push(FxSlot {
                    enabled: on,
                    mix: s.mix,
                    ..f
                });
            }
        }
        // FL's insert EQ (after the effects, before the fader): our
        // three-band EQ, when FL's has any gain.
        let eq = ins
            .eq
            .unwrap_or([0, 0, 0, 5777, 33145, 55825, 17500, 17500, 17500]);
        let default_freqs = eq[3..6] == [5777, 33145, 55825];
        if let Some(sep) = ins.sep {
            // FL: fully right (+64) = mono; ours: -1 = mono.
            t.sep = (-(sep as f32) / 64.0).clamp(-1.0, 1.0);
        }
        if default_freqs && !eq_automated.contains(&ins.index) {
            // FL's strip EQ at its usual bands: the strip EQ here.
            for b in 0..3 {
                t.eq[b] = (eq[b] as f32 / 100.0)
                    .clamp(-crate::sequence::EQ_RANGE, crate::sequence::EQ_RANGE);
            }
            if eq[..3].iter().any(|g| *g != 0) {
                report.insert_eqs += 1;
            }
        } else if eq[..3].iter().any(|g| *g != 0) || eq_automated.contains(&ins.index) {
            if t.fx.len() < FX_SLOTS {
                placed.insert((ins.index, INSERT_EQ_SLOT), (t.fx.len(), 1.0));
                t.fx.push(insert_eq(&eq));
                report.insert_eqs += 1;
            } else {
                report
                    .effect_notes
                    .push(format!("{}: no free slot for its insert EQ", t.name));
            }
        }
    }
    // Routing after every insert exists: master, then sends (no loops).
    for ins in inserts
        .iter()
        .filter(|i| i.index > 0 && (i.index as usize) < len && i.routes.len() > 1)
    {
        let i = ins.index as usize;
        song.mixer[i].to_master = ins.routes[0] != 0;
        song.mixer[i].sends.clear();
        for (to, _) in ins
            .routes
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(to, r)| **r != 0 && *to < len && *to != i)
        {
            if crate::sequence::route_would_loop(&song.mixer, i, to) {
                continue;
            }
            let level = ins
                .levels
                .get(&(to as u32))
                .map_or(1.0, |l| (*l as f32 / 12800.0).clamp(0.0, 1.0));
            song.mixer[i].sends.push(Send {
                to: to as u16,
                level,
            });
        }
    }
    for c in channels {
        if let (Some(id), Some(ins)) = (c.instrument, c.insert)
            && (ins as usize) < len
            && let Some(inst) = song.instruments.iter_mut().find(|i| i.id == id)
        {
            inst.mixer = ins as u16;
        }
    }
    placed
}

/// `placed` key of an insert's own EQ.
pub(super) const INSERT_EQ_SLOT: u32 = 1000;

/// FL's mixer EQ frequency (0..65536) in Hz: 10 · 1600^√x (DawVert);
/// FL's defaults land on 90 Hz, 1.9 kHz and 9.1 kHz.
pub(super) fn insert_eq_freq(raw: f32) -> f32 {
    10.0 * 1600f32.powf((raw / 65536.0).clamp(0.0, 1.0).sqrt())
}

/// Our EQ for FL's insert EQ (raw values as `FlpInsert::eq`). FL's band
/// width has no known scale: the mid band's Q follows it around 1 at FL's
/// default.
fn insert_eq(eq: &[i32; 9]) -> FxSlot {
    let mut fx = FxSlot::new(FxKind::Eq);
    let spec = FxKind::Eq.params();
    let mut set = |i: usize, v: f32| fx.params[i] = v.clamp(spec[i].min, spec[i].max);
    set(0, insert_eq_freq(eq[3] as f32));
    set(1, eq[0] as f32 / 100.0);
    set(2, insert_eq_freq(eq[4] as f32));
    set(3, eq[1] as f32 / 100.0);
    set(4, 17500.0 / eq[7].max(1) as f32);
    set(5, insert_eq_freq(eq[5] as f32));
    set(6, eq[2] as f32 / 100.0);
    fx
}

/// Plugin ids the import gives hosted plugins before the program has found
/// them; `resolve_plugin_keys` swaps in the real ids.
pub const PLUGIN_KEY: u64 = 1 << 62;

/// The placeholder id of a VST effect: insert and its place in our list.
pub fn mixer_key(insert: u32, index: usize) -> u64 {
    PLUGIN_KEY | 1 << 40 | (insert as u64) << 8 | index as u64
}

/// The placeholder id of a VST channel's plugin (FL channel index).
pub fn channel_key(channel: u32) -> u64 {
    PLUGIN_KEY | channel as u64
}

/// Point automation of hosted plugins at their real ids (`ids`: placeholder →
/// id). Automation of plugins that were not found is removed with its clips;
/// the names of those clips come back.
pub fn resolve_plugin_keys(song: &mut Song, ids: &BTreeMap<u64, u64>) -> Vec<String> {
    use crate::automation::Target;
    let mut gone = Vec::new();
    for p in song
        .patterns
        .iter_mut()
        .filter(|p| p.automation.is_some())
        .map(std::sync::Arc::make_mut)
    {
        if let Some(env) = &mut p.automation
            && let Target::PluginParam { plugin, .. } = &mut env.target
            && *plugin & PLUGIN_KEY != 0
        {
            match ids.get(plugin) {
                Some(id) => *plugin = *id,
                None => gone.push((p.id, p.name.clone())),
            }
        }
    }
    song.patterns
        .retain(|p| !gone.iter().any(|(id, _)| *id == p.id));
    song.clips
        .retain(|c| !gone.iter().any(|(id, _)| *id == c.pattern));
    gone.into_iter().map(|(_, n)| n).collect()
}

/// FL's mixer fader (raw 0..16000, 12800 = 0 dB) as our gain.
pub(super) fn fl_fader(raw: f32) -> f32 {
    let k = crate::sequence::FADER_MAX.ln() / 1.25f32.ln();
    (raw.max(0.0) / 12800.0)
        .powf(k)
        .min(crate::sequence::FADER_MAX)
}
