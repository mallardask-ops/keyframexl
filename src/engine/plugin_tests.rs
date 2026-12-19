use super::*;
use crate::fx::FxSlot;
use crate::plugin::{Instance, PluginEvent, TestGain, TestSynth, share};
use crate::sampler::SamplePreset;
use crate::sequence::{BAR, InstrumentKind, Note, Pattern, PluginRef, STEP, Song};

fn plugin_song() -> (Song, u64, u64) {
    let mut song = Song::default();
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .clear();
    let r = PluginRef {
        id: 9,
        format: "vst3".into(),
        path: "/x.vst3".into(),
        name: "Synth".into(),
        vendor: String::new(),
        state: String::new(),
        outs: vec![],
    };
    let inst = song.add_channel("Synth", InstrumentKind::Plugin { plugin: r });
    let pat = song.patterns[0].id;
    song.add_note(pat, Note::new(inst, STEP, 2 * STEP, 69, 127));
    (song, inst, pat)
}

/// Main pair 0.1, extra pairs 0.2, 0.3, ... (a multi-out drum sampler).
struct TestMulti(usize);

impl crate::plugin::Processor for TestMulti {
    fn process(&mut self, _: &[PluginEvent], io: &mut [f32], _: &crate::plugin::Transport) {
        io.fill(0.1);
    }
    fn extra_pairs(&self) -> usize {
        self.0
    }
    fn process_multi(
        &mut self,
        e: &[PluginEvent],
        io: &mut [f32],
        extra: &mut [f32],
        stride: usize,
        t: &crate::plugin::Transport,
    ) -> usize {
        self.process(e, io, t);
        for k in 0..self.0 {
            extra[k * stride..k * stride + io.len()].fill(0.2 + 0.1 * k as f32);
        }
        self.0
    }
}

/// A plugin that delays its input by `lag` frames and says so; with an
/// `impulse` it adds one sample of that height at its very first frame.
struct Lag {
    ring: std::collections::VecDeque<[f32; 2]>,
    lag: usize,
    impulse: Option<f32>,
}

impl Lag {
    fn new(lag: usize, impulse: Option<f32>) -> Self {
        Self {
            ring: std::iter::repeat_n([0.0; 2], lag).collect(),
            lag,
            impulse,
        }
    }
}

impl crate::plugin::Processor for Lag {
    fn process(&mut self, _: &[PluginEvent], io: &mut [f32], _: &crate::plugin::Transport) {
        for f in io.as_chunks_mut::<2>().0 {
            let mut x = [f[0], f[1]];
            if let Some(v) = self.impulse.take() {
                x = [v, v];
            }
            self.ring.push_back(x);
            let y = self.ring.pop_front().unwrap();
            f[0] = y[0];
            f[1] = y[1];
        }
    }
    fn latency(&self, _: usize) -> usize {
        self.lag
    }
}

/// A steady level on both channels.
struct Dc(f32);

impl crate::plugin::Processor for Dc {
    fn process(&mut self, _: &[PluginEvent], io: &mut [f32], _: &crate::plugin::Transport) {
        io.fill(self.0);
    }
}

#[test]
fn a_sidechained_compressor_ducks_under_a_later_insert() {
    let (mut song, inst, pat) = plugin_song();
    song.instruments.retain(|i| i.id != inst);
    let r = |id, name: &str| PluginRef {
        id,
        format: "vst3".into(),
        path: "/x.vst3".into(),
        name: name.into(),
        vendor: String::new(),
        state: String::new(),
        outs: vec![],
    };
    let pad = song.add_channel(
        "Pad",
        InstrumentKind::Plugin {
            plugin: r(1, "Pad"),
        },
    );
    let kick = song.add_channel(
        "Kick",
        InstrumentKind::Plugin {
            plugin: r(2, "Kick"),
        },
    );
    for (id, t) in [(pad, 1), (kick, 3)] {
        let i = song.instruments.iter_mut().find(|i| i.id == id).unwrap();
        i.mixer = t;
        i.volume = 1.0;
        i.pan = 0.0;
    }
    // The kick keys the pad's compressor but stays out of Master.
    song.mixer[3].to_master = false;
    let mut comp = crate::fx::FxSlot::new(crate::fx::FxKind::Compressor);
    comp.params[0] = -10.0;
    comp.params[1] = 20.0;
    comp.params[2] = 0.1;
    song.mixer[1].fx.push(comp);
    let peak_of_pad = |song: &Song| {
        let mut e = Engine::new(48_000);
        e.adopt_plugin(Instance::new(1, share(Dc(0.2))));
        e.adopt_plugin(Instance::new(2, share(Dc(0.9))));
        render_blocks(&mut e, song, pat, 8);
        e.peaks()[1]
    };
    song.validate().unwrap();
    let alone = peak_of_pad(&song);
    assert!(
        (alone - 0.2).abs() < 1e-3,
        "under the threshold on its own: {alone}"
    );
    song.mixer[1].fx[0].sidechain = Some(3);
    song.validate().unwrap();
    let ducked = peak_of_pad(&song);
    assert!(
        ducked < 0.09,
        "the kick on insert 3 ducks the pad on insert 1: {ducked}"
    );
    // Inserting a track before 3 keeps the key on the kick's insert.
    song.insert_track(2);
    assert_eq!(song.mixer[1].fx[0].sidechain, Some(4));
    song.remove_track(4);
    assert_eq!(
        song.mixer[1].fx[0].sidechain, None,
        "a removed key clears the input"
    );
}

#[test]
fn a_sidechain_that_closes_a_loop_fails_validation() {
    let mut song = Song::default();
    song.mixer[1]
        .sends
        .push(crate::sequence::Send { to: 2, level: 1.0 });
    let mut comp = crate::fx::FxSlot::new(crate::fx::FxKind::Compressor);
    comp.sidechain = Some(2);
    song.mixer[1].fx.push(comp);
    assert!(song.validate().is_err(), "1 -> 2 and 2 keys 1");
    song.mixer[1].sends.clear();
    assert!(song.validate().is_ok());
    song.mixer[1].fx[0].sidechain = Some(1);
    assert!(song.validate().is_err(), "an insert cannot key itself");
    let mut delay = crate::fx::FxSlot::new(crate::fx::FxKind::Delay);
    delay.sidechain = Some(2);
    song.mixer[1].fx = vec![delay];
    assert!(song.validate().is_err(), "a delay has no sidechain input");
}

fn render_blocks(e: &mut Engine, song: &Song, pat: u64, blocks: usize) -> Vec<f32> {
    let mut buf = vec![0.0f32; 256 * 2];
    let mut out = Vec::new();
    let mut at = 0;
    for _ in 0..blocks {
        at = e.process(song, pat, false, at, &mut buf, false);
        out.extend_from_slice(&buf);
    }
    out
}

#[test]
fn built_in_instruments_wait_for_the_slowest_plugin_instrument() {
    let mut song = Song::demo();
    let pat = song.patterns[0].id;
    let plain = render_blocks(&mut Engine::new(48_000), &song, pat, 40);
    let r = PluginRef {
        id: 7,
        format: "vst3".into(),
        path: "/x.vst3".into(),
        name: "Late".into(),
        vendor: String::new(),
        state: String::new(),
        outs: vec![],
    };
    song.add_channel("Late", InstrumentKind::Plugin { plugin: r });
    let mut e = Engine::new(48_000);
    e.adopt_plugin(Instance::new(7, share(Lag::new(300, None))));
    let late = render_blocks(&mut e, &song, pat, 40);
    assert_eq!(e.latency(), 300);
    assert!(plain.iter().any(|x| x.abs() > 0.05), "the demo plays");
    for i in 0..plain.len() - 600 {
        assert!(
            (late[i + 600] - plain[i]).abs() < 1e-6,
            "sample {i}: built-ins shifted by the plugin's 300 frames"
        );
    }
    assert!(late[..600].iter().all(|x| *x == 0.0));
}

#[test]
fn a_slow_effects_dry_signal_waits_for_it_and_other_inserts_line_up() {
    let (mut song, inst, pat) = plugin_song();
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .clear();
    // Two instruments that each make one click at their first frame:
    // A on insert 1 through a 100-frame effect at 50% mix, B on insert 2.
    let r = |id, name: &str| PluginRef {
        id,
        format: "vst3".into(),
        path: "/x.vst3".into(),
        name: name.into(),
        vendor: String::new(),
        state: String::new(),
        outs: vec![],
    };
    song.instruments.retain(|i| i.id != inst);
    let a = song.add_channel("A", InstrumentKind::Plugin { plugin: r(1, "A") });
    let b = song.add_channel("B", InstrumentKind::Plugin { plugin: r(2, "B") });
    for (id, t) in [(a, 1), (b, 2)] {
        song.instruments
            .iter_mut()
            .find(|i| i.id == id)
            .unwrap()
            .mixer = t;
    }
    let mut slot = crate::fx::FxSlot::plugin(r(3, "Delay"));
    slot.mix = 0.5;
    song.mixer[1].fx.push(slot);
    song.validate().unwrap();
    let mut e = Engine::new(48_000);
    e.adopt_plugin(Instance::new(1, share(Lag::new(0, Some(0.25)))));
    e.adopt_plugin(Instance::new(2, share(Lag::new(0, Some(0.25)))));
    e.adopt_plugin(Instance::new(3, share(Lag::new(100, None))));
    let out = render_blocks(&mut e, &song, pat, 4);
    let hits: Vec<(usize, f32)> = out
        .chunks(2)
        .enumerate()
        .filter(|(_, f)| f[0].abs() > 1e-6)
        .map(|(i, f)| (i, f[0]))
        .collect();
    // Without PDC: A's dry half at 0, its wet half at 100, B at 0.
    assert_eq!(hits.len(), 1, "one click, everything lined up: {hits:?}");
    assert_eq!(hits[0].0, 100);
    assert!(
        (hits[0].1 - 0.5).abs() < 1e-5,
        "A (dry + wet halves) plus B: {}",
        hits[0].1
    );
}

/// A sidechain-only plugin effect: plays its key, silence without one.
struct KeyEcho;
impl crate::plugin::Processor for KeyEcho {
    fn process(
        &mut self,
        _: &[crate::plugin::PluginEvent],
        io: &mut [f32],
        _: &crate::plugin::Transport,
    ) {
        io.fill(0.0);
    }
    fn process_keyed(
        &mut self,
        _: &[crate::plugin::PluginEvent],
        io: &mut [f32],
        key: &[f32],
        _: &crate::plugin::Transport,
    ) {
        io.copy_from_slice(key);
    }
}

#[test]
fn a_plugin_effect_hears_another_insert_on_its_sidechain_input() {
    let (mut song, inst, pat) = plugin_song();
    song.instruments.retain(|i| i.id != inst);
    let r = |id, name: &str| PluginRef {
        id,
        format: "vst3".into(),
        path: "/x.vst3".into(),
        name: name.into(),
        vendor: String::new(),
        state: String::new(),
        outs: vec![],
    };
    let pad = song.add_channel(
        "Pad",
        InstrumentKind::Plugin {
            plugin: r(1, "Pad"),
        },
    );
    let kick = song.add_channel(
        "Kick",
        InstrumentKind::Plugin {
            plugin: r(2, "Kick"),
        },
    );
    for (id, t) in [(pad, 1), (kick, 3)] {
        let i = song.instruments.iter_mut().find(|i| i.id == id).unwrap();
        i.mixer = t;
        i.volume = 1.0;
        i.pan = 0.0;
    }
    song.mixer[3].to_master = false;
    song.mixer[1]
        .fx
        .push(crate::fx::FxSlot::plugin(r(3, "Gate")));
    let peak_of_pad = |song: &Song| {
        let mut e = Engine::new(48_000);
        e.adopt_plugin(Instance::new(1, share(Dc(0.2))));
        e.adopt_plugin(Instance::new(2, share(Dc(0.7))));
        e.adopt_plugin(Instance::new(3, share(KeyEcho)));
        render_blocks(&mut e, song, pat, 4);
        e.peaks()[1]
    };
    song.validate().unwrap();
    assert_eq!(peak_of_pad(&song), 0.0, "no key: the effect hears nothing");
    song.mixer[1].fx[0].sidechain = Some(3);
    song.validate().expect("a plugin slot takes a sidechain");
    let keyed = peak_of_pad(&song);
    assert!(
        (keyed - 0.7).abs() < 1e-3,
        "insert 3 (mixed later in index order) reached the plugin: {keyed}"
    );
}

#[test]
fn multi_out_pairs_reach_their_mixer_tracks_and_the_rest_joins_the_main_one() {
    let (mut song, inst, pat) = plugin_song();
    let i = song.instruments.iter_mut().find(|i| i.id == inst).unwrap();
    i.mixer = 1;
    if let InstrumentKind::Plugin { plugin } = &mut i.kind {
        plugin.outs = vec![3, 0];
    }
    song.validate().unwrap();
    let mut e = Engine::new(48_000);
    e.adopt_plugin(Instance::new(9, share(TestMulti(3))));
    let mut buf = vec![0.0f32; 256 * 2];
    e.process(&song, pat, false, 0, &mut buf, true);
    let p = e.peaks();
    assert!((p[3] - 0.2).abs() < 1e-4, "pair 3-4 on insert 3: {}", p[3]);
    // Main 0.1, the unrouted (0) and the unlisted pair 0.3 + 0.4 stay on the channel's insert.
    assert!((p[1] - 0.8).abs() < 1e-4, "the rest on insert 1: {}", p[1]);
    // Inserting a track before insert 3 keeps the route on the same track.
    song.insert_track(2);
    assert_eq!(
        song.instrument(inst).unwrap().plugin().unwrap().outs,
        vec![4, 0]
    );
    song.remove_track(4);
    assert_eq!(
        song.instrument(inst).unwrap().plugin().unwrap().outs,
        vec![0, 0],
        "a removed track's pair goes back to the channel"
    );
}

#[test]
fn plugin_notes_arrive_on_their_frame_and_end_after_their_length() {
    let (song, _, pat) = plugin_song();
    let synth = TestSynth::default();
    let seen = synth.seen.clone();
    let mut e = Engine::new(48_000);
    assert!(e.adopt_plugin(Instance::new(9, share(synth))).is_none());
    let mut buf = vec![0.0f32; 512 * 2];
    let mut at = 0;
    let mut peak = 0.0f32;
    for _ in 0..40 {
        at = e.process(&song, pat, false, at, &mut buf, true);
        peak = peak.max(buf.iter().fold(0.0, |m, x| m.max(x.abs())));
    }
    let sps = crate::sequence::seconds_per_step(song.tempo) * 48_000.0;
    let ev = seen.lock().unwrap().clone();
    let on = ev
        .iter()
        .position(|e| matches!(e, PluginEvent::NoteOn { pitch: 69, .. }))
        .expect("note on");
    let off = ev
        .iter()
        .position(|e| matches!(e, PluginEvent::NoteOff { pitch: 69, .. }))
        .expect("note off");
    assert!(on < off);
    // Note on at step 1 = frame sps: block sps / 512, offset sps % 512.
    assert_eq!(ev[on].at() as u64, (sps.ceil() as u64) % 512);
    assert!(peak > 0.1, "the plugin's sound reaches the output: {peak}");
}

#[test]
fn live_notes_hold_until_released_and_stop_ends_sequenced_notes() {
    let (song, inst, _) = plugin_song();
    let synth = TestSynth::default();
    let seen = synth.seen.clone();
    let mut e = Engine::new(48_000);
    e.adopt_plugin(Instance::new(9, share(synth)));
    let mut buf = vec![0.0f32; 256 * 2];
    e.live_on(&song, 1, inst, 60, 100);
    assert!(e.busy());
    for _ in 0..4 {
        e.process_live(&song, &mut buf);
    }
    assert!(
        buf.iter().any(|x| x.abs() > 0.01),
        "held live note sounds while stopped"
    );
    e.live_off(1);
    e.process_live(&song, &mut buf);
    let ev = seen.lock().unwrap().clone();
    assert_eq!(
        ev.first(),
        Some(&PluginEvent::NoteOn {
            at: 0,
            pitch: 60,
            velocity: 100
        })
    );
    assert_eq!(ev.last(), Some(&PluginEvent::NoteOff { at: 0, pitch: 60 }));
    assert!(e.take_plugin(9).is_some());
    assert!(e.take_plugin(9).is_none());
}

#[test]
fn panic_ends_held_live_plugin_notes_and_sends_reset_controllers() {
    let (song, inst, _) = plugin_song();
    let synth = TestSynth::default();
    let seen = synth.seen.clone();
    let mut e = Engine::new(48_000);
    e.adopt_plugin(Instance::new(9, share(synth)));
    let mut buf = vec![0.0f32; 256 * 2];
    e.live_on(&song, 1, inst, 60, 100);
    for _ in 0..4 {
        e.process_live(&song, &mut buf);
    }
    assert!(
        buf.iter().any(|x| x.abs() > 0.01),
        "held live note sounds before panic"
    );
    e.panic();
    assert_eq!(e.active_voices(), 0);
    // One block delivers the note-off and the reset controllers.
    e.process_live(&song, &mut buf);
    assert!(buf.iter().all(|x| *x == 0.0), "silent after panic");
    let ev = seen.lock().unwrap().clone();
    assert!(
        ev.contains(&PluginEvent::NoteOff { at: 0, pitch: 60 }),
        "panic ends the held live note: {ev:?}"
    );
    for cc in [64u8, 120, 121, 123] {
        assert!(
            ev.iter()
                .any(|e| matches!(e, PluginEvent::Midi { bytes, .. } if *bytes == [0xB0, cc, 0])),
            "panic sends CC {cc} (sustain/reset/all-notes-off): {ev:?}"
        );
    }
}

#[test]
fn native_fl_pitch_follows_successive_slides_and_resets_on_the_next_note() {
    let (mut song, inst, pat) = plugin_song();
    let i = song.instruments.iter_mut().find(|i| i.id == inst).unwrap();
    let InstrumentKind::Plugin { plugin } = &mut i.kind else {
        unreachable!()
    };
    plugin.format = "fl-native".into();
    std::sync::Arc::make_mut(&mut song.patterns[0]).slides =
        [(STEP + STEP / 3, STEP / 3, 71), (STEP + STEP, STEP / 3, 68)]
            .map(|(start, length, target)| crate::sequence::Glide {
                start,
                length,
                target,
                instrument: inst,
                group: 0,
            })
            .to_vec();
    song.add_note(pat, Note::new(inst, 3 * STEP, STEP, 72, 100));
    let synth = TestSynth::default();
    let seen = synth.seen.clone();
    let mut engine = Engine::new(48_000);
    engine.adopt_plugin(Instance::new(9, share(synth)));
    let mut buf = [0.0; 512 * 2];
    let mut pos = 0;
    for _ in 0..40 {
        pos = engine.process(&song, pat, false, pos, &mut buf, false);
    }
    let events = seen.lock().unwrap();
    let pitch: Vec<_> = events
        .iter()
        .filter_map(|e| match *e {
            PluginEvent::Midi {
                bytes: [crate::plugin::FL_PITCH, lsb, msb],
                ..
            } => Some(i32::from(msb) * 128 + i32::from(lsb) - 8192),
            _ => None,
        })
        .collect();
    let first = pitch.iter().position(|&c| c == 200).unwrap();
    let second = pitch.iter().position(|&c| c == -100).unwrap();
    assert!(first < second);
    assert!(pitch[..first].iter().any(|c| (0..200).contains(c)));
    assert_eq!(pitch.last(), Some(&0));
}

#[test]
fn effect_plugin_runs_in_its_slot_with_the_slot_mix() {
    let mut song = Song::demo();
    let pat = song.patterns[0].id;
    let r = PluginRef {
        id: 4,
        format: "vst3".into(),
        path: "/fx.vst3".into(),
        name: "Half".into(),
        vendor: String::new(),
        state: String::new(),
        outs: vec![],
    };
    let render = |song: &Song| {
        let mut e = Engine::new(48_000);
        e.adopt_plugin(Instance::new(4, share(TestGain(0.5))));
        let mut buf = vec![0.0f32; 512 * 2];
        let mut out = Vec::new();
        let mut at = 0;
        for _ in 0..200 {
            at = e.process(song, pat, false, at, &mut buf, true);
            out.extend_from_slice(&buf);
        }
        out.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    };
    let dry = render(&song);
    assert!(dry > 0.05, "the demo channels play: {dry}");
    song.mixer[0].fx.push(FxSlot::plugin(r));
    song.validate().unwrap();
    let half = render(&song);
    assert!(
        (half / dry - 0.5).abs() < 0.01,
        "plugin gain on Master: {dry} → {half}"
    );
    song.mixer[0].fx[0].mix = 0.5;
    let blend = render(&song);
    assert!(
        (blend / dry - 0.75).abs() < 0.01,
        "slot mix blends dry and wet: {blend}"
    );
}

#[test]
fn audio_clip_plays_seeks_mid_clip_and_slices_cleanly() {
    let rate = 48_000u32;
    // 4 seconds (2 bars at 120 BPM): first half left=+0.5, second half right=-0.5.
    let half = (rate * 2) as usize;
    let mut frames = vec![[0.5f32, 0.0]; half];
    frames.extend(vec![[0.0f32, -0.5]; half]);
    let preset = SamplePreset::from_sample("Track", rate, frames);

    let mut song = Song::default();
    song.tempo = 120.0;
    let (inst_id, pat_id, clip_idx) = song.add_audio_clip("Track", preset, 0, 0).unwrap();
    song.validate().unwrap();
    assert_eq!(song.pattern(pat_id).unwrap().audio_clip, Some(inst_id));

    // 1. Song mode from bar 1 (frame 0): hears left=+0.5.
    let mut e = Engine::new(rate);
    let mut buf = vec![0.0f32; 512 * 2];
    e.process(&song, pat_id, true, 0, &mut buf, true);
    let l1 = buf[400 * 2];
    let r1 = buf[400 * 2 + 1];
    assert!(l1 > 0.4, "expected left signal at start, got {l1}");
    assert!(r1.abs() < 0.01, "expected right silent at start, got {r1}");

    // 2. Seeking directly into bar 2 (mid-clip, 2.0 s = 96_000 frames) hears right=-0.5!
    let mut e_seek = Engine::new(rate);
    e_seek.process(&song, pat_id, true, half as u64 + 256, &mut buf, true);
    let l2 = buf[200 * 2];
    let r2 = buf[200 * 2 + 1];
    assert!(
        l2.abs() < 0.01,
        "expected left silent at mid-clip, got {l2}"
    );
    assert!(
        r2 < -0.4,
        "expected right signal at mid-clip seek, got {r2}"
    );

    // 3. Sliced clip (offset = 1 BAR = 2.0 s) starting at bar 1 plays second half!
    song.clips[clip_idx].offset = BAR;
    song.clips[clip_idx].length = Some(BAR);
    let mut e_slice = Engine::new(rate);
    e_slice.process(&song, pat_id, true, 0, &mut buf, true);
    let l3 = buf[400 * 2];
    let r3 = buf[400 * 2 + 1];
    assert!(l3.abs() < 0.01, "sliced clip skips first half, got {l3}");
    assert!(r3 < -0.4, "sliced clip plays second half, got {r3}");

    // 4. Removing the channel cleanly removes its audio-clip pattern and clips.
    song.remove_instrument(inst_id).unwrap();
    song.validate().unwrap();
    assert!(song.clips.is_empty());
    assert!(!song.patterns.iter().any(|p| p.id == pat_id));
}

#[test]
fn switching_pattern_in_song_mode_keeps_voices_ringing() {
    let rate = 48_000u32;
    let mut song = Song::default();
    let inst_id = song.instruments[3].id;
    song.add_note(1, Note::new(inst_id, 0, BAR, 60, 110));
    song.patterns.push(Pattern::new(2, "Pattern 2").into());
    song.clips = vec![crate::sequence::Clip::new(1, 0, 0)];

    let mut e = Engine::new(rate);
    let mut buf = vec![0.0f32; 512 * 2];
    // Start playing in Song mode while pattern 1 is selected in the UI.
    e.process(&song, 1, true, 0, &mut buf, true);
    let voices_before = e.active_voices();
    assert!(voices_before > 0, "note should be ringing");

    // Scroll/switch UI pattern to pattern 2 while Song mode continues playing.
    e.process(&song, 2, true, 512, &mut buf, true);
    assert_eq!(
        e.active_voices(),
        voices_before,
        "switching UI pattern in Song mode must not kill active voices"
    );
    let peak = buf.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.01, "song audio must stay continuous, got {peak}");
}
