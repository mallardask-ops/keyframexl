use crate::fx::{FxKind, FxSlot};
use crate::sequence::{Note, STEP, Send, Song, render};

fn peak(v: &[[f32; 2]]) -> f32 {
    v.iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0, f32::max)
}

fn kick() -> Song {
    let mut s = Song::default();
    s.add_note(1, Note::new(1, 0, STEP, 60, 100));
    s
}

#[test]
fn channel_through_an_insert_follows_its_fader_and_mute() {
    let dry = render(&kick(), 1, false);
    let mut s = kick();
    s.instruments[0].mixer = 3;
    assert_eq!(render(&s, 1, false), dry, "unity insert changes nothing");
    s.mixer[3].volume = 0.5;
    let half = render(&s, 1, false);
    assert!((peak(&half) / peak(&dry) - 0.5).abs() < 0.02);
    s.mixer[3].muted = true;
    assert_eq!(peak(&render(&s, 1, false)), 0.0);
    s.mixer[3].muted = false;
    s.mixer[0].muted = true;
    assert_eq!(peak(&render(&s, 1, false)), 0.0, "master mute silences all");
}

#[test]
fn taps_record_exactly_what_the_track_plays_and_silence_when_muted() {
    let mut s = kick();
    s.instruments[0].mixer = 2;
    s.mixer[2].volume = 0.5;
    s.mixer[4].muted = true;
    let mut e = super::Engine::new(48_000);
    e.reserve(s.mixer.len(), 512);
    let (tx, mut master) = rtrb::RingBuffer::new(48_000);
    e.add_tap(super::Tap {
        track: 0,
        tx,
        dropped: 0,
    })
    .ok()
    .unwrap();
    let (tx, mut muted) = rtrb::RingBuffer::new(48_000);
    e.add_tap(super::Tap {
        track: 4,
        tx,
        dropped: 0,
    })
    .ok()
    .unwrap();
    let mut out = vec![0.0f32; 1024];
    let mut heard = Vec::new();
    let mut at = 0;
    for _ in 0..20 {
        at = e.process(&s, 1, false, at, &mut out, true);
        heard.extend(out.as_chunks::<2>().0.iter().map(|f| [f[0], f[1]]));
    }
    let taken: Vec<[f32; 2]> = std::iter::from_fn(|| master.pop().ok()).collect();
    assert_eq!(
        taken, heard,
        "the Master tap is the output, frame for frame"
    );
    assert!(peak(&taken) > 0.0);
    let silent: Vec<[f32; 2]> = std::iter::from_fn(|| muted.pop().ok()).collect();
    assert_eq!(silent.len(), heard.len(), "a muted armed track keeps time");
    assert_eq!(peak(&silent), 0.0);
    while e.take_tap().is_some() {}
    e.process(&s, 1, false, at, &mut out, true);
    assert!(master.pop().is_err(), "stopped taps get nothing");
}

#[test]
fn sep_narrows_to_mono_and_skips_at_zero() {
    let mut s = kick();
    s.instruments[0].pan = 0.8;
    s.instruments[0].mixer = 1;
    let dry = render(&s, 1, false);
    s.mixer[1].sep = 0.0;
    assert_eq!(render(&s, 1, false), dry);
    s.mixer[1].sep = -1.0;
    let mono = render(&s, 1, false);
    assert!(
        mono.iter().all(|f| (f[0] - f[1]).abs() < 1e-6),
        "sep -100% is mono"
    );
    assert!(
        dry.iter().any(|f| (f[0] - f[1]).abs() > 1e-3),
        "the dry kick was panned"
    );
    s.mixer[1].sep = 1.5;
    assert!(s.validate().is_err());
}

#[test]
fn strip_eq_is_silent_when_flat_and_shapes_when_turned() {
    let dry = render(&kick(), 1, false);
    let mut s = kick();
    s.instruments[0].mixer = 2;
    s.mixer[2].eq = [0.0; 3];
    assert_eq!(render(&s, 1, false), dry, "a flat EQ is skipped");
    s.mixer[2].eq = [-18.0, 0.0, 0.0];
    s.validate().unwrap();
    let cut = render(&s, 1, false);
    assert!(
        peak(&cut) < peak(&dry) * 0.9,
        "a kick loses level when its lows are cut"
    );
    let text = ron::to_string(&s.mixer[2]).unwrap();
    assert!(
        ron::from_str::<crate::sequence::MixerTrack>(&text)
            .unwrap()
            .eq
            == [-18.0, 0.0, 0.0]
    );
    s.mixer[2].eq = [30.0, 0.0, 0.0];
    assert!(s.validate().is_err(), "EQ gains stay within ±18 dB");
}

#[test]
fn a_send_back_to_an_earlier_insert_is_heard_the_same_block() {
    let dry = render(&kick(), 1, false);
    // Channel → insert 3 → (send) insert 2 → Master: insert 3 must mix first.
    let mut s = kick();
    s.instruments[0].mixer = 3;
    s.mixer[3].to_master = false;
    s.mixer[3].sends.push(Send { to: 2, level: 1.0 });
    s.validate().unwrap();
    let back = render(&s, 1, false);
    assert!(peak(&dry) > 0.0);
    assert!(
        (peak(&back) - peak(&dry)).abs() < 1e-4,
        "{} vs {}",
        peak(&back),
        peak(&dry)
    );
    // Same timing as the dry kick: no block of delay.
    let onset = |v: &[[f32; 2]]| v.iter().position(|f| f[0].abs() > 1e-4);
    assert_eq!(onset(&back), onset(&dry));
    // A longer chain backwards: 5 → 4 → 1 → Master.
    let mut s = kick();
    s.instruments[0].mixer = 5;
    for (from, to) in [(5usize, 4u16), (4, 1)] {
        s.mixer[from].to_master = false;
        s.mixer[from].sends.push(Send { to, level: 1.0 });
    }
    s.validate().unwrap();
    assert!((peak(&render(&s, 1, false)) - peak(&dry)).abs() < 1e-4);
}

#[test]
fn sends_reach_a_later_insert_without_the_master_route() {
    let dry = render(&kick(), 1, false);
    let mut s = kick();
    s.instruments[0].mixer = 1;
    s.mixer[1].to_master = false;
    assert_eq!(peak(&render(&s, 1, false)), 0.0, "no route, no sound");
    s.mixer[1].sends.push(Send { to: 2, level: 1.0 });
    s.validate().unwrap();
    let sent = render(&s, 1, false);
    assert!((peak(&sent) - peak(&dry)).abs() < 1e-4);
    // A send backwards would make a loop: refused.
    s.mixer[2].sends.push(Send { to: 1, level: 1.0 });
    assert!(s.validate().is_err());
}

#[test]
fn insert_effects_run_and_master_limiter_holds_the_ceiling() {
    let mut s = kick();
    s.instruments[0].volume = 1.25;
    let mut lim = FxSlot::new(FxKind::Limiter);
    lim.params[0] = 12.0;
    lim.params[1] = -12.0;
    s.mixer[0].fx.push(lim);
    s.validate().unwrap();
    let out = render(&s, 1, false);
    let ceil = 10f32.powf(-12.0 / 20.0);
    assert!(peak(&out) <= ceil + 1e-5, "peak {}", peak(&out));
    assert!(peak(&out) > ceil * 0.8);
    // A bypassed slot does nothing.
    s.mixer[0].fx[0].enabled = false;
    assert!(peak(&render(&s, 1, false)) > ceil * 1.1);
}

#[test]
fn mixer_survives_save_and_load() {
    let mut s = kick();
    s.mixer[2].fx.push(FxSlot::new(FxKind::Reverb));
    s.mixer[2].name = "Drums".into();
    let back: Song = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
    assert_eq!(back.mixer, s.mixer);
}
