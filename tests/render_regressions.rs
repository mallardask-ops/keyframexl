//! Offline render regression suite (issue #37).
//!
//! A small corpus of built-in songs is rendered and checked for:
//!
//! * bit-exact determinism between repeated renders on this machine, and
//! * bit-exact renders after a `save -> load` round trip through a real
//!   `.kfxl` file, and
//! * portable health invariants (finite, no subnormals, bounded peak/RMS).
//!
//! Deliberately no hardcoded reference hashes: `sin`/`cos`/`exp`/`pow`
//! can differ by 1 ULP between Linux libm and Windows MSVC, so a stored
//! checksum would be a cross-platform coin flip. Same-platform byte
//! equality plus loose portable bounds catch real regressions without
//! flaking on the other OS.

use std::sync::atomic::AtomicBool;

use keyframexl::fx::{FxKind, FxSlot};
use keyframexl::project_io;
use keyframexl::render::{Tail, peak, render_audio};
use keyframexl::sampler::{SamplePreset, Stretch, StretchMode};
use keyframexl::sequence::{BAR, InstrumentKind, Note, Song};
use keyframexl::synth::SynthPatch;

fn render(song: &Song) -> Vec<[f32; 2]> {
    let pattern = song.patterns.first().map_or(1, |p| p.id);
    render_audio(
        song,
        pattern,
        false,
        Tail::Cut,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .expect("offline render must not be cancelled")
}

fn to_bytes(frames: &[[f32; 2]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frames.len() * 8);
    for frame in frames {
        out.extend_from_slice(&frame[0].to_le_bytes());
        out.extend_from_slice(&frame[1].to_le_bytes());
    }
    out
}

fn rms(frames: &[[f32; 2]]) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    let energy: f64 = frames
        .iter()
        .map(|f| f64::from(f[0]) * f64::from(f[0]) + f64::from(f[1]) * f64::from(f[1]))
        .sum();
    (energy / (2 * frames.len()) as f64).sqrt()
}

/// Portable health bounds: never a specific level (that would chase libm
/// ULPs across OSes), only "finite, flushed, bounded, and audible where
/// notes exist".
fn assert_clean(frames: &[[f32; 2]], context: &str) {
    assert!(!frames.is_empty(), "{context}: empty render");
    for frame in frames {
        assert!(
            frame[0].is_finite() && frame[1].is_finite(),
            "{context}: non-finite sample {frame:?}"
        );
        assert!(
            !frame[0].is_subnormal() && !frame[1].is_subnormal(),
            "{context}: subnormal sample {frame:?}"
        );
    }
    let peak = peak(frames);
    let level = rms(frames);
    // Generous ceilings: the point is catching gain explosions/NaN leaks,
    // not policing mix levels across synth patches and FX defaults.
    assert!(peak.is_finite() && peak < 16.0, "{context}: peak {peak}");
    assert!(level.is_finite() && level < 4.0, "{context}: rms {level}");
}

fn assert_audible(frames: &[[f32; 2]], context: &str) {
    assert_clean(frames, context);
    let peak = peak(frames);
    let level = rms(frames);
    assert!(peak > 0.01, "{context}: expected sound, peak {peak}");
    assert!(
        level > 0.001,
        "{context}: expected audible RMS, got {level}"
    );
}

fn assert_deterministic(song: &Song, context: &str) {
    let first = render(song);
    let second = render(song);
    assert_eq!(
        to_bytes(&first),
        to_bytes(&second),
        "{context}: repeated renders differ"
    );
}

fn assert_round_trip(song: &Song, context: &str) {
    let before = render(song);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roundtrip.kfxl");
    project_io::save(song, &path).unwrap();
    let reopened = project_io::open(&path).unwrap();
    reopened.validate().unwrap();
    let after = render(&reopened);
    assert_eq!(before.len(), after.len(), "{context}: length changed");
    assert_eq!(
        to_bytes(&before),
        to_bytes(&after),
        "{context}: render changed after save/load"
    );
}

/// Tide synth (factory patch) through a built-in FX chain on Master.
fn tide_fx_song() -> Song {
    let mut song = Song::default();
    let id = song.add_channel(
        "Tide",
        InstrumentKind::Synth {
            patch: SynthPatch::factory(1),
        },
    );
    song.add_note(1, Note::new(id, 0, BAR, 60, 110));
    song.add_note(1, Note::new(id, BAR, BAR, 64, 100));
    song.add_note(1, Note::new(id, 2 * BAR, BAR, 67, 100));
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = 3 * BAR;
    song.mixer[0].fx.push(FxSlot::new(FxKind::Delay));
    song.mixer[0].fx.push(FxSlot::new(FxKind::Reverb));
    song.mixer[0].fx.push(FxSlot::new(FxKind::Compressor));
    song
}

/// Sampler playing a tone stretched 1.5x with the pitch kept.
fn sampler_stretch_song() -> Song {
    let frames: Vec<[f32; 2]> = (0..48_000)
        .map(|i| {
            let v = (i as f32 * 0.09).sin() * 0.4;
            [v, v]
        })
        .collect();
    let mut preset = SamplePreset::from_sample("Tone", 48_000, frames);
    preset.zones[0].stretch = Stretch {
        mode: StretchMode::Time,
        amount: 1.5,
        ..Stretch::default()
    };
    let mut song = Song::default();
    let id = song.add_channel("Sampler", InstrumentKind::Sampler { preset: None });
    song.set_sampler_preset(id, preset).unwrap();
    std::sync::Arc::make_mut(&mut song.patterns[0]).length = 2 * BAR;
    song.add_note(1, Note::new(id, 0, 2 * BAR, 60, 110));
    song
}

#[test]
fn demo_render_is_deterministic_and_clean() {
    let song = Song::demo();
    let frames = render(&song);
    assert_audible(&frames, "demo");
    assert_deterministic(&song, "demo");
}

#[test]
fn demo_render_survives_save_load_round_trip() {
    let song = Song::demo();
    assert_round_trip(&song, "demo");
    assert_audible(&render(&song), "demo round trip");
}

#[test]
fn tide_with_fx_chain_renders_deterministically() {
    let song = tide_fx_song();
    song.validate().unwrap();
    let frames = render(&song);
    assert_audible(&frames, "tide+fx");
    assert_deterministic(&song, "tide+fx");
}

#[test]
fn tide_with_fx_chain_survives_save_load_round_trip() {
    let song = tide_fx_song();
    assert_round_trip(&song, "tide+fx");
}

#[test]
fn sampler_with_stretch_renders_deterministically() {
    let song = sampler_stretch_song();
    song.validate().unwrap();
    let frames = render(&song);
    assert_audible(&frames, "sampler stretch");
    assert_deterministic(&song, "sampler stretch");
}

#[test]
fn sampler_with_stretch_survives_save_load_round_trip() {
    let song = sampler_stretch_song();
    assert_round_trip(&song, "sampler stretch");
}

#[test]
fn silent_song_renders_bit_exact_silence() {
    let song = Song::default();
    let frames = render(&song);
    assert_clean(&frames, "silent");
    assert_eq!(peak(&frames), 0.0, "a song with no notes must be silent");
    assert_deterministic(&song, "silent");
    assert_round_trip(&song, "silent");
}
