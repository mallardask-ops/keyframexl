use super::automation::{SMOOTH_TAU_SEC, smooth_alpha};
use super::voices::{Source, Voice};
use super::*;
use crate::sampler::{
    Adsr, FilterKind, LoopMode, PlayMode, Program, SamplePreset, Zone, ZoneParams,
};
use crate::sequence::{
    BAR, Instrument, InstrumentKind, Note, Pattern, Song, loop_bounds, loop_frames,
    seconds_per_step, wrap_frame,
};
use std::sync::Arc;

const RATE: u32 = 48_000;

/// A song whose Bass channel (id 4) plays one zone made of `frames`.
fn song_with(frames: Vec<[f32; 2]>, setup: impl FnOnce(&mut Zone, &mut Program)) -> Song {
    let end = frames.len();
    let mut zone = Zone {
        stretch: Default::default(),
        slices: vec![],
        stretched: None,
        fade_in: 0,
        fade_out: 0,
        name: "test".into(),
        root: 60,
        low: 0,
        high: 127,
        low_velocity: 1,
        high_velocity: 127,
        sample_rate: RATE,
        frames: Arc::new(frames),
        offset: 0,
        end,
        loop_mode: LoopMode::None,
        loop_start: 0,
        loop_end: end,
        adsr: Adsr {
            attack: 0.0,
            release: 0.0,
            ..Adsr::default()
        },
        gain: 1.0,
        pan: 0.0,
        tune_cents: 0.0,
        velocity_tracking: 0.0,
        params: ZoneParams::default(),
    };
    let mut program = Program::default();
    setup(&mut zone, &mut program);
    let preset = SamplePreset {
        name: "t".into(),
        program,
        zones: vec![zone],
        original_dwp: std::sync::Arc::new(vec![]),
        report: String::new(),
    };
    preset.validate().unwrap();
    let mut song = Song::default();
    song.set_sampler_preset(4, preset).unwrap();
    song
}

fn note(start: i64, length: i64, pitch: u8) -> Note {
    Note::new(
        4,
        start * crate::sequence::STEP,
        length * crate::sequence::STEP,
        pitch,
        100,
    )
}

fn energy(v: &[[f32; 2]]) -> f64 {
    v.iter().map(|s| (s[0] * s[0] + s[1] * s[1]) as f64).sum()
}

#[test]
fn a_channel_reads_playing_then_ringing_then_silent() {
    // A long sample with a 0.3 s release on Bass (id 4).
    let song = song_with(vec![[0.5; 2]; RATE as usize * 4], |z, _| {
        z.adsr.release = 0.3
    });
    let bass = song.instruments.iter().position(|i| i.id == 4).unwrap();
    let mut e = Engine::new(RATE);
    let mut buf = vec![0.0f32; 512 * 2];
    let mut act = [0u8; 16];
    e.live_on(&song, 1, 4, 60, 100);
    e.process_live(&song, &mut buf);
    e.channel_activity(&song, &mut act);
    assert_eq!(act[bass], 2, "the key is down: playing");
    assert!(
        act.iter().enumerate().all(|(i, a)| i == bass || *a == 0),
        "other channels are silent"
    );
    e.live_off(1);
    e.process_live(&song, &mut buf);
    e.channel_activity(&song, &mut act);
    assert_eq!(act[bass], 1, "released: the tail rings");
    for _ in 0..(RATE as usize / 512) {
        e.process_live(&song, &mut buf);
    }
    e.channel_activity(&song, &mut act);
    assert_eq!(act[bass], 0, "the release is over");
}

#[test]
fn panic_silences_a_held_voice_at_once() {
    let song = song_with(vec![[0.5; 2]; RATE as usize * 2], |_, _| {});
    let mut e = Engine::new(RATE);
    let mut buf = vec![0.0f32; 512 * 2];
    e.live_on(&song, 1, 4, 60, 100);
    e.process_live(&song, &mut buf);
    assert!(
        buf.iter().any(|x| x.abs() > 0.01),
        "held note sounds before panic"
    );
    e.panic();
    assert_eq!(e.active_voices(), 0, "no voice survives panic");
    assert!(!e.busy(), "nothing left to render after panic");
    e.process_live(&song, &mut buf);
    assert!(buf.iter().all(|x| *x == 0.0), "the next block is silent");
}

#[test]
fn panic_flushes_mixer_effect_tails_a_plain_stop_lets_ring() {
    let mut song = held_tone_song();
    let mut delay = crate::fx::FxSlot::new(crate::fx::FxKind::Delay);
    delay.params[0] = 1.0; // one step: 125 ms at 120 BPM
    delay.params[2] = 0.0; // no ping-pong
    delay.params[4] = 100.0; // wet only, so the tail is the whole sound
    delay.params[5] = 0.0;
    song.mixer[0].fx.push(delay);
    let mut buf = vec![0.0f32; 512 * 2];
    let feed = |e: &mut Engine, buf: &mut [f32]| {
        e.live_on(&song, 1, 4, 60, 100);
        for _ in 0..40 {
            e.process_live(&song, buf);
        }
    };

    // Control: a plain stop cuts the voice but the delay tail rings on.
    let mut stopped = Engine::new(RATE);
    feed(&mut stopped, &mut buf);
    stopped.stop();
    stopped.process_live(&song, &mut buf);
    let ringing = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(ringing > 0.01, "delay tail rings after stop: {ringing}");

    // Panic: the tail is forgotten, so the next block is silent.
    let mut hushed = Engine::new(RATE);
    feed(&mut hushed, &mut buf);
    hushed.panic();
    assert_eq!(hushed.active_voices(), 0);
    hushed.process_live(&song, &mut buf);
    assert!(
        buf.iter().all(|x| *x == 0.0),
        "the next block after panic is silent"
    );
}

/// How long a one-shot plays (frames above a small level) and its pitch.
fn sounding(f: &[[f32; 2]]) -> (usize, f32) {
    let last = f.iter().rposition(|s| s[0].abs() > 0.05).unwrap_or(0);
    let body = &f[last / 5..last * 4 / 5];
    let crossings = body
        .windows(2)
        .filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0))
        .count();
    (
        last,
        crossings as f32 / 2.0 / (body.len() as f32 / RATE as f32),
    )
}

#[test]
fn a_stretched_zone_plays_longer_at_its_pitch_and_follows_the_tempo() {
    let tone: Vec<[f32; 2]> = (0..RATE as usize)
        .map(|i| {
            let v = (i as f32 * 330.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5;
            [v, v]
        })
        .collect();
    let shot = |setup: &dyn Fn(&mut Zone), tempo: f64| {
        let mut song = song_with(tone.clone(), |z, _| {
            z.params.one_shot = true;
            setup(z);
        });
        song.tempo = tempo;
        std::sync::Arc::make_mut(&mut song.patterns[0]).notes = vec![note(0, 1, 60)];
        sounding(&render(&song, 1, false, RATE))
    };
    let (plain, hz) = shot(&|_| {}, 120.0);
    assert!((plain as i64 - RATE as i64).abs() < 500, "{plain}");
    assert!((hz - 330.0).abs() < 3.0);
    // Time ×2: twice as long, same pitch (made on the fly for an export).
    let (long, hz) = shot(
        &|z| {
            z.stretch.mode = crate::sampler::StretchMode::Time;
            z.stretch.amount = 2.0;
        },
        120.0,
    );
    assert!((long as i64 - 2 * RATE as i64).abs() < 1500, "{long}");
    assert!((hz - 330.0).abs() < 3.0, "{hz}");
    // Beat sync: 4 beats, at 120 BPM 2 s, at 160 BPM 1.5 s.
    let beats = |z: &mut Zone| {
        z.stretch.mode = crate::sampler::StretchMode::Beat;
        z.stretch.beats = 4.0;
    };
    let (at120, _) = shot(&beats, 120.0);
    let (at160, hz) = shot(&beats, 160.0);
    assert!((at120 as i64 - 2 * RATE as i64).abs() < 1500, "{at120}");
    assert!((at160 as i64 - 3 * RATE as i64 / 2).abs() < 1500, "{at160}");
    assert!((hz - 330.0).abs() < 3.0, "{hz}");
    // Off stays the sample, byte for byte.
    let mut song = song_with(tone.clone(), |z, _| z.params.one_shot = true);
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes = vec![note(0, 1, 60)];
    let a = render(&song, 1, false, RATE);
    if let InstrumentKind::Sampler { preset: Some(p) } = &mut song
        .instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .kind
    {
        Arc::make_mut(p).zones[0].stretch.amount = 3.0;
    }
    assert_eq!(a, render(&song, 1, false, RATE));
}

#[test]
fn a_one_shot_rings_past_its_note_as_a_tail() {
    // A one-step note (1/16 at 120 BPM = 6000 frames) of a 2 s one-shot.
    let mut song = song_with(vec![[0.5; 2]; RATE as usize * 2], |z, _| {
        z.params.one_shot = true
    });
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes = vec![note(0, 1, 60)];
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = 4 * crate::sequence::BAR;
    let bass = song.instruments.iter().position(|i| i.id == 4).unwrap();
    let mut e = Engine::new(RATE);
    let mut buf = vec![0.0f32; 1000 * 2];
    let mut act = [0u8; 16];
    e.process(&song, 1, false, 0, &mut buf, false);
    e.channel_activity(&song, &mut act);
    assert_eq!(act[bass], 2, "inside its note: playing");
    let mut pos = 1000;
    while pos < 8000 {
        e.process(&song, 1, false, pos, &mut buf, false);
        pos += 1000;
    }
    e.channel_activity(&song, &mut act);
    assert_eq!(act[bass], 1, "the note ended, the sample goes on");
}

#[test]
fn synth_b_octave_and_legacy_defaults() {
    let bank = crate::synth::TableBank::new();
    let mut p: crate::synth::SynthPatch = serde_json::from_str("{}").unwrap();
    let mut old = Voice::new(1, 1, Source::Synth, 69, 100, 10.0);
    let mut default_voice = old;
    for _ in 0..100 {
        assert_eq!(
            old.render_synth(&p, &bank, 48000.0),
            default_voice.render_synth(&crate::synth::SynthPatch::default(), &bank, 48000.0)
        );
    }
    p.osc_b.level = 1.0;
    p.osc_b.coarse = 12.0;
    let mut voice = Voice::new(1, 1, Source::Synth, 69, 100, 10.0);
    voice.render_synth(&p, &bank, 48000.0);
    assert!((voice.phases_b[0] - 2.0 * voice.phases[0]).abs() < 1e-12);
}

#[test]
fn synth_pitch_filter_and_stereo() {
    let bank = crate::synth::TableBank::new();
    let mut patch = crate::synth::SynthPatch::default();
    patch.amp_env.attack = 0.0;
    let render = |p: &crate::synth::SynthPatch| {
        let mut voice = Voice::new(4, 1, Source::Synth, 69, 100, 2.0);
        (0..RATE)
            .map(|_| voice.render_synth(p, &bank, RATE as f64))
            .collect::<Vec<_>>()
    };
    let sine = render(&patch);
    let crossings = sine
        .windows(2)
        .filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0)
        .count();
    assert!((crossings as f64 - 440.0).abs() < 4.4, "{crossings}");
    assert!(sine.iter().any(|s| s[0].abs() > 0.01));
    patch.position = 1.0;
    let bright = render(&patch);
    patch.cutoff = 300.0;
    let dark = render(&patch);
    let high = |s: &[[f64; 2]]| {
        s.windows(2)
            .map(|w| (w[1][0] - w[0][0]).powi(2))
            .sum::<f64>()
    };
    assert!(high(&dark) < high(&bright) * 0.2);
    patch.unison = 5;
    patch.detune = 0.2;
    patch.spread = 0.8;
    assert!(render(&patch).iter().any(|s| (s[0] - s[1]).abs() > 0.001));
}

#[test]
fn synth_live_note_uses_engine_bus() {
    let mut song = Song::default();
    song.instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .kind = InstrumentKind::Synth {
        patch: Default::default(),
    };
    let mut e = Engine::new(RATE);
    let mut block = vec![0.0f32; 1024];
    e.live_on(&song, 7, 4, 69, 100);
    e.process_live(&song, &mut block);
    assert!(block.iter().any(|x| x.abs() > 0.001));
}

/// One second of a live A4 on a synth channel with `patch` (left channel).
fn tide_live(patch: crate::synth::SynthPatch) -> Vec<f32> {
    let mut song = Song::default();
    song.instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .kind = InstrumentKind::Synth { patch };
    let mut e = Engine::new(RATE);
    e.live_on(&song, 7, 4, 69, 100);
    let mut out = Vec::new();
    let mut block = vec![0.0f32; 1024];
    while out.len() < RATE as usize {
        block.fill(0.0);
        e.process_live(&song, &mut block);
        out.extend(block.as_chunks::<2>().0.iter().map(|f| f[0]));
    }
    out
}

fn tide_patch() -> crate::synth::SynthPatch {
    let mut p = crate::synth::SynthPatch::default();
    p.amp_env.attack = 0.0;
    p
}

/// Magnitude of `hz` in `s` (one DFT bin over the steady part).
fn bin(s: &[f32], hz: f64) -> f64 {
    let part = &s[RATE as usize / 4..];
    let (mut re, mut im) = (0.0, 0.0);
    for (i, x) in part.iter().enumerate() {
        let w = std::f64::consts::TAU * hz * i as f64 / RATE as f64;
        re += *x as f64 * w.cos();
        im += *x as f64 * w.sin();
    }
    (re * re + im * im).sqrt() / part.len() as f64
}

#[test]
fn the_spectral_oscillator_plays_the_partials_it_is_told() {
    let mut p = tide_patch();
    p.level = 0.0;
    p.spectral = crate::synth::Spectral {
        level: 1.0,
        partials: 8,
        odd: 1.0,
        ..Default::default()
    };
    let s = tide_live(p.clone());
    let f = 440.0;
    let odd: Vec<f64> = [1.0, 3.0, 5.0, 7.0]
        .iter()
        .map(|k| bin(&s, f * k))
        .collect();
    let even: Vec<f64> = [2.0, 4.0, 6.0].iter().map(|k| bin(&s, f * k)).collect();
    assert!(odd.iter().all(|m| *m > 1e-3), "odd partials sound: {odd:?}");
    assert!(
        even.iter().all(|m| *m < odd[3] * 0.05),
        "even partials gone: {even:?} vs {odd:?}"
    );
    assert!(
        bin(&s, f * 9.0) < odd[3] * 0.05,
        "nothing past the 8 asked for"
    );
    // A saw's tilt: the third partial about a third of the first.
    assert!(
        (odd[1] / odd[0] - 1.0 / 3.0).abs() < 0.05,
        "1/k slope: {}",
        odd[1] / odd[0]
    );
    // Off (level 0) is silent and costs nothing.
    p.spectral.level = 0.0;
    assert!(tide_live(p).iter().all(|x| x.abs() < 1e-6));
}

#[test]
fn spectral_partials_stop_below_nyquist() {
    let c = crate::synth::Spectral {
        level: 1.0,
        partials: 32,
        ..Default::default()
    };
    let mut amps = [0.0; crate::synth::MAX_PARTIALS];
    assert_eq!(c.amplitudes(110.0, 48_000.0, 0.0, &mut amps), 32);
    assert_eq!(
        c.amplitudes(4_000.0, 48_000.0, 0.0, &mut amps),
        5,
        "5 × 4 kHz is under 21.6 kHz, 6 × is not"
    );
    assert_eq!(
        c.amplitudes(30_000.0, 48_000.0, 0.0, &mut amps),
        1,
        "the fundamental always plays"
    );
}

/// Half a second of live synth output after `setup` (left channel).
fn tide_after(patch: crate::synth::SynthPatch, setup: impl FnOnce(&mut Engine, &Song)) -> Vec<f32> {
    let mut song = Song::default();
    song.instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .kind = InstrumentKind::Synth { patch };
    let mut e = Engine::new(RATE);
    setup(&mut e, &song);
    let mut out = Vec::new();
    let mut block = vec![0.0f32; 1024];
    while out.len() < RATE as usize / 2 {
        e.process_live(&song, &mut block);
        out.extend(block.as_chunks::<2>().0.iter().map(|f| f[0]));
    }
    out
}

/// The strongest of `hz` in `s` (DFT bins).
fn loudest(s: &[f32], hz: &[f64]) -> f64 {
    *hz.iter()
        .max_by(|a, b| bin(s, **a).total_cmp(&bin(s, **b)))
        .unwrap()
}

#[test]
fn the_pitch_wheel_bends_a_synth_by_its_range() {
    let mut p = tide_patch();
    p.table = crate::synth::Table::SineSaw;
    p.bend_range = 2.0;
    let up = tide_after(p.clone(), |e, song| {
        e.live_midi(song, 4, [0xE0, 0x7F, 0x7F]);
        e.live_on(song, 1, 4, 69, 100);
    });
    assert_eq!(
        loudest(&up, &[440.0, 466.16, 493.88]),
        493.88,
        "full wheel up: A4 + 2 semitones"
    );
    // A wheel moved while the note sounds glides it there.
    let moved = tide_after(p, |e, song| {
        e.live_on(song, 1, 4, 69, 100);
        e.live_midi(song, 4, [0xE3, 0x00, 0x00]);
    });
    assert_eq!(
        loudest(&moved, &[392.0, 415.3, 440.0]),
        392.0,
        "down 2 from any channel without MPE"
    );
}

#[test]
fn mpe_bends_only_the_note_on_its_channel() {
    let mut p = tide_patch();
    p.mpe = true;
    // Two notes, channels 2 and 3; channel 3's wheel a quarter up = +12 st.
    let s = tide_after(p, |e, song| {
        e.live_on_ch(song, 1, 4, 57, 100, 1);
        e.live_on_ch(song, 2, 4, 64, 100, 2);
        e.live_midi(song, 4, [0xE2, 0x00, 0x50]);
    });
    let a3 = bin(&s, 220.0);
    let e4 = bin(&s, 329.63);
    let e5 = bin(&s, 659.26);
    assert!(a3 > 1e-3, "channel 2's note stays: {a3}");
    assert!(
        e5 > e4 * 4.0,
        "channel 3's note went up an octave: {e5} vs {e4}"
    );
}

#[test]
fn the_mod_wheel_drives_a_synth_route() {
    use crate::synth::{ModRoute, ModSource, ModTarget};
    let mut p = tide_patch();
    p.cutoff = 200.0;
    p.table = crate::synth::Table::SquarePulse;
    p.mods.push(ModRoute {
        source: ModSource::ModWheel,
        target: ModTarget::Cutoff,
        depth: 1.0,
    });
    let rms =
        |s: &[f32]| (s.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt();
    let closed = tide_after(p.clone(), |e, song| e.live_on(song, 1, 4, 69, 100));
    let open = tide_after(p, |e, song| {
        e.live_midi(song, 4, [0xB0, 1, 127]);
        e.live_on(song, 1, 4, 69, 100);
    });
    assert!(
        rms(&open) > rms(&closed) * 2.0,
        "the wheel opens the filter: {} vs {}",
        rms(&open),
        rms(&closed)
    );
}

/// `cargo test --release --lib tide_cpu -- --ignored --nocapture`:
/// how long 16 heavy notes take to render, against real time.
#[test]
#[ignore]
fn tide_cpu() {
    let mut p = tide_patch();
    p.unison = 7;
    p.detune = 0.2;
    p.osc_b.level = 0.5;
    p.spectral.level = 0.5;
    p.spectral.partials = 32;
    p.cutoff = 3000.0;
    p.resonance = 0.3;
    p.filter_env = crate::sampler::Adsr {
        attack: 0.2,
        decay: 0.5,
        sustain: 0.3,
        ..Default::default()
    };
    p.env_amount = 0.5;
    p.lfos[0] = crate::synth::Lfo {
        shape: crate::synth::LfoShape::Sine,
        rate: 3.0,
        ..Default::default()
    };
    p.mods.push(crate::synth::ModRoute {
        source: crate::synth::ModSource::Lfo1,
        target: crate::synth::ModTarget::Cutoff,
        depth: 0.3,
    });
    if let Ok(v) = std::env::var("KFXL_BENCH") {
        for part in v.split(',') {
            match part {
                "noc" => p.spectral.level = 0.0,
                "nob" => p.osc_b.level = 0.0,
                "uni1" => p.unison = 1,
                "nolfo" => p.mods.clear(),
                _ => {}
            }
        }
    }
    let mut song = Song::default();
    song.instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .kind = InstrumentKind::Synth { patch: p };
    let mut e = Engine::new(RATE);
    for k in 0..16 {
        e.live_on(&song, k, 4, 40 + k as u8 * 2, 100);
    }
    let mut block = vec![0.0f32; 512];
    let seconds = 10.0;
    let t0 = std::time::Instant::now();
    for _ in 0..(seconds * RATE as f64 / 256.0) as usize {
        e.process_live(&song, &mut block);
    }
    let took = t0.elapsed().as_secs_f64();
    println!(
        "16 notes x 7 unison, 3 oscillators: {:.1}% of one core ({took:.2} s for {seconds} s)",
        took / seconds * 100.0
    );
}

#[test]
fn every_factory_synth_preset_is_valid_and_plays() {
    use crate::synth::{FX_KINDS, SynthPatch};
    for (i, name) in SynthPatch::PRESETS.iter().enumerate() {
        let p = SynthPatch::factory(i);
        p.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
        let order: Vec<usize> =
            p.fx.iter()
                .map(|s| FX_KINDS.iter().position(|k| *k == s.kind).unwrap())
                .collect();
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "{name}: effects in chain order"
        );
        let s = tide_live(p);
        let peak = s.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak.is_finite() && peak > 0.02, "{name} plays: peak {peak}");
    }
}

#[test]
fn a_synths_own_delay_rings_on_after_its_note_ends() {
    let render = |fx: bool| {
        let mut p = tide_patch();
        p.amp_env.release = 0.01;
        if fx {
            let mut d = crate::fx::FxSlot::new(crate::fx::FxKind::Delay);
            d.params[0] = 4.0; // 4 steps = 0.5 s at 120 BPM
            d.params[1] = 50.0;
            p.fx.push(d);
            // A disabled slot changes nothing.
            let mut off = crate::fx::FxSlot::new(crate::fx::FxKind::Reverb);
            off.enabled = false;
            p.fx.push(off);
        }
        let mut song = Song::default();
        song.tempo = 120.0;
        song.instruments
            .iter_mut()
            .find(|i| i.id == 4)
            .unwrap()
            .kind = InstrumentKind::Synth { patch: p };
        song.validate().unwrap();
        let mut e = Engine::new(RATE);
        let mut block = vec![0.0f32; 512];
        // Two silent blocks first: the channel claims its buffer.
        e.process_live(&song, &mut block);
        e.live_on(&song, 7, 4, 69, 100);
        let mut out = Vec::new();
        while out.len() < RATE as usize {
            if out.len() >= RATE as usize / 10 && out.len() < RATE as usize / 10 + 256 {
                e.live_off(7);
            }
            block.fill(0.0);
            e.process_live(&song, &mut block);
            out.extend(block.as_chunks::<2>().0.iter().map(|f| f[0]));
        }
        out
    };
    let (dry, wet) = (render(false), render(true));
    let rms =
        |s: &[f32]| (s.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt();
    let late = RATE as usize * 45 / 100..RATE as usize * 70 / 100;
    assert!(
        rms(&dry[late.clone()]) < 1e-4,
        "no effect: silent after the note"
    );
    assert!(
        rms(&wet[late]) > 0.01,
        "the echo half a second later: {}",
        rms(&wet[RATE as usize * 45 / 100..RATE as usize * 70 / 100])
    );
    let first = RATE as usize / 20..RATE as usize / 10;
    assert!(
        (rms(&wet[first.clone()]) - rms(&dry[first])).abs() < 0.02,
        "the note itself plays dry as before"
    );
}

#[test]
fn tide_lfo_route_moves_the_cutoff_over_time() {
    use crate::synth::{LfoShape, ModRoute, ModSource, ModTarget};
    let mut p = tide_patch();
    p.position = 1.0;
    p.cutoff = 1500.0;
    p.lfos[0].shape = LfoShape::Sine;
    p.lfos[0].rate = 2.0;
    p.lfos[0].retrigger = true;
    p.mods.push(ModRoute {
        source: ModSource::Lfo1,
        target: ModTarget::Cutoff,
        depth: 0.5,
    });
    let s = tide_live(p);
    let win = RATE as usize / 8;
    let high: Vec<f64> = s
        .chunks_exact(win)
        .map(|w| w.windows(2).map(|d| ((d[1] - d[0]) as f64).powi(2)).sum())
        .collect();
    let (lo, hi) = high
        .iter()
        .fold((f64::MAX, 0.0f64), |(a, b), x| (a.min(*x), b.max(*x)));
    assert!(
        hi > lo * 3.0,
        "high-frequency energy should swing with the LFO: {high:?}"
    );
}

#[test]
fn tide_pitch_route_at_half_depth_is_an_octave() {
    use crate::synth::{ModRoute, ModSource, ModTarget};
    let mut p = tide_patch();
    p.macros[0].value = 1.0;
    p.mods.push(ModRoute {
        source: ModSource::Macro(0),
        target: ModTarget::PitchA,
        depth: 0.5,
    });
    let s = tide_live(p);
    let crossings = s.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    assert!((crossings as f64 - 880.0).abs() < 9.0, "{crossings}");
}

#[test]
fn tide_retriggered_lfo_starts_each_note_alike() {
    let mut p = tide_patch();
    p.lfos[0].shape = crate::synth::LfoShape::Saw;
    p.lfos[0].rate = 3.0;
    let mut a = Voice::new(4, 1, Source::Synth, 69, 100, 1.0);
    let mut b = Voice::new(4, 2, Source::Synth, 69, 100, 1.0);
    a.clock = 0.0;
    b.clock = 0.37;
    a.t = 0.1;
    b.t = 0.1;
    assert_ne!(
        a.mod_sources(&p, 120.0)[0],
        b.mod_sources(&p, 120.0)[0],
        "free-running: follows the song clock"
    );
    p.lfos[0].retrigger = true;
    assert_eq!(
        a.mod_sources(&p, 120.0)[0],
        b.mod_sources(&p, 120.0)[0],
        "retriggered: same phase in every note"
    );
}

#[test]
fn tide_without_routes_renders_as_before() {
    let p = tide_patch();
    let mut with = p.clone();
    with.lfos[0].shape = crate::synth::LfoShape::Sine;
    assert_eq!(
        tide_live(p),
        tide_live(with),
        "an LFO without routes changes nothing"
    );
}

#[test]
fn a_tempo_change_moves_later_clips_and_old_songs_stay_flat() {
    use crate::sequence::{BAR, Clip};
    use crate::tempo::{TempoPoint, TempoShape};
    let mut song = Song::default();
    song.tempo = 120.0;
    song.swing = 0.0;
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .clear();
    song.add_note(1, note(0, 1, 60));
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = BAR;
    song.clips = vec![Clip::new(1, 2 * BAR, 0)];
    let onset_after = |v: &[[f32; 2]], from: usize| {
        v[from..]
            .iter()
            .position(|s| s[0].abs() > 1e-4)
            .map(|i| i + from)
    };
    let flat = render(&song, 1, true, RATE);
    let bar120 = (RATE * 2) as usize; // 4/4 at 120 BPM = 2 s
    let flat_second = onset_after(&flat, 0).unwrap();
    assert!(
        (flat_second as i64 - 2 * bar120 as i64).abs() < 64,
        "flat: clip 2 at bar 3 ({flat_second})"
    );
    // 240 BPM from bar 2: bar 2 lasts 1 s, so clip 2 starts at 3 s, not 4 s.
    song.tempo_map.points = vec![
        TempoPoint {
            tick: 0,
            bpm: 120.0,
            shape: TempoShape::Step,
        },
        TempoPoint {
            tick: BAR,
            bpm: 240.0,
            shape: TempoShape::Step,
        },
    ];
    let mapped = render(&song, 1, true, RATE);
    let second = onset_after(&mapped, 0).unwrap();
    assert!(
        (second as i64 - (bar120 + bar120 / 2) as i64).abs() < 64,
        "mapped: clip 2 at 3 s ({second})"
    );
    assert!(mapped.len() < flat.len(), "the song gets shorter");
    let first = |v: &[[f32; 2]]| v[second..second + 2048].to_vec();
    assert_eq!(
        first(&mapped),
        first(&flat[flat_second - second..]),
        "the same hit, only earlier"
    );
}

#[test]
fn a_clip_longer_than_its_pattern_repeats_it() {
    use crate::sequence::{BAR, Clip};
    let mut song = Song::default();
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .clear();
    song.add_note(1, note(0, 1, 60));
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = BAR;
    let one = Clip::new(1, 0, 0);
    song.clips = vec![one];
    let single = render(&song, 1, true, RATE);
    let mut long = one;
    long.length = Some(3 * BAR);
    song.clips = vec![long];
    let triple = render(&song, 1, true, RATE);
    let bar = single.len().min(triple.len() / 3);
    let energy_at = |v: &[[f32; 2]], k: usize| energy(&v[k * bar..k * bar + bar / 4]);
    assert!(energy_at(&triple, 0) > 0.0);
    assert!(
        (energy_at(&triple, 1) - energy_at(&triple, 0)).abs()
            < 1e-6 * energy_at(&triple, 0).max(1.0),
        "bar 2 replays bar 1"
    );
    assert!(
        (energy_at(&triple, 2) - energy_at(&triple, 0)).abs()
            < 1e-6 * energy_at(&triple, 0).max(1.0),
        "bar 3 too"
    );
}

#[test]
fn live_notes_sound_while_held_and_release_after() {
    let song = Song::default();
    let mut e = Engine::new(RATE);
    let mut block = vec![0.0f32; 1024];
    e.process_live(&song, &mut block);
    assert!(block.iter().all(|s| *s == 0.0), "silent before");
    e.live_on(&song, 1, 4, 57, 100); // Bass
    let mut held = 0.0f64;
    for _ in 0..40 {
        e.process_live(&song, &mut block);
        held += block.iter().map(|s| (s * s) as f64).sum::<f64>();
    }
    assert!(
        held > 0.0 && e.active_voices() > 0,
        "a held key keeps sounding (0.4 s)"
    );
    e.live_off(1);
    for _ in 0..200 {
        e.process_live(&song, &mut block);
    }
    assert_eq!(
        e.active_voices(),
        0,
        "released: the voice ends after its release"
    );
}

#[test]
fn drum_voices_follow_the_key_and_stay_exact_at_c5() {
    let mut song = Song::default();
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .clear();
    song.add_note(1, Note::new(1, 0, crate::sequence::STEP, 60, 100));
    let c5 = render(&song, 1, false, RATE);
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes[0].pitch = 72;
    let c6 = render(&song, 1, false, RATE);
    let sound = |v: &[[f32; 2]]| v.iter().rposition(|f| f[0].abs() > 1e-4).unwrap_or(0);
    let (a, b) = (sound(&c5), sound(&c6));
    assert!(
        (b as f64 / a as f64 - 0.5).abs() < 0.05,
        "an octave up runs twice as fast: {a} -> {b}"
    );
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes[0].pitch = 60;
    assert_eq!(
        render(&song, 1, false, RATE),
        c5,
        "C5 is the recorded sound"
    );
}

#[test]
fn porta_notes_glide_in_from_the_previous_note() {
    let mut song = Song::default();
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .clear();
    song.add_note(1, note(0, 4, 48));
    song.add_note(1, note(4, 4, 60));
    let plain = render(&song, 1, false, RATE);
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes[1].porta = true;
    let porta = render(&song, 1, false, RATE);
    let step = (RATE as f64 * 60.0 / song.tempo / 4.0) as usize;
    assert_eq!(
        plain[..4 * step - 10],
        porta[..4 * step - 10],
        "the first note is untouched"
    );
    assert_ne!(
        plain[4 * step..6 * step],
        porta[4 * step..6 * step],
        "the porta note bends in"
    );
    let text = serde_json::to_string(&song.patterns[0].notes[1]).unwrap();
    assert!(text.contains("porta"));
    assert!(
        !serde_json::to_string(&song.patterns[0].notes[0])
            .unwrap()
            .contains("porta"),
        "off is not written"
    );
}

#[test]
fn live_blocks_match_the_export() {
    let mut song = Song::demo();
    song.swing = 0.25;
    let offline = render(&song, 1, false, RATE);
    let length = loop_frames(&song, 1, false, RATE) as usize;
    let mut engine = Engine::new(RATE);
    let mut live = Vec::new();
    let mut pos = 0;
    let mut buf = vec![0.0f32; 2 * 300];
    while live.len() < length * 2 {
        pos = engine.process(&song, 1, false, pos, &mut buf, true);
        live.extend_from_slice(&buf);
    }
    for f in 0..length {
        assert_eq!([live[f * 2], live[f * 2 + 1]], offline[f], "frame {f}");
    }
}

#[test]
fn editing_later_playlist_clip_does_not_kill_playing_voices() {
    use crate::sequence::{Clip, Note, STEP};
    let mut song = Song::default();
    let synth = song.add_channel(
        "Pad",
        InstrumentKind::Synth {
            patch: Default::default(),
        },
    );
    song.add_note(1, Note::new(synth, 0, BAR, 60, 110));
    song.clips.push(Clip::new(1, 0, 0));
    song.clips.push(Clip::new(1, 2 * BAR, 0));

    let mut engine = Engine::new(RATE);
    let mut buf = vec![0.0f32; 2 * 512];
    // Play into bar 1 so the synth voice is actively sounding.
    let mut at = 0u64;
    for _ in 0..8 {
        engine.process(&song, 1, true, at, &mut buf, true);
        at += 512;
    }
    assert!(engine.active_voices() > 0, "voice should be ringing");

    // Move the later clip to bar 4 (changes song.end_bar_tick() / loop length).
    song.clips[1].start = 4 * BAR;
    engine.process(&song, 1, true, at, &mut buf, true);
    let peak = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(
        engine.active_voices() > 0 && peak > 0.01,
        "editing an unrelated clip later in the playlist must not cut ringing voices (voices={}, peak={peak})",
        engine.active_voices()
    );
    let _ = STEP;
}

#[test]
fn a_time_selection_loops_the_song_between_its_bars() {
    let mut song = Song::demo();
    song.clips = (0..4)
        .map(|b| crate::sequence::Clip::new(1, b * BAR, 0))
        .collect();
    song.loop_range = Some((BAR, 2 * BAR));
    let bar = loop_frames(&song, 1, false, RATE);
    let (start, end) = loop_bounds(&song, None, 1, true, RATE);
    assert_eq!((start, end), (bar, 2 * bar));
    let mut engine = Engine::new(RATE);
    // 700 frames: no block boundary lands on a seam, so both wraps fall inside one.
    let mut buf = vec![0.0f32; 2 * 700];
    let mut at = 0u64;
    let mut wraps = Vec::new();
    let mut loud_after = 0.0f32;
    while at < 4 * bar {
        engine.process(&song, 1, true, at, &mut buf, true);
        let (from, wrap) = engine.block_timeline();
        // A lead-in plays bar 1, then every block stays inside the loop.
        assert_eq!(from, wrap_frame(at, (start, end)));
        assert!(from < end, "block at {from} ran past the loop end {end}");
        if at >= bar {
            assert!(from >= start, "block at {from} fell before the loop start");
        }
        if let Some((w, to)) = wrap {
            assert_eq!(to, start, "the loop restarts at the selection, not bar 1");
            wraps.push(at + w as u64);
        }
        if at >= end {
            loud_after = buf.iter().fold(loud_after, |m, x| m.max(x.abs()));
        }
        at += 700;
    }
    assert_eq!(wraps, [end, 3 * bar, 4 * bar], "each pass is one bar long");
    assert!(loud_after > 0.05, "the looped bar keeps playing its notes");
}

#[test]
fn release_rings_across_the_loop_seam() {
    let mut song = song_with(vec![[0.5; 2]; RATE as usize * 4], |z, _| {
        z.adsr.release = 0.5;
    });
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(15, 1, 60));
    let length = loop_frames(&song, 1, false, RATE);
    let mut engine = Engine::new(RATE);
    let mut buf = vec![0.0f32; length as usize * 2];
    engine.process(&song, 1, false, 0, &mut buf, true);
    let mut next = vec![0.0f32; 2 * 100];
    engine.process(&song, 1, false, 0, &mut next, true);
    assert!(next[20].abs() > 0.01, "release continues after the seam");
}

#[test]
fn low_pass_filter_tames_highs() {
    let nyquist: Vec<[f32; 2]> = (0..RATE as usize)
        .map(|i| [if i % 2 == 0 { 0.5 } else { -0.5 }; 2])
        .collect();
    let mut dry = song_with(nyquist.clone(), |_, _| {});
    std::sync::Arc::make_mut(&mut dry.patterns[0])
        .notes
        .push(note(0, 8, 60));
    let mut wet = song_with(nyquist, |z, _| {
        for f in &mut z.params.filters {
            f.kind = FilterKind::Lowpass;
            f.cutoff = 300.0;
        }
    });
    std::sync::Arc::make_mut(&mut wet.patterns[0])
        .notes
        .push(note(0, 8, 60));
    let (d, w) = (
        energy(&render(&dry, 1, false, RATE)),
        energy(&render(&wet, 1, false, RATE)),
    );
    assert!(w < d * 0.01, "dry {d}, filtered {w}");
}

#[test]
fn mono_keeps_one_note_and_cut_groups_choke() {
    let mut song = song_with(vec![[0.5; 2]; RATE as usize], |_, p| {
        p.play_mode = PlayMode::Mono
    });
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes = vec![note(0, 8, 60), note(2, 8, 64)];
    let mut e = Engine::new(RATE);
    let mut buf = vec![0.0f32; 2 * (RATE as usize / 2)];
    e.process(&song, 1, false, 0, &mut buf, false);
    assert_eq!(e.voices.iter().filter(|v| v.kill.is_none()).count(), 1);
    // Polyphonic with a cut group behaves the same way: the new hit chokes the old.
    let mut song = song_with(vec![[0.5; 2]; RATE as usize], |z, _| {
        z.params.mute_group = 1
    });
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes = vec![note(0, 8, 60), note(2, 8, 64)];
    let mut e = Engine::new(RATE);
    e.process(&song, 1, false, 0, &mut buf, false);
    assert_eq!(e.voices.iter().filter(|v| v.kill.is_none()).count(), 1);
}

#[test]
fn one_shot_ignores_note_length_and_reverse_starts_at_the_end() {
    let ramp: Vec<[f32; 2]> = (0..RATE as usize)
        .map(|i| [i as f32 / RATE as f32; 2])
        .collect();
    let mut song = song_with(ramp.clone(), |z, _| z.params.one_shot = true);
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 1, 60));
    let out = render(&song, 1, false, RATE);
    let step = (seconds_per_step(120.0) * RATE as f64) as usize;
    assert!(
        out[step * 3][0] > 0.1,
        "still playing after the 1-step gate"
    );
    let mut song = song_with(ramp, |z, _| {
        z.params.reverse = true;
        z.adsr.attack = 0.0;
    });
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 4, 60));
    let out = render(&song, 1, false, RATE);
    assert!(
        out[0][0] > 0.99,
        "reverse begins at the last frame: {}",
        out[0][0]
    );
}

#[test]
fn voice_render_zone_matches_zone_frame_across_loop_modes_and_pitches() {
    let frames: Vec<[f32; 2]> = (0..64)
        .map(|i| {
            let x = i as f32 / 64.0;
            [(x * 7.0).sin() * 0.8, (x * 11.0).cos() * 0.6]
        })
        .collect();
    let program = Program::default();
    let modes = [
        LoopMode::None,
        LoopMode::Continuous,
        LoopMode::Sustain,
        LoopMode::PingPong,
    ];
    let cases: &[(usize, usize, usize, usize, u8, f64, f64, usize, usize, f64)] = &[
        // (offset, end, loop_start, loop_end, key, tune_cents, rate, fade_in, fade_out, pan)
        (0, 64, 10, 34, 60, 0.0, 100.0, 0, 0, 0.0),
        (6, 54, 14, 30, 65, 37.0, 100.0, 4, 5, -0.35),
        (4, 48, 12, 24, 53, -25.0, 80.0, 0, 6, 0.4),
    ];
    for &mode in &modes {
        for &(offset, end, loop_start, loop_end, key, tune_cents, rate, fade_in, fade_out, pan) in
            cases
        {
            let z = Zone {
                stretch: Default::default(),
                slices: vec![],
                stretched: None,
                fade_in,
                fade_out,
                name: "diff".into(),
                root: 60,
                low: 0,
                high: 127,
                low_velocity: 1,
                high_velocity: 127,
                sample_rate: 100,
                frames: std::sync::Arc::new(frames.clone()),
                offset,
                end,
                loop_mode: mode,
                loop_start,
                loop_end,
                adsr: crate::sampler::Adsr {
                    attack: 0.05,
                    decay: 0.1,
                    sustain: 0.7,
                    release: 0.4,
                    ..Default::default()
                },
                gain: 0.85,
                pan,
                tune_cents,
                velocity_tracking: 0.5,
                params: crate::sampler::ZoneParams::default(),
            };
            z.validate().unwrap();
            let gate_frames = 60usize;
            let gate = gate_frames as f64 / rate;
            let mut v = Voice::new(1, 1, Source::Zone { zone: 0 }, key, 96, gate);
            v.pos = z.offset as f64;
            for n in 0..140 {
                let t = n as f64 / rate;
                let got = if v.done {
                    [0.0; 2]
                } else {
                    let out = v.render_zone(&z, &program, rate);
                    [out[0] as f32, out[1] as f32]
                };
                let expected = z.frame(key, 96, t, gate, t, gate);
                for ch in 0..2 {
                    assert!(
                        (got[ch] - expected[ch]).abs() < 1e-5,
                        "mode={mode:?} key={key} offset={offset} frame={n} ch={ch}: voice={} zone::frame={}",
                        got[ch],
                        expected[ch]
                    );
                }
            }
        }
    }
}

#[test]
fn matrix_routes_lfo_to_gain_and_env_to_cutoff() {
    use crate::sampler::{ModSource as S, ModTarget as T};
    let dc = vec![[0.5f32; 2]; RATE as usize];
    let mut song = song_with(dc.clone(), |z, _| {
        z.params.lfo[0].rate = 8.0;
        z.params.route(S::Lfo1, T::Gain, -1.0);
    });
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 8, 60));
    let out = render(&song, 1, false, RATE);
    let window = &out[1000..RATE as usize / 2];
    let (lo, hi) = window
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), s| (a.min(s[0]), b.max(s[0])));
    assert!(hi - lo > 0.3, "tremolo swings: {lo}..{hi}");
    // ENV 1 opens a closed lowpass over time: early output quieter than late.
    let saw: Vec<[f32; 2]> = (0..RATE as usize)
        .map(|i| [((i % 40) as f32 / 20.0 - 1.0) * 0.5; 2])
        .collect();
    let mut song = song_with(saw, |z, _| {
        z.params.filters[0] = crate::sampler::Filter {
            kind: FilterKind::Lowpass,
            cutoff: 60.0,
            emphasis: 0.0,
        };
        z.params.env[0] = crate::sampler::Adsr {
            attack: 0.5,
            sustain: 1.0,
            ..crate::sampler::Adsr::flat()
        };
        z.params.route(S::Env1, T::Cutoff1, 1.0);
    });
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 16, 60));
    let out = render(&song, 1, false, RATE);
    let early = energy(&out[0..4800]);
    let late = energy(&out[24000..28800]);
    assert!(late > early * 4.0, "early {early}, late {late}");
}

#[test]
fn legato_overlap_retargets_without_retrigger() {
    let mut song = song_with(vec![[0.5; 2]; RATE as usize], |_, p| {
        p.play_mode = PlayMode::Legato;
        p.glide = 0.1;
    });
    std::sync::Arc::make_mut(&mut song.patterns[0]).notes = vec![note(0, 8, 60), note(4, 8, 67)];
    let mut e = Engine::new(RATE);
    let step = (seconds_per_step(120.0) * RATE as f64) as usize;
    let mut buf = vec![0.0f32; 2 * (step * 5)];
    e.process(&song, 1, false, 0, &mut buf, false);
    assert_eq!(e.voices.len(), 1, "one voice, retargeted");
    assert_eq!(e.voices[0].key, 67);
    assert!(
        e.voices[0].t > seconds_per_step(120.0) * 4.5,
        "envelope kept running"
    );
}

#[test]
fn automation_clip_moves_the_master_fader_in_song_mode() {
    use crate::automation::{Envelope, Target};
    use crate::sequence::{BAR, Clip};
    let mut song = Song::default();
    song.instruments.push(Instrument::new(
        9,
        "S",
        InstrumentKind::Sampler { preset: None },
    ));
    // Two bars of a held tone.
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = 2 * BAR;
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(Note {
            instrument: 9,
            ..note(0, 32, 69)
        });
    song.clips.push(Clip::new(1, 0, 0));
    let plain = render(&song, 1, true, RATE);
    // Master down to silence for the second bar only.
    let mut auto = Pattern::new(7, "Master");
    auto.length = BAR;
    auto.automation = Some(Envelope::flat(Target::MixerVolume { track: 0 }, 0.0, BAR));
    song.patterns.push(auto.into());
    song.clips.push(Clip::new(7, BAR, 1));
    let ducked = render(&song, 1, true, RATE);
    let bar = (16.0 * seconds_per_step(song.tempo) * RATE as f64) as usize;
    let first = |o: &[[f32; 2]]| energy(&o[bar / 4..bar / 2]);
    let second = |o: &[[f32; 2]]| energy(&o[bar + bar / 4..bar + bar / 2]);
    assert!(
        (first(&plain) - first(&ducked)).abs() < 1e-6,
        "bar 1 untouched"
    );
    assert!(
        second(&plain) > 1.0 && second(&ducked) < 1e-6,
        "bar 2 silenced: {} vs {}",
        second(&plain),
        second(&ducked)
    );
}

#[test]
fn empty_sampler_plays_a_test_tone() {
    let mut song = Song::default();
    song.instruments.push(Instrument::new(
        9,
        "S",
        InstrumentKind::Sampler { preset: None },
    ));
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(Note {
            instrument: 9,
            ..note(0, 4, 69)
        });
    assert!(energy(&render(&song, 1, false, RATE)) > 1.0);
    song.instruments.last_mut().unwrap().fl_plugin =
        Some(crate::sequence::FlPluginState::new("FLEX", b"preset"));
    assert_eq!(energy(&render(&song, 1, false, RATE)), 0.0);
}

/// `frames` frames of the song in 64-sample blocks (a tiny live buffer).
fn render64(song: &Song, song_mode: bool, frames: usize) -> Vec<[f32; 2]> {
    let mut e = Engine::new(RATE);
    let mut out = Vec::new();
    let mut buf = [0.0f32; 64 * 2];
    let mut pos = 0;
    while out.len() < frames {
        pos = e.process(song, 1, song_mode, pos, &mut buf, true);
        out.extend(buf.as_chunks::<2>().0.iter().map(|f| [f[0], f[1]]));
    }
    out.truncate(frames);
    out
}

/// A bar in frames at the song's tempo.
fn bar_frames(song: &Song) -> usize {
    (16.0 * seconds_per_step(song.tempo) * RATE as f64) as usize
}

/// Two bars of a held 0.5 DC tone, ready for automation clips.
fn held_tone_song() -> Song {
    let mut song = song_with(vec![[0.5; 2]; RATE as usize * 4], |_, _| {});
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = 2 * crate::sequence::BAR;
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 32, 60));
    song.clips.push(crate::sequence::Clip::new(1, 0, 0));
    song
}

/// An automation clip holding `value` over the second bar of `target`.
fn step_at_bar_two(song: &mut Song, id: u64, target: crate::automation::Target, value: f32) {
    let bar = crate::sequence::BAR;
    let mut auto = Pattern::new(id, "Step");
    auto.length = bar;
    auto.automation = Some(crate::automation::Envelope::flat(target, value, bar));
    song.patterns.push(auto.into());
    song.clips.push(crate::sequence::Clip::new(id, bar, 1));
}

/// The last frame after `blocks` 64-frame blocks of pattern 1 played from
/// the start (the smoothers settle well inside 150 blocks).
fn live_tail(e: &mut Engine, song: &Song, blocks: usize) -> [f32; 2] {
    // Restarting at 0 would stack a second note on the sounding one.
    e.stop();
    let mut buf = [0.0f32; 64 * 2];
    let mut pos = 0;
    for _ in 0..blocks {
        pos = e.process(song, 1, false, pos, &mut buf, true);
    }
    [buf[126], buf[127]]
}

fn near(got: [f32; 2], want: [f32; 2], what: &str) {
    assert!(
        (got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-4,
        "{what}: {got:?} vs {want:?}"
    );
}

#[test]
fn live_params_move_faders_pans_and_channels() {
    use crate::automation::Target;
    let song = held_tone_song();
    let mut e = Engine::new(RATE);
    near(live_tail(&mut e, &song, 150), [0.5, 0.5], "untouched");
    for (target, value, want) in [
        (Target::MixerVolume { track: 0 }, 0.2, [0.1, 0.1]),
        (Target::MixerPan { track: 0 }, 1.0, [0.0, 0.1]),
        (Target::ChannelVolume { inst: 4 }, 0.5, [0.0, 0.05]),
        (Target::MixerPan { track: 0 }, 0.0, [0.05, 0.05]),
        (Target::ChannelPan { inst: 4 }, -1.0, [0.05, 0.0]),
    ] {
        e.apply_live_param(target, value);
        // Cumulative: each step adds to the ones before it.
        near(live_tail(&mut e, &song, 150), want, &format!("{target:?}"));
    }
    e.clear_live_params();
    near(live_tail(&mut e, &song, 150), [0.5, 0.5], "cleared");
}

#[test]
fn a_live_param_updates_in_place_and_survives_stop() {
    use crate::automation::Target;
    let song = held_tone_song();
    let mut e = Engine::new(RATE);
    let t = Target::MixerVolume { track: 0 };
    e.apply_live_param(t, 0.2);
    e.apply_live_param(t, 0.4);
    assert_eq!(e.live_params.len(), 1, "one entry per control");
    e.stop();
    assert_eq!(e.live_params.len(), 1, "a fader moved while stopped holds");
    near(live_tail(&mut e, &song, 150), [0.2, 0.2], "after Play");
}

#[test]
fn live_params_respect_the_reserved_capacity() {
    use crate::automation::Target;
    let mut e = Engine::new(RATE);
    e.reserve(4, 64);
    let cap = e.live_params.capacity();
    assert!(cap >= MAX_LIVE_PARAMS);
    for track in 0..(cap as u16 + 50) {
        e.apply_live_param(Target::MixerVolume { track }, 0.5);
    }
    assert_eq!(
        e.live_params.len(),
        MAX_LIVE_PARAMS,
        "a full list drops, never grows"
    );
    assert_eq!(e.live_params.capacity(), cap);
    e.clear_live_params();
    assert_eq!(e.live_params.capacity(), cap, "clearing keeps the room");
    // An engine that never reserved still takes up to the cap.
    let mut offline = Engine::new(RATE);
    for track in 0..(MAX_LIVE_PARAMS as u16 + 10) {
        offline.apply_live_param(Target::MixerVolume { track }, 0.5);
    }
    assert_eq!(offline.live_params.len(), MAX_LIVE_PARAMS);
}

#[test]
fn a_live_fx_mix_and_param_change_the_sound() {
    use crate::automation::Target;
    let mut song = held_tone_song();
    // Balance at 0% volume is silent at full mix.
    let mut bal = crate::fx::FxSlot::new(crate::fx::FxKind::Balance);
    bal.params[0] = 0.0;
    song.mixer[0].fx.push(bal);
    let mut e = Engine::new(RATE);
    near(live_tail(&mut e, &song, 150), [0.0, 0.0], "silent balance");
    e.apply_live_param(
        Target::FxParam {
            track: 0,
            slot: 0,
            param: 0,
        },
        50.0,
    );
    near(
        live_tail(&mut e, &song, 150),
        [0.25, 0.25],
        "live volume 50%",
    );
    e.apply_live_param(Target::FxMix { track: 0, slot: 0 }, 0.0);
    near(
        live_tail(&mut e, &song, 150),
        [0.5, 0.5],
        "live mix fully dry",
    );
    e.clear_live_params();
    near(
        live_tail(&mut e, &song, 150),
        [0.0, 0.0],
        "back to the song",
    );
}

#[test]
fn automation_wins_over_live_params() {
    use crate::automation::Target;
    let mut song = held_tone_song();
    let mut bal = crate::fx::FxSlot::new(crate::fx::FxKind::Balance);
    bal.params[0] = 100.0;
    song.mixer[0].fx.push(bal);
    // Bar 1: master fader 0.5 and balance volume 50%, both automated.
    for (id, target, value) in [
        (7u64, Target::MixerVolume { track: 0 }, 0.5f32),
        (
            8,
            Target::FxParam {
                track: 0,
                slot: 0,
                param: 0,
            },
            50.0,
        ),
    ] {
        let mut clip = Pattern::new(id, "Held");
        clip.length = crate::sequence::BAR;
        clip.automation = Some(crate::automation::Envelope::flat(
            target,
            value,
            crate::sequence::BAR,
        ));
        song.patterns.push(clip.into());
        song.clips.push(crate::sequence::Clip::new(id, 0, 1));
    }
    let run = |live: &[(Target, f32)]| {
        let mut e = Engine::new(RATE);
        for &(t, v) in live {
            e.apply_live_param(t, v);
        }
        let mut buf = [0.0f32; 64 * 2];
        let mut pos = 0;
        for _ in 0..150 {
            pos = e.process(&song, 1, true, pos, &mut buf, true);
        }
        [buf[126], buf[127]]
    };
    let base = run(&[]);
    near(base, [0.5 * 0.5 * 0.5; 2], "automation alone");
    let both = [
        (Target::MixerVolume { track: 0 }, 1.0),
        (
            Target::FxParam {
                track: 0,
                slot: 0,
                param: 0,
            },
            100.0,
        ),
    ];
    assert_eq!(run(&both), base, "automated controls ignore live values");
    // A control no clip drives still takes the live value.
    let pan = [(Target::MixerPan { track: 0 }, 1.0)];
    near(run(&pan), [0.0, base[1]], "an undriven pan follows live");
}

#[test]
fn a_live_param_moves_a_stopped_live_note() {
    use crate::automation::Target;
    let song = song_with(vec![[0.5; 2]; RATE as usize * 4], |_, _| {});
    let mut e = Engine::new(RATE);
    let mut block = vec![0.0f32; 64 * 2];
    e.live_on(&song, 1, 4, 60, 100);
    for _ in 0..150 {
        e.process_live(&song, &mut block);
    }
    near([block[126], block[127]], [0.5, 0.5], "live note");
    e.apply_live_param(Target::MixerVolume { track: 0 }, 0.5);
    e.apply_live_param(Target::ChannelPan { inst: 4 }, 1.0);
    for _ in 0..150 {
        e.process_live(&song, &mut block);
    }
    near(
        [block[126], block[127]],
        [0.0, 0.25],
        "live params while stopped",
    );
}

#[test]
fn a_mixer_volume_step_ramps_smoothly_in_tiny_blocks() {
    use crate::automation::Target;
    let mut song = held_tone_song();
    // Master fader steps 1.0 -> 0.2 at bar 2.
    step_at_bar_two(&mut song, 7, Target::MixerVolume { track: 0 }, 0.2);
    let bar = bar_frames(&song);
    let out = render64(&song, true, 2 * bar);
    assert!(
        out[..bar].iter().all(|f| f[0] == 0.5 && f[1] == 0.5),
        "bar 1 untouched at unity"
    );
    // No single-sample click: every step is at most one one-pole move.
    let alpha = smooth_alpha(RATE as f64) as f32;
    let bound = 0.5 * 0.8 * alpha * 1.001;
    let max_delta = out[bar - 1..]
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).abs())
        .fold(0.0f32, f32::max);
    assert!(max_delta > 0.0, "the fader moved");
    assert!(max_delta <= bound, "click: {max_delta} > {bound}");
    // Settled to 0.5 * 0.2 well within 50 ms, exact shortly after.
    let settled = bar + (0.05 * RATE as f64) as usize;
    assert!(
        out[settled..settled + 64]
            .iter()
            .all(|f| (f[0] - 0.1).abs() < 1e-4),
        "not settled after 50 ms"
    );
    let exact = bar + (0.1 * RATE as f64) as usize;
    assert!(
        out[exact..exact + 64]
            .iter()
            .all(|f| (f[0] - 0.1).abs() < 1e-7),
        "never snapped to the target"
    );
}

#[test]
fn an_fx_mix_step_ramps_smoothly_in_tiny_blocks() {
    use crate::automation::Target;
    let mut song = held_tone_song();
    // A silent wet path: full mix is silence, no mix is the 0.5 tone.
    let mut bal = crate::fx::FxSlot::new(crate::fx::FxKind::Balance);
    bal.params[0] = 0.0;
    song.mixer[0].fx.push(bal);
    step_at_bar_two(&mut song, 7, Target::FxMix { track: 0, slot: 0 }, 0.0);
    let bar = bar_frames(&song);
    let out = render64(&song, true, 2 * bar);
    assert!(
        out[..bar].iter().all(|f| f[0] == 0.0),
        "full wet: the silent balance"
    );
    let alpha = smooth_alpha(RATE as f64) as f32;
    let bound = 0.5 * alpha * 1.001;
    let max_delta = out[bar - 1..]
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).abs())
        .fold(0.0f32, f32::max);
    assert!(max_delta > 0.0, "the mix moved");
    assert!(max_delta <= bound, "discontinuity: {max_delta} > {bound}");
    let settled = bar + (0.05 * RATE as f64) as usize;
    assert!(
        out[settled..settled + 64]
            .iter()
            .all(|f| (f[0] - 0.5).abs() < 1e-4),
        "not dry after 50 ms"
    );
}

#[test]
fn a_channel_volume_step_ramps_while_a_still_channel_stays_exact() {
    use crate::automation::Target;
    // A stationary channel at non-unity volume: 64-sample live blocks must
    // match the 512-sample export bit for bit.
    let mut still = held_tone_song();
    still
        .instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .volume = 0.7;
    let offline = render(&still, 1, false, RATE);
    // The export adds a silent tail block past the song; compare the song.
    let length = loop_frames(&still, 1, false, RATE) as usize;
    let live = render64(&still, false, length);
    assert_eq!(
        live,
        offline[..length],
        "a stationary channel stays bit-exact"
    );
    // The same channel automated: 1.0 -> 0.25 at bar 2.
    let mut moved = still.clone();
    moved
        .instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .volume = 1.0;
    step_at_bar_two(&mut moved, 7, Target::ChannelVolume { inst: 4 }, 0.25);
    let bar = bar_frames(&moved);
    let out = render64(&moved, true, 2 * bar);
    assert!(
        out[..bar].iter().all(|f| f[0] == 0.5),
        "bar 1 untouched at unity"
    );
    let alpha = smooth_alpha(RATE as f64) as f32;
    let bound = 0.5 * 0.75 * alpha * 1.001;
    let max_delta = out[bar - 1..]
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).abs())
        .fold(0.0f32, f32::max);
    assert!(max_delta > 0.0, "the volume moved");
    assert!(max_delta <= bound, "discontinuity: {max_delta} > {bound}");
    let settled = bar + (0.05 * RATE as f64) as usize;
    assert!(
        out[settled..settled + 64]
            .iter()
            .all(|f| (f[0] - 0.125).abs() < 1e-4),
        "not settled after 50 ms"
    );
}

#[test]
fn automated_fx_params_glide_continuous_and_snap_discrete() {
    use crate::automation::Target;
    use crate::sequence::FX_SLOTS;
    // A 6 kHz tone: bright enough that closing the cutoff is audible.
    let bright: Vec<[f32; 2]> = (0..RATE as usize * 4)
        .map(|i| {
            let s = ((i as f64 * std::f64::consts::FRAC_PI_4).sin() * 0.5) as f32;
            [s; 2]
        })
        .collect();
    let mut song = song_with(bright, |_, _| {});
    song.instruments
        .iter_mut()
        .find(|i| i.id == 4)
        .unwrap()
        .mixer = 1;
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = 2 * crate::sequence::BAR;
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 32, 60));
    song.clips.push(crate::sequence::Clip::new(1, 0, 0));
    song.mixer[1]
        .fx
        .push(crate::fx::FxSlot::new(crate::fx::FxKind::Filter));
    song.mixer[2]
        .fx
        .push(crate::fx::FxSlot::new(crate::fx::FxKind::Delay));
    // Cutoff (continuous Hz) 10 kHz -> 200 Hz; delay time (Steps) 4 -> 1.
    for (id, target, from, to) in [
        (
            7u64,
            Target::FxParam {
                track: 1,
                slot: 0,
                param: 1,
            },
            10000.0f32,
            200.0f32,
        ),
        (
            8,
            Target::FxParam {
                track: 2,
                slot: 0,
                param: 0,
            },
            4.0,
            1.0,
        ),
    ] {
        let mut first = Pattern::new(id, "From");
        first.length = crate::sequence::BAR;
        first.automation = Some(crate::automation::Envelope::flat(
            target,
            from,
            crate::sequence::BAR,
        ));
        song.patterns.push(first.into());
        song.clips.push(crate::sequence::Clip::new(id, 0, 1));
        step_at_bar_two(&mut song, id + 2, target, to);
    }
    let bar = bar_frames(&song);
    let mut e = Engine::new(RATE);
    let mut buf = [0.0f32; 64 * 2];
    let mut pos = 0;
    let rms =
        |b: &[f32]| (b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / b.len() as f64).sqrt();
    let mut before = 0.0;
    for _ in 0..bar / 64 {
        pos = e.process(&song, 1, true, pos, &mut buf, true);
        before = rms(&buf);
    }
    let (fi, di) = (FX_SLOTS, 2 * FX_SLOTS);
    let cut = |e: &Engine| e.fx_param_state[fi].as_ref().unwrap().1[1];
    let time = |e: &Engine| e.fx_param_state[di].as_ref().unwrap().1[0];
    // The first automated block snaps to the envelope (no initial lag).
    assert_eq!(cut(&e), 10000.0);
    assert_eq!(time(&e), 4.0);
    // One 64-frame block into bar 2: the cutoff glides, the steps snap.
    pos = e.process(&song, 1, true, pos, &mut buf, true);
    let first = rms(&buf);
    let alpha_block = 1.0 - (-64.0f32 / (SMOOTH_TAU_SEC as f32 * RATE as f32)).exp();
    let want = 10000.0 + (200.0 - 10000.0) * alpha_block;
    assert!(
        (cut(&e) - want).abs() < 0.5,
        "one block of glide: {} vs {want}",
        cut(&e)
    );
    assert!(cut(&e) > 5000.0, "not halfway in one block");
    assert_eq!(time(&e), 1.0, "a Steps parameter snaps at once");
    assert!(
        first > before * 0.5,
        "the sound did not jump to the closed filter: {first} vs {before}"
    );
    // Well inside 100 ms the cutoff has settled exactly, and the sound with it.
    let mut late = 0.0;
    for _ in 0..(RATE as usize / 10 / 64) {
        pos = e.process(&song, 1, true, pos, &mut buf, true);
        late = rms(&buf);
    }
    assert_eq!(cut(&e), 200.0);
    assert_eq!(time(&e), 1.0);
    assert!(late < before * 0.1, "the cutoff closed: {late} vs {before}");
}

// ------------------------------------------------ DirectWave P2/P3: round robin, voice FX, program LFOs and sends

fn sine_frames(seconds: f64, hz: f64) -> Vec<[f32; 2]> {
    (0..(RATE as f64 * seconds) as usize)
        .map(|i| {
            let v = (std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin() as f32 * 0.5;
            [v, v]
        })
        .collect()
}

/// The Bass channel's preset with `n` full-range zones of DC `0.1 * (i + 1)`,
/// all in trigger group 1 under `mode`, plus the program shell.
fn round_robin_song(n: usize, mode: crate::sampler::TriggerMode) -> Song {
    let mut song = song_with(vec![[0.1; 2]; 64], |_, _| {});
    let mut preset = song
        .instrument(4)
        .unwrap()
        .sampler_preset()
        .unwrap()
        .clone();
    for i in 0..n {
        let mut z = preset.zones[0].clone();
        z.frames = Arc::new(vec![[0.1 * (i + 1) as f32; 2]; 64]);
        z.params.trigger_group = 1;
        z.params.trigger_mode = mode;
        if i == 0 {
            preset.zones[0] = z;
        } else {
            preset.zones.push(z);
        }
    }
    song.set_sampler_preset(4, preset).unwrap();
    song
}

/// Zones that start for note id `note`, in the order they were pushed.
fn started_zones(e: &mut Engine, song: &Song, note: u64) -> Vec<usize> {
    let preset = song.instrument(4).unwrap().sampler_preset().unwrap();
    let before = e.voices.len();
    e.start_zones(preset, Voice::new(4, note, Source::Tone, 60, 100, 1.0));
    e.voices[before..]
        .iter()
        .map(|v| match v.source {
            Source::Zone { zone } => zone,
            _ => unreachable!(),
        })
        .collect()
}

#[test]
fn cycle_trigger_group_alternates_zones_in_order() {
    let song = round_robin_song(3, crate::sampler::TriggerMode::Cycle);
    let mut e = Engine::new(RATE);
    let picks: Vec<usize> = (1..=6)
        .map(|n| {
            let z = started_zones(&mut e, &song, n);
            assert_eq!(z.len(), 1, "one zone of the group plays");
            z[0]
        })
        .collect();
    assert_eq!(picks, [0, 1, 2, 0, 1, 2]);
    // A stop starts the cycle over.
    e.stop();
    assert_eq!(started_zones(&mut e, &song, 99), [0]);
}

#[test]
fn avoid_previous_never_repeats_and_random_is_deterministic() {
    let song = round_robin_song(3, crate::sampler::TriggerMode::AvoidPrevious);
    let mut e = Engine::new(RATE);
    let picks: Vec<usize> = (1..=20)
        .map(|n| started_zones(&mut e, &song, n)[0])
        .collect();
    assert!(picks.windows(2).all(|w| w[0] != w[1]), "{picks:?}");
    assert!(
        (0..3).all(|z| picks.contains(&z)),
        "all zones get used: {picks:?}"
    );
    // One zone only: nothing to avoid, it plays every time.
    let one = round_robin_song(1, crate::sampler::TriggerMode::AvoidPrevious);
    let mut e1 = Engine::new(RATE);
    assert!((1..5).all(|n| started_zones(&mut e1, &one, n) == [0]));
    // Random: same notes, same picks, in a fresh engine.
    let song = round_robin_song(4, crate::sampler::TriggerMode::Random);
    let run = || {
        let mut e = Engine::new(RATE);
        (1..=16)
            .map(|n| started_zones(&mut e, &song, n)[0])
            .collect::<Vec<_>>()
    };
    let (a, b) = (run(), run());
    assert_eq!(a, b);
    assert!(a.iter().any(|z| *z != a[0]), "not constant: {a:?}");
}

#[test]
fn zones_outside_a_group_or_in_normal_mode_always_play() {
    let mut song = round_robin_song(3, crate::sampler::TriggerMode::Cycle);
    let mut preset = song
        .instrument(4)
        .unwrap()
        .sampler_preset()
        .unwrap()
        .clone();
    preset.zones[2].params.trigger_group = 0; // always plays
    preset.zones[1].params.trigger_mode = crate::sampler::TriggerMode::Normal; // plays too
    song.set_sampler_preset(4, preset).unwrap();
    let mut e = Engine::new(RATE);
    // Zone 1 (Normal) and 2 (group 0) every note; zone 0 is alone in its group.
    for n in 1..=3 {
        let mut z = started_zones(&mut e, &song, n);
        z.sort();
        assert_eq!(z, [0, 1, 2]);
    }
}

#[test]
fn voice_fx_change_the_sound_stay_bounded_and_off_means_identical() {
    use crate::sampler::VoiceFx;
    let tone = sine_frames(1.0, 440.0);
    let render_fx = |fx: VoiceFx| {
        let mut song = song_with(tone.clone(), |z, _| z.params.voice_fx = fx);
        std::sync::Arc::make_mut(&mut song.patterns[0])
            .notes
            .push(note(0, 8, 60));
        render(&song, 1, false, RATE)
    };
    let dry = render_fx(VoiceFx::default());
    // Every parameter moved, every mix off: bit-identical to the plain voice.
    let off = render_fx(VoiceFx {
        ringmod_rate: 1234.0,
        decimator_rate: 0.9,
        quantizer_bits: 3.0,
        phaser_freq: 7.0,
        ..VoiceFx::default()
    });
    assert_eq!(dry, off);
    let cases: [(&str, VoiceFx); 4] = [
        (
            "ringmod",
            VoiceFx {
                ringmod_mix: 1.0,
                ..VoiceFx::default()
            },
        ),
        (
            "decimator",
            VoiceFx {
                decimator_mix: 1.0,
                decimator_rate: 1.0,
                ..VoiceFx::default()
            },
        ),
        (
            "quantizer",
            VoiceFx {
                quantizer_mix: 1.0,
                quantizer_bits: 2.0,
                ..VoiceFx::default()
            },
        ),
        (
            "phaser",
            VoiceFx {
                phaser_mix: 1.0,
                phaser_freq: 2.0,
                ..VoiceFx::default()
            },
        ),
    ];
    let window = 2000..RATE as usize / 2;
    for (name, fx) in cases {
        assert!(fx.active() && fx.validate().is_ok());
        let wet = render_fx(fx);
        assert_eq!(wet.len(), dry.len(), "{name}: same length");
        assert!(
            wet.iter()
                .flatten()
                .all(|v| v.is_finite() && v.abs() <= 1.0),
            "{name}: finite and bounded"
        );
        let diff: f64 = wet[window.clone()]
            .iter()
            .zip(&dry[window.clone()])
            .map(|(a, b)| ((a[0] - b[0]) as f64).powi(2))
            .sum();
        assert!(diff > 1.0, "{name}: audibly different, diff {diff}");
        assert!(energy(&wet[window.clone()]) > 1.0, "{name}: still sounds");
    }
}

#[test]
fn decimator_holds_and_quantizer_snaps_to_levels() {
    use crate::sampler::VoiceFx;
    let tone = sine_frames(0.5, 440.0);
    let render_fx = |fx: VoiceFx| {
        let mut song = song_with(tone.clone(), |z, _| z.params.voice_fx = fx);
        std::sync::Arc::make_mut(&mut song.patterns[0])
            .notes
            .push(note(0, 4, 60));
        render(&song, 1, false, RATE)
    };
    // Full decimation: runs of 64 equal frames.
    let dec = render_fx(VoiceFx {
        decimator_mix: 1.0,
        decimator_rate: 1.0,
        ..VoiceFx::default()
    });
    let runs = dec[1000..3000].windows(2).filter(|w| w[0] == w[1]).count();
    assert!(runs > 1900, "held between captures: {runs}");
    // 2 bits: levels of 1/2 -> only multiples of 0.5 (the sine peaks at 0.5).
    let q = render_fx(VoiceFx {
        quantizer_mix: 1.0,
        quantizer_bits: 2.0,
        ..VoiceFx::default()
    });
    assert!(
        q[1000..3000]
            .iter()
            .all(|f| (f[0] * 2.0 - (f[0] * 2.0).round()).abs() < 1e-6)
    );
}

#[test]
fn program_lfos_modulate_gain_and_pitch() {
    use crate::sampler::{ModSource as S, ModTarget as T};
    let dc = vec![[0.5f32; 2]; RATE as usize];
    let mut song = song_with(dc.clone(), |z, p| {
        p.lfo[0].rate = 8.0;
        z.params.route(S::ProgLfo1, T::Gain, -1.0);
    });
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 8, 60));
    let out = render(&song, 1, false, RATE);
    let (lo, hi) = out[1000..RATE as usize / 2]
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), s| (a.min(s[0]), b.max(s[0])));
    assert!(hi - lo > 0.3, "program LFO 1 tremolo swings: {lo}..{hi}");
    // The zone's own LFO 1 is left alone: nothing routed from it, no swing.
    let mut plain = song_with(dc, |z, p| {
        p.lfo[0].rate = 8.0;
        z.params.route(S::Lfo1, T::Gain, -1.0);
        z.params.lfo[0].rate = 0.01;
    });
    std::sync::Arc::make_mut(&mut plain.patterns[0])
        .notes
        .push(note(0, 8, 60));
    let flat = render(&plain, 1, false, RATE);
    let (lo2, hi2) = flat[1000..RATE as usize / 2]
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), s| (a.min(s[0]), b.max(s[0])));
    assert!(hi2 - lo2 < 0.05, "zone LFO is independent: {lo2}..{hi2}");
    // Program LFO 2 to pitch bends a ramp: differs from the unmodulated render.
    let ramp: Vec<[f32; 2]> = (0..RATE as usize)
        .map(|i| [(i % 100) as f32 / 100.0 - 0.5; 2])
        .collect();
    let run = |route: bool| {
        let mut song = song_with(ramp.clone(), |z, p| {
            p.lfo[1].rate = 5.0;
            if route {
                z.params.route(S::ProgLfo2, T::Pitch, 0.5);
            }
        });
        std::sync::Arc::make_mut(&mut song.patterns[0])
            .notes
            .push(note(0, 8, 60));
        render(&song, 1, false, RATE)
    };
    let (bent, straight) = (run(true), run(false));
    assert!(bent.iter().flatten().all(|v| v.is_finite()));
    assert_ne!(bent, straight);
}

#[test]
fn program_fx_transform_and_ring_on_after_the_note() {
    use crate::sampler::ProgramFx;
    // A 0.1 s burst: the note (1 step = 0.125 s) and sample end before 0.2 s.
    let burst = sine_frames(0.1, 330.0);
    let render_fx = |fx: ProgramFx| {
        let mut song = song_with(burst.clone(), |_, p| p.fx = fx);
        std::sync::Arc::make_mut(&mut song.patterns[0])
            .notes
            .push(note(0, 1, 60));
        render(&song, 1, false, RATE)
    };
    let dry = render_fx(ProgramFx::default());
    let tail = |o: &[[f32; 2]]| energy(&o[RATE as usize * 6 / 10..o.len().min(RATE as usize * 2)]);
    assert!(tail(&dry) < 1e-9, "dry: silent after the note");
    let first = |o: &[[f32; 2]]| o[..RATE as usize].to_vec();
    let d = ProgramFx::default;
    for (name, fx) in [
        ("drive", ProgramFx { drive: 1.0, ..d() }),
        ("chorus", ProgramFx { chorus: 1.0, ..d() }),
        ("delay", ProgramFx { delay: 1.0, ..d() }),
        ("reverb", ProgramFx { reverb: 1.0, ..d() }),
    ] {
        assert!(fx.active() && fx.validate().is_ok());
        let wet = render_fx(fx);
        assert!(wet.iter().flatten().all(|v| v.is_finite()), "{name}");
        assert_ne!(first(&wet), first(&dry), "{name}: changes the sound");
        match name {
            "delay" | "reverb" => {
                assert!(
                    tail(&wet) > 1e-4,
                    "{name}: rings after the note: {}",
                    tail(&wet)
                );
                assert!(
                    wet.len() > dry.len(),
                    "{name}: the export waits for the tail"
                );
            }
            _ => {}
        }
    }
    // Left echoes after ~0.35 s, right after ~0.26 s.
    let echo = render_fx(ProgramFx { delay: 1.0, ..d() });
    let at = |ch: usize, a: f64, b: f64| -> f64 {
        echo[(a * RATE as f64) as usize..(b * RATE as f64) as usize]
            .iter()
            .map(|f| (f[ch] as f64).powi(2))
            .sum()
    };
    assert!(
        at(0, 0.36, 0.44) > 100.0 * at(0, 0.22, 0.34).max(1e-12),
        "left echo at 0.35 s"
    );
    assert!(
        at(1, 0.27, 0.35) > 100.0 * at(1, 0.15, 0.25).max(1e-12),
        "right echo at 0.26 s"
    );
}

#[test]
fn program_fx_off_touches_nothing_and_is_block_size_independent() {
    use crate::sampler::ProgramFx;
    // Defaults: the sample comes out as is, and no effect entry is ever claimed.
    let mut song = song_with(vec![[0.5; 2]; 4000], |_, p| p.fx = ProgramFx::default());
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 8, 60));
    let mut e = Engine::new(RATE);
    let mut buf = vec![0.0f32; 512 * 2];
    e.process(&song, 1, false, 0, &mut buf, false);
    assert!(buf[..400].iter().all(|v| *v == 0.5), "plain pass-through");
    assert!(e.sampler_fx.iter().all(|c| c.inst.is_none() && !c.ringing));
    // Effects on: the result does not depend on the block size.
    let burst = sine_frames(0.2, 300.0);
    let mut song = song_with(burst, |_, p| {
        p.fx = ProgramFx {
            drive: 0.5,
            chorus: 0.6,
            delay: 0.5,
            reverb: 0.5,
        }
    });
    std::sync::Arc::make_mut(&mut song.patterns[0])
        .notes
        .push(note(0, 2, 60));
    let run = |block: usize| {
        let mut e = Engine::new(RATE);
        let mut out = Vec::new();
        let mut buf = vec![0.0f32; block * 2];
        let mut at = 0;
        while out.len() < RATE as usize * 2 {
            at = e.process(&song, 1, false, at, &mut buf, false);
            out.extend_from_slice(&buf);
        }
        out.truncate(RATE as usize * 2);
        out
    };
    assert_eq!(run(512), run(256));
    // Turning the effects off frees the entry once the channel is told so.
    let mut off = song.clone();
    let mut preset = off.instrument(4).unwrap().sampler_preset().unwrap().clone();
    preset.program.fx = ProgramFx::default();
    off.set_sampler_preset(4, preset).unwrap();
    let mut e = Engine::new(RATE);
    let mut buf = vec![0.0f32; 512 * 2];
    e.process(&song, 1, false, 0, &mut buf, false);
    assert!(e.sampler_fx.iter().any(|c| c.inst == Some(4)));
    e.process(&off, 1, false, 512, &mut buf, false);
    assert!(e.sampler_fx.iter().all(|c| c.inst.is_none()));
}
