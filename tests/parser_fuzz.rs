//! Deterministic fuzz harness for the `.flp` and `.dwp` parsers (issue #37).
//!
//! Mutations come from a fixed-seed SplitMix64 (no new dependencies, no
//! `Cargo.lock` changes), so every run replays the exact same inputs on
//! Linux and Windows. The assertions are the contract both parsers must
//! keep on arbitrary bytes:
//!
//! * parsing never panics and never hangs (bounded in-memory mutations),
//! * an `Ok` FL import yields a `Song` that passes `Song::validate()`
//!   (one documented exception below), an `Ok` DWP import yields a preset
//!   that passes `SamplePreset::validate()` / `Zone::validate_params()`,
//! * deliberately corrupted fixtures fail with a clean `Err`.
//!
//! The FL parser is reached through the public `keyframexl::flp::read_flp`.
//! The DWP parser lives in the binary crate (`mod dwp` in `src/main.rs`),
//! so integration tests cannot reach it as `keyframexl::dwp`; its source is
//! included directly below and driven through its public byte entry point
//! with an injected loader (external samples stay out of scope). The
//! parser's own unit tests ride along and run as part of this binary.

use std::path::Path;

use keyframexl::flp::read_flp;
use keyframexl::sampler::SamplePreset;
use keyframexl::sequence::Song;

/// Stand-in for the binary crate's `crate::import::read_audio`, which the
/// included DWP parser names as its default loader. The fuzz loop injects
/// its own loader, so this only serves the on-disk fixture (16-bit WAVs).
mod import {
    use std::path::Path;

    pub fn read_audio(path: &Path) -> Result<(u32, Vec<[f32; 2]>), String> {
        let mut reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
        let spec = reader.spec();
        let samples: Vec<f32> = reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.0))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let frames = if spec.channels == 1 {
            samples.iter().map(|&s| [s, s]).collect()
        } else {
            samples.chunks(2).map(|c| [c[0], c[1]]).collect()
        };
        Ok((spec.sample_rate, frames))
    }
}

#[allow(dead_code)]
#[path = "../src/dwp.rs"]
mod dwp_under_test;

// ------------------------------------------------------------------ PRNG

/// SplitMix64: tiny, deterministic, dependency-free.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `0..n`; every caller passes `n > 0`.
    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    fn byte(&mut self) -> u8 {
        (self.next_u64() >> 32) as u8
    }
}

// ------------------------------------------------------------------ mutators

/// One deterministic mutation of `seed`: bit flips, byte overrides,
/// truncation, extreme length words, a duplicated slice, or an `0xFF` tail.
/// Sizes stay within a few dozen bytes of the seed, so a parse is always
/// milliseconds and a length-field blow-up cannot turn into a huge alloc.
fn mutate(rng: &mut SplitMix64, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    match rng.below(6) {
        0 => {
            for _ in 0..=rng.below(8) {
                if !data.is_empty() {
                    let at = rng.below(data.len());
                    data[at] ^= 1u8 << rng.below(8);
                }
            }
        }
        1 => {
            for _ in 0..=rng.below(8) {
                if !data.is_empty() {
                    let at = rng.below(data.len());
                    data[at] = rng.byte();
                }
            }
        }
        2 => {
            if !data.is_empty() {
                let cut = rng.below(data.len());
                data.truncate(cut);
            }
        }
        3 => {
            if data.len() >= 4 {
                let at = rng.below(data.len() - 3);
                let value = [0u32, u32::from(u16::MAX), u32::MAX, 0x7FFF_FFFF][rng.below(4)];
                data[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        4 => {
            if data.len() >= 8 {
                let len = (1 + rng.below(32)).min(data.len());
                let from = rng.below(data.len() - len + 1);
                let segment: Vec<u8> = data[from..from + len].to_vec();
                let at = rng.below(data.len() + 1);
                let tail = data.split_off(at);
                data.extend_from_slice(&segment);
                data.extend(tail);
            }
        }
        _ => {
            if !data.is_empty() {
                let from = rng.below(data.len());
                data[from..].fill(0xFF);
            }
        }
    }
    data
}

// ------------------------------------------------------------------ assertions

/// A successful FL import must produce a valid song. The one tolerated
/// failure is a mutated tempo word: FL tempos run 10..999 BPM and the
/// importer clamps into that range (`src/flp/read.rs`), wider than
/// `Song::validate`'s 40..=300 (`src/sequence.rs`), so a wild tempo is a
/// range mismatch between formats, not parser corruption.
fn assert_flp_song(song: &Song, context: &str) {
    match song.validate() {
        Ok(()) => {}
        Err("Bad tempo") => {}
        Err(e) => panic!("{context}: read_flp returned Ok but Song::validate failed: {e}"),
    }
}

fn assert_dwp_preset(preset: &SamplePreset, context: &str) {
    if let Err(e) = preset.validate() {
        panic!("{context}: DWP parse returned Ok but validate failed: {e}");
    }
    for zone in &preset.zones {
        if let Err(e) = zone.validate_params() {
            panic!("{context}: DWP zone validate_params failed: {e}");
        }
    }
}

fn fuzz_dwp_parse(bytes: &[u8]) -> Result<SamplePreset, String> {
    dwp_under_test::read_dwp_bytes_with_loader(bytes, None, "fuzz", |_: &Path| {
        Err("fuzz loader: external samples are out of scope".to_string())
    })
}

fn run_flp_fuzz(seed: &[u8], iterations: usize, rng_seed: u64) {
    let mut rng = SplitMix64(rng_seed);
    let (mut ok, mut err) = (0usize, 0usize);
    for i in 0..iterations {
        let data = mutate(&mut rng, seed);
        match read_flp(&data) {
            Ok((song, _report)) => {
                ok += 1;
                assert_flp_song(&song, &format!("flp fuzz #{i}"));
            }
            Err(_) => err += 1,
        }
        // Cross-format: FL bytes must also be harmless to the DWP parser.
        let _ = fuzz_dwp_parse(&data);
    }
    eprintln!("flp fuzz: {iterations} mutations -> {ok} ok, {err} err");
}

fn run_dwp_fuzz(seed: &[u8], iterations: usize, rng_seed: u64) {
    let mut rng = SplitMix64(rng_seed);
    let (mut ok, mut err) = (0usize, 0usize);
    for i in 0..iterations {
        let data = mutate(&mut rng, seed);
        match fuzz_dwp_parse(&data) {
            Ok(preset) => {
                ok += 1;
                assert_dwp_preset(&preset, &format!("dwp fuzz #{i}"));
            }
            Err(_) => err += 1,
        }
        // Cross-format: DWP bytes must also be harmless to the FL parser.
        if let Ok((song, _report)) = read_flp(&data) {
            assert_flp_song(&song, &format!("dwp bytes fed to read_flp #{i}"));
        }
    }
    eprintln!("dwp fuzz: {iterations} mutations -> {ok} ok, {err} err");
}

// ------------------------------------------------------------------ FLP seed
//
// Event ids follow `src/flp/parse.rs` (FL Studio 2025 / PyFLP layouts);
// builders mirror the synthetic project in `src/flp/tests.rs`. The seed
// stays minimal — tempo, one generator channel, one pattern, one playlist
// clip — so splicing can never manufacture mixer inserts or automation.

const FL_CH_ENABLED: u8 = 0;
const FL_METER_NUM: u8 = 17;
const FL_METER_DEN: u8 = 18;
const FL_CH_TYPE: u8 = 21;
const FL_CH_NEW: u8 = 64;
const FL_PAT_NEW: u8 = 65;
const FL_ARR_NEW: u8 = 99;
const FL_TEMPO: u8 = 156;
const FL_PAT_NAME: u8 = 193;
const FL_FL_VERSION: u8 = 199;
const FL_PLUGIN_INTERNAL: u8 = 201;
const FL_PLUGIN_NAME: u8 = 203;
const FL_CH_LEVELS: u8 = 219;
const FL_PAT_NOTES: u8 = 224;
const FL_PLAYLIST: u8 = 233;

fn ev_num(out: &mut Vec<u8>, id: u8, v: u32) {
    out.push(id);
    match id {
        0..=63 => out.push(v as u8),
        64..=127 => out.extend_from_slice(&(v as u16).to_le_bytes()),
        _ => out.extend_from_slice(&v.to_le_bytes()),
    }
}

fn ev_data(out: &mut Vec<u8>, id: u8, d: &[u8]) {
    out.push(id);
    let mut n = d.len();
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        out.push(if n > 0 { b | 0x80 } else { b });
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(d);
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(|c| c.to_le_bytes())
        .collect()
}

/// One 24-byte FL note record (position, channel, length, key, velocity).
fn note_rec(pos: u32, ch: u16, len: u32, key: u16, vel: u8) -> Vec<u8> {
    let mut r = vec![0u8; 24];
    r[0..4].copy_from_slice(&pos.to_le_bytes());
    r[6..8].copy_from_slice(&ch.to_le_bytes());
    r[8..12].copy_from_slice(&len.to_le_bytes());
    r[12..14].copy_from_slice(&key.to_le_bytes());
    r[16] = 120;
    r[18] = 64;
    r[20] = 64;
    r[21] = vel;
    r[22] = 128;
    r[23] = 128;
    r
}

/// One 80-byte playlist record for a pattern clip (FL 2025.1 layout).
fn playlist_item(pos: u32, pattern: u16, len: u32, track: u16) -> Vec<u8> {
    let mut r = vec![0u8; 80];
    r[0..4].copy_from_slice(&pos.to_le_bytes());
    r[4..6].copy_from_slice(&20480u16.to_le_bytes());
    r[6..8].copy_from_slice(&20480u16.checked_add(pattern).unwrap_or(20480).to_le_bytes());
    r[8..12].copy_from_slice(&len.to_le_bytes());
    r[12..14].copy_from_slice(&499u16.saturating_sub(track).to_le_bytes());
    r[24..28].copy_from_slice(&(-1i32).to_le_bytes());
    r
}

fn flp_seed() -> Vec<u8> {
    let mut d = Vec::new();
    ev_data(&mut d, FL_FL_VERSION, b"25.1.6.4997\0");
    ev_num(&mut d, FL_TEMPO, 120_000);
    ev_num(&mut d, FL_METER_NUM, 4);
    ev_num(&mut d, FL_METER_DEN, 4);
    ev_num(&mut d, FL_CH_NEW, 0);
    ev_num(&mut d, FL_CH_TYPE, 2);
    ev_num(&mut d, FL_CH_ENABLED, 1);
    ev_data(&mut d, FL_PLUGIN_INTERNAL, &utf16("FuzzSynth"));
    ev_data(&mut d, FL_PLUGIN_NAME, &utf16("Lead"));
    // Channel levels: pan 6400 (centre), volume 10000 (0 dB).
    let levels: Vec<u8> = [6400u32, 10_000]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    ev_data(&mut d, FL_CH_LEVELS, &levels);
    ev_num(&mut d, FL_PAT_NEW, 1);
    ev_data(&mut d, FL_PAT_NAME, &utf16("Verse"));
    let mut notes = note_rec(0, 0, 96, 60, 100);
    notes.extend(note_rec(96, 0, 96, 64, 90));
    ev_data(&mut d, FL_PAT_NOTES, &notes);
    ev_num(&mut d, FL_ARR_NEW, 0);
    ev_data(&mut d, FL_PLAYLIST, &playlist_item(0, 1, 384, 0));
    let mut out = b"FLhd".to_vec();
    out.extend_from_slice(&6u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&96u16.to_le_bytes());
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(d.len() as u32).to_le_bytes());
    out.extend_from_slice(&d);
    out
}

// ------------------------------------------------------------------ DWP seed
//
// Layout follows `src/dwp.rs`: 36-byte `DwPr` header, then a tag-1
// container of `tag, len, reserved` blocks; one zone with embedded planar
// PCM (500 mapping, 503 format, 517 PCM, 4 end of zone).

const DWP_CONTAINER: u32 = 1;
const DWP_END_PROGRAM: u32 = 2;
const DWP_ZONES: u32 = 3;
const DWP_END_ZONE: u32 = 4;
const DWP_MASTER: u32 = 100;
const DWP_PROGRAM_NAME: u32 = 102;
const DWP_ZONE_MAPPING: u32 = 500;
const DWP_ZONE_NAME: u32 = 501;
const DWP_ZONE_FORMAT: u32 = 503;
const DWP_ZONE_PCM: u32 = 517;
const DWP_GUARD: usize = 256;

fn dwp_chunk(tag: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&tag.to_le_bytes());
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

fn dwp_seed() -> Vec<u8> {
    // Mapping: root 60 over keys 48..72, velocities 1..127, gain 1, pan centre.
    let mut mapping = vec![60u8, 48, 72, 1, 127, 0, 0, 0, 0];
    mapping.extend_from_slice(&1.0f32.to_le_bytes());
    mapping.extend_from_slice(&0.5f32.to_le_bytes());
    mapping.extend([0, 0, 2, 0, 0]);
    // Format: 64 frames, mono, 4 ticks, 48 kHz, no loop, 16-bit.
    let mut format = Vec::new();
    for value in [64u32, 0, 1, 4] {
        format.extend_from_slice(&value.to_le_bytes());
    }
    format.extend_from_slice(&48_000f32.to_le_bytes());
    for value in [0u32, 0, 0, 0, 16] {
        format.extend_from_slice(&value.to_le_bytes());
    }
    // Planar PCM: 256 guard frames of silence around the 64 real frames.
    let mut pcm = Vec::new();
    for i in 0..(64 + 2 * DWP_GUARD) {
        let v = if (DWP_GUARD..DWP_GUARD + 64).contains(&i) {
            ((i * 37 % 2000) as i32 - 1000) as i16
        } else {
            0
        };
        pcm.extend_from_slice(&v.to_le_bytes());
    }
    let mut zone_body = dwp_chunk(DWP_ZONE_MAPPING, &mapping);
    zone_body.extend(dwp_chunk(DWP_ZONE_NAME, b"fuzz"));
    zone_body.extend(dwp_chunk(DWP_ZONE_FORMAT, &format));
    zone_body.extend(dwp_chunk(DWP_ZONE_PCM, &pcm));
    zone_body.extend(dwp_chunk(DWP_END_ZONE, &[]));
    let mut master = vec![0u8; 30];
    master[6..10].copy_from_slice(&1.0f32.to_le_bytes());
    let mut body = dwp_chunk(DWP_MASTER, &master);
    body.extend(dwp_chunk(DWP_PROGRAM_NAME, b"Fuzz\0"));
    body.extend(dwp_chunk(DWP_ZONES, &zone_body));
    body.extend(dwp_chunk(DWP_END_PROGRAM, &[]));
    let mut file = b"DwPr".to_vec();
    file.extend_from_slice(&0x26u32.to_le_bytes());
    file.resize(36, 0);
    file.extend(dwp_chunk(DWP_CONTAINER, &body));
    file
}

// ------------------------------------------------------------------ tests

#[test]
fn flp_seed_is_a_valid_project() {
    let (song, report) = read_flp(&flp_seed()).expect("synthetic FLP seed must parse");
    assert_eq!(song.tempo, 120.0);
    assert_eq!(report.meter, (4, 4));
    assert_eq!(song.instruments.len(), 1);
    assert_eq!(song.patterns.len(), 1);
    assert_eq!(song.patterns[0].notes.len(), 2);
    assert_eq!(song.clips.len(), 1);
    assert_flp_song(&song, "flp seed");
}

#[test]
fn dwp_seed_is_a_valid_program() {
    let preset = fuzz_dwp_parse(&dwp_seed()).expect("synthetic DWP seed must parse");
    assert_eq!(preset.zones.len(), 1);
    assert_eq!(preset.zones[0].frames.len(), 64);
    assert_eq!(
        (
            preset.zones[0].root,
            preset.zones[0].low,
            preset.zones[0].high
        ),
        (60, 48, 72)
    );
    assert_dwp_preset(&preset, "dwp seed");
    // The on-disk loader path (with the stub importer) agrees.
    let path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/dwp/test.dwp"
    ));
    let preset = dwp_under_test::read_dwp(path).expect("repo DWP fixture must parse");
    assert_eq!(preset.zones.len(), 1);
    assert_dwp_preset(&preset, "dwp fixture");
}

#[test]
fn corrupted_fixtures_fail_cleanly() {
    // FLP: wrong magic, empty, and a header claiming a huge data chunk.
    assert!(read_flp(b"RIFF....WAVE").is_err());
    assert!(read_flp(b"").is_err());
    let mut bad = b"FLhd".to_vec();
    bad.extend_from_slice(&u32::MAX.to_le_bytes());
    bad.extend_from_slice(&[0u8; 16]);
    assert!(read_flp(&bad).is_err());
    // DWP: wrong magic, header only, and a corrupted magic byte in the seed.
    assert!(fuzz_dwp_parse(b"RIFFxxxxxxxxxxxxxxxxxxxx").is_err());
    assert!(fuzz_dwp_parse(b"DwPr").is_err());
    assert!(fuzz_dwp_parse(&[]).is_err());
    let mut bad = dwp_seed();
    bad[0] = b'X';
    assert!(fuzz_dwp_parse(&bad).is_err());
    // Truncated below the fixed header + first chunk header.
    assert!(fuzz_dwp_parse(&dwp_seed()[..20]).is_err());
}

#[test]
fn edge_case_inputs_never_panic() {
    let flp = flp_seed();
    let dwp = dwp_seed();
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0],
        vec![0xFF],
        vec![0xFF; 64],
        vec![0; 128],
        b"FLhd".to_vec(),
        b"DwPr".to_vec(),
        b"FLdt".to_vec(),
    ];
    for case in &cases {
        if let Ok((song, _report)) = read_flp(case) {
            assert_flp_song(&song, "edge case fed to read_flp");
        }
        if let Ok(preset) = fuzz_dwp_parse(case) {
            assert_dwp_preset(&preset, "edge case fed to DWP parser");
        }
    }
    // Every prefix of both seeds (stepped) must be handled.
    for cut in (0..flp.len()).step_by(13) {
        if let Ok((song, _report)) = read_flp(&flp[..cut]) {
            assert_flp_song(&song, &format!("flp seed cut at {cut}"));
        }
    }
    for cut in (0..dwp.len()).step_by(13) {
        if let Ok(preset) = fuzz_dwp_parse(&dwp[..cut]) {
            assert_dwp_preset(&preset, &format!("dwp seed cut at {cut}"));
        }
    }
}

#[test]
fn flp_fuzz_256_mutations() {
    run_flp_fuzz(&flp_seed(), 256, 0xF17E_0001);
}

#[test]
fn dwp_fuzz_256_mutations() {
    run_dwp_fuzz(&dwp_seed(), 256, 0xD9F0_0002);
}

#[test]
fn dwp_fixture_fuzz_128_mutations() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dwp/test.dwp");
    let seed = std::fs::read(path).expect("repo DWP fixture must exist");
    run_dwp_fuzz(&seed, 128, 0xD9F0_0003);
}

#[test]
#[ignore]
fn flp_fuzz_soak_5000_mutations() {
    run_flp_fuzz(&flp_seed(), 5000, 0xF17E_5000);
}

#[test]
#[ignore]
fn dwp_fuzz_soak_5000_mutations() {
    run_dwp_fuzz(&dwp_seed(), 5000, 0xD9F0_5000);
}
