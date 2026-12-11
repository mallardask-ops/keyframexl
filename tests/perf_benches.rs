//! Ignored performance micro-benchmarks (issue #37).
//!
//! Normal `cargo test --locked` skips these; run them explicitly with:
//!
//! ```text
//! cargo test --locked --release --test perf_benches -- --ignored --nocapture
//! ```
//!
//! Each test prints its measured timings and the comment above it records
//! the soft target a future CI gate should hold. Assertions here are only
//! absurdity guards (wrong length, non-finite audio, runaway wall clock):
//! the printed numbers are the real output, and thresholds below are
//! documentation, not pass/fail lines, until CI runners are calibrated.
//!
//! Note: `HitIndex::collect_hits` itself is `pub(crate)`, so from an
//! integration test the hit-collection path is timed through the public
//! `Engine::process_with_index` (which is where the audio thread pays for
//! it), plus the public `HitIndex::build_incremental` that feeds it.

use std::sync::Arc;
use std::time::Instant;

use keyframexl::engine::Engine;
use keyframexl::hit_index::HitIndex;
use keyframexl::link::song_link;
use keyframexl::sequence::{BAR, Clip, Note, Pattern, STEP, Song, Tick};
use keyframexl::stretch::stretch;

/// Soft target: well under 1 ms per clone + publish + receive cycle for a
/// demo-sized song in a release build (the UI publishes on edit frames).
#[test]
#[ignore]
fn bench_song_clone_publish_cycle() {
    let base = Song::demo();
    let (mut tx, mut rx) = song_link(base.clone());
    let iterations = 200u64;
    let start = Instant::now();
    for i in 0..iterations {
        let mut song = base.clone();
        song.tempo = 120.0 + (i % 24) as f64;
        tx.send(Arc::new(song));
        tx.tick();
        let _ = rx.update();
    }
    let elapsed = start.elapsed();
    let per_cycle_us = elapsed.as_secs_f64() * 1e6 / iterations as f64;
    eprintln!(
        "song clone+publish+receive: {per_cycle_us:.1} us/cycle ({iterations} cycles in {elapsed:?})"
    );
    assert!(elapsed.as_secs() < 30, "runaway bench: {elapsed:?}");
}

/// The large song from the in-crate hit-index bench: 100 patterns with
/// 2,000 unsorted notes each, 500 clips stacked over the first four bars.
fn large_song() -> Song {
    let mut song = Song::default();
    song.tempo = 120.0;
    let inst = song.instruments[0].id;
    song.patterns.clear();
    let pat_count = 100u64;
    let pat_len = BAR * 16;
    for pid in 1..=pat_count {
        let mut pattern = Pattern::new(pid, &format!("P{pid}"));
        pattern.length = pat_len;
        for i in 0..2000usize {
            let start = ((i * 7919) % (pat_len as usize)) as Tick;
            pattern
                .notes
                .push(Note::new(inst, start, STEP, 48 + (i % 36) as u8, 100));
        }
        song.patterns.push(Arc::new(pattern));
    }
    for ci in 0..500usize {
        let pid = (ci as u64 % pat_count) + 1;
        let start = (ci % 4) as Tick * BAR;
        song.clips.push(Clip::new(pid, start, (ci % 32) as u32));
    }
    song
}

/// Soft targets (release, desktop-class CI runner): full index build
/// under ~50 ms one-off; engine blocks with a prebuilt index under
/// ~200 us per 128-frame block (the in-crate bench's threshold for the
/// same shape); pattern lookups effectively free.
#[test]
#[ignore]
fn bench_hit_index_on_large_song() {
    let song = large_song();

    let start = Instant::now();
    let index = HitIndex::build_incremental(&song, None);
    let build_ms = start.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "HitIndex::build_incremental (100 patterns x 2000 notes, 500 clips): {build_ms:.2} ms"
    );

    let lookups = 100_000u64;
    let start = Instant::now();
    let mut found = 0usize;
    for i in 0..lookups {
        if index.pattern_index((i % 100) + 1).is_some() {
            found += 1;
        }
    }
    let lookup_us = start.elapsed().as_secs_f64() * 1e6 / lookups as f64;
    eprintln!("HitIndex::pattern_index: {lookup_us:.3} us/lookup ({found}/{lookups} found)");
    assert_eq!(found, lookups as usize);

    let mut engine = Engine::new(48_000);
    let mut out = vec![0f32; 128 * 2];
    let blocks = 500u64;
    // Warm-up so one-off index syncs inside the engine do not skew the loop.
    engine.process_with_index(&song, &index, 1, true, 0, &mut out, false);
    let start = Instant::now();
    for block in 0..blocks {
        engine.process_with_index(&song, &index, 1, true, block * 128, &mut out, false);
    }
    let per_block_us = start.elapsed().as_secs_f64() * 1e6 / blocks as f64;
    eprintln!(
        "Engine::process_with_index (500 clips x 2000 notes, 128-frame blocks): {per_block_us:.2} us/block"
    );
    assert!(
        out.iter().all(|v| v.is_finite()),
        "engine output must stay finite on the large song"
    );
}

/// Soft target: a 2 s -> 3 s Signalsmith stretch in well under 2 s of
/// wall clock in a release build (offline work, never the audio thread).
#[test]
#[ignore]
fn bench_stretch_render() {
    let rate = 48_000u32;
    let frames: Vec<[f32; 2]> = (0..2 * rate as usize)
        .map(|i| {
            let mut v = (i as f32 * 0.11).sin() * 0.4 + (i as f32 * 0.031).sin() * 0.2;
            if i == 10_000 {
                v = 0.9;
            }
            [v, v]
        })
        .collect();
    let out_len = 3 * rate as usize;
    let runs = 3usize;
    let start = Instant::now();
    let mut last = Vec::new();
    for _ in 0..runs {
        last = stretch(&frames, rate, out_len, 7);
    }
    let per_run_ms = start.elapsed().as_secs_f64() * 1e3 / runs as f64;
    eprintln!("stretch 2.0 s -> 3.0 s at 48 kHz: {per_run_ms:.1} ms/run ({runs} runs)");
    assert_eq!(last.len(), out_len);
    assert!(
        last.iter().all(|f| f[0].is_finite() && f[1].is_finite()),
        "stretched audio must stay finite"
    );
    let peak = last
        .iter()
        .fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
    eprintln!("stretch output peak: {peak:.3}");
}
