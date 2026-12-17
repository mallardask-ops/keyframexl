//! Multi-core export. Channels and inserts whose signals first meet at
//! Master (no sends, sidechain keys or plugin outputs between them) form a
//! group. Every group renders on its own core with Master left neutral,
//! and their sum goes through Master once, block by block, exactly where
//! the one-core render would mix it. Groups add up in a fixed order, so a
//! render is the same on every run.

use super::{
    BLOCK, MAX_TAIL_SECONDS, Plugins, SILENCE, SILENT_RUN_SECONDS, TAIL_FLOOR_DB, Tail, finish,
    go_offline, needs_realtime, prepare, span, vocals,
};
use crate::automation::Target;
use crate::engine::Engine;
use crate::sequence::{Song, Tick};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Frames every group renders ahead of Master per round (32 blocks, about
/// a third of a second): fewer hand-overs between cores.
const AHEAD: u64 = 32 * BLOCK as u64;

/// Which group each mixer track and channel belongs to.
pub(crate) struct Split {
    /// Mixer tracks in the song (0 = Master, never grouped).
    tracks: usize,
    /// The group (its smallest node) of every node: mixer tracks first,
    /// then channels at `tracks + index`.
    root: Vec<usize>,
    /// Groups that can make sound, in node order.
    groups: Vec<usize>,
}

impl Split {
    pub(crate) fn len(&self) -> usize {
        self.groups.len()
    }

    fn channel(&self, k: usize) -> usize {
        self.root[self.tracks + k]
    }
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn join(parent: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parent, a), find(parent, b));
    if a != b {
        parent[a.max(b)] = a.min(b);
    }
}

/// Group the song's sounding channels and inserts.
pub(crate) fn split(song: &Song) -> Split {
    let tracks = song.mixer.len();
    let insert = |t: usize| (t > 0 && t < tracks).then_some(t);
    let mut parent: Vec<usize> = (0..tracks + song.instruments.len()).collect();
    for (k, inst) in song.instruments.iter().enumerate() {
        if inst.muted {
            continue;
        }
        // As the engine routes it: an insert past the last is the last.
        if let Some(t) = insert((inst.mixer as usize).min(tracks.saturating_sub(1))) {
            join(&mut parent, tracks + k, t);
        }
        for &out in inst.plugin().map(|p| p.outs.as_slice()).unwrap_or(&[]) {
            if let Some(t) = insert(out as usize) {
                join(&mut parent, tracks + k, t);
            }
        }
    }
    for (t, track) in song.mixer.iter().enumerate().skip(1) {
        for send in &track.sends {
            if let Some(to) = insert(send.to as usize) {
                join(&mut parent, t, to);
            }
        }
        for key in track.fx.iter().filter_map(|f| f.sidechain) {
            if let Some(k) = insert(key as usize) {
                join(&mut parent, t, k);
            }
        }
    }
    let root: Vec<usize> = (0..parent.len()).map(|x| find(&mut parent, x)).collect();
    // A group sounds through an unmuted channel, or an insert effect that
    // may make sound on its own (a plugin's hiss, a tail).
    let mut groups: Vec<usize> = song
        .instruments
        .iter()
        .enumerate()
        .filter(|(_, i)| !i.muted)
        .map(|(k, _)| root[tracks + k])
        .chain(
            song.mixer
                .iter()
                .enumerate()
                .skip(1)
                .filter(|(_, m)| !m.muted && m.fx.iter().any(|f| f.enabled))
                .map(|(t, _)| root[t]),
        )
        .collect();
    groups.sort_unstable();
    groups.dedup();
    Split {
        tracks,
        root,
        groups,
    }
}

/// Automation that belongs to Master (its fader, strip, effects and their
/// plugins): it plays in the Master pass only.
fn on_master(target: &Target, master_plugins: &[u64]) -> bool {
    match *target {
        Target::MixerVolume { track }
        | Target::MixerPan { track }
        | Target::MixerSep { track }
        | Target::MixerEq { track, .. }
        | Target::FxParam { track, .. }
        | Target::FxMix { track, .. }
        | Target::FxEnabled { track, .. }
        | Target::SendLevel { track, .. } => track == 0,
        Target::PluginParam { plugin, .. } => master_plugins.contains(&plugin),
        _ => false,
    }
}

fn master_plugins(song: &Song) -> Vec<u64> {
    song.mixer
        .first()
        .map(|m| {
            m.fx.iter()
                .filter_map(|f| f.plugin.as_ref().map(|p| p.id))
                .collect()
        })
        .unwrap_or_default()
}

/// One group's song: everything outside it muted, Master neutral (no
/// effects, flat strip, unity fader, no automation of its own).
pub(crate) fn group_song(song: &Song, split: &Split, group: usize) -> Song {
    let mut s = song.clone();
    for (k, i) in s.instruments.iter_mut().enumerate() {
        if split.channel(k) != group {
            i.muted = true;
        }
    }
    for (t, m) in s.mixer.iter_mut().enumerate() {
        if t == 0 {
            m.fx.clear();
            m.eq = [0.0; 3];
            m.volume = 1.0;
            m.pan = 0.0;
            m.sep = 0.0;
            m.muted = false;
        } else if split.root[t] != group {
            m.muted = true;
        }
    }
    let master = master_plugins(song);
    for p in &mut s.patterns {
        if p.automation
            .as_ref()
            .is_some_and(|e| on_master(&e.target, &master))
        {
            Arc::make_mut(p).automation = None;
        }
    }
    s
}

/// The hosted plugins a group plays: its channels' instruments and its
/// inserts' effects.
fn group_plugins(song: &Song, split: &Split, group: usize) -> Vec<u64> {
    let channels = song
        .instruments
        .iter()
        .enumerate()
        .filter(|&(k, _)| split.channel(k) == group)
        .filter_map(|(_, i)| i.plugin().map(|p| p.id));
    let inserts = song
        .mixer
        .iter()
        .enumerate()
        .skip(1)
        .filter(|&(t, _)| split.root[t] == group)
        .flat_map(|(_, m)| m.fx.iter().filter_map(|f| f.plugin.as_ref().map(|p| p.id)));
    channels.chain(inserts).collect()
}

/// The Master pass's song: Master alone, every channel and insert muted.
pub(crate) fn master_song(song: &Song) -> Song {
    let mut s = song.clone();
    for i in &mut s.instruments {
        i.muted = true;
    }
    for m in s.mixer.iter_mut().skip(1) {
        m.muted = true;
    }
    s
}

/// What every group renders against.
#[derive(Clone, Copy)]
struct Timeline {
    pattern: u64,
    song_mode: bool,
    first: u64,
    length: u64,
}

/// A group's engine, rendering ahead of Master.
struct Part {
    engine: Engine,
    song: Song,
    buf: Vec<f32>,
    /// Engine frames rendered.
    pos: u64,
    /// The engine's latency, read after its first block, and how much of
    /// it is still to drop from the start (the one-core render drops it too).
    lag: Option<u64>,
    skip: u64,
    /// Latency-aligned samples Master has not taken yet, and how many
    /// aligned frames were made in all.
    ready: VecDeque<f32>,
    made: u64,
    /// Sounding voices after each block, at the aligned frame it ended.
    voices: VecDeque<(u64, usize)>,
}

impl Part {
    fn new(song: Song, rate: u32) -> Self {
        let mut engine = Engine::new(rate);
        engine.clip_output = false;
        Self {
            engine,
            song,
            buf: vec![0.0; BLOCK * 2],
            pos: 0,
            lag: None,
            skip: 0,
            ready: VecDeque::new(),
            made: 0,
            voices: VecDeque::new(),
        }
    }

    /// Render until `until` aligned frames are made, in the blocks the
    /// one-core render uses (a short one where the loop ends).
    fn render_to(&mut self, until: u64, t: Timeline) {
        while self.made < until {
            let n = if self.pos < t.length {
                (t.length - self.pos).min(BLOCK as u64)
            } else {
                BLOCK as u64
            } as usize;
            let out = &mut self.buf[..n * 2];
            self.engine.process(
                &self.song,
                t.pattern,
                t.song_mode,
                t.first + self.pos,
                out,
                false,
            );
            self.pos += n as u64;
            let lag = match self.lag {
                Some(lag) => lag,
                None => {
                    let lag = self.engine.latency() as u64;
                    self.lag = Some(lag);
                    self.skip = lag;
                    lag
                }
            };
            let drop = self.skip.min(n as u64) as usize;
            self.skip -= drop as u64;
            self.ready.extend(&self.buf[drop * 2..n * 2]);
            self.made += (n - drop) as u64;
            self.voices
                .push_back((self.pos.saturating_sub(lag), self.engine.active_voices()));
        }
    }

    /// Voices sounding at aligned frame `at` (as the block ending there
    /// left them); unknown counts as sounding.
    fn voices_at(&mut self, at: u64) -> usize {
        while self.voices.len() > 1 && self.voices[1].0 <= at {
            self.voices.pop_front();
        }
        match self.voices.front() {
            Some(&(end, n)) if end <= at => n,
            _ => 1,
        }
    }
}

fn lock(p: &Mutex<Part>) -> std::sync::MutexGuard<'_, Part> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

/// Make sure every group has made `need` aligned frames (rendering
/// [`AHEAD`] further on all cores when one has not), then take the next
/// `sum.len() / 2` frames of each and add them up in group order.
fn feed(parts: &[Mutex<Part>], need: u64, t: Timeline, cores: usize, sum: &mut [f32]) {
    if parts.iter().any(|p| lock(p).made < need) {
        let target = need + AHEAD;
        let next = AtomicUsize::new(0);
        let work = || {
            while let Some(p) = parts.get(next.fetch_add(1, Ordering::Relaxed)) {
                lock(p).render_to(target, t);
            }
        };
        let helpers = cores.min(parts.len()).saturating_sub(1);
        std::thread::scope(|s| {
            for _ in 0..helpers {
                s.spawn(work);
            }
            work();
        });
    }
    sum.fill(0.0);
    let n = sum.len();
    for p in parts {
        let mut p = lock(p);
        for (d, s) in sum.iter_mut().zip(p.ready.drain(..n)) {
            *d += s;
        }
    }
}

/// [`super::render_range`] on several cores. `None` when the song does
/// not split (one group, a plugin that plays only at real speed, a single
/// core, or `KFXL_EXPORT_ONE_CORE` set): render on one core then.
/// `Some(None)` when cancelled.
#[allow(clippy::too_many_arguments)]
pub fn render_range(
    song: &Song,
    pattern: u64,
    song_mode: bool,
    range: Option<(Tick, Tick)>,
    tail: Tail,
    rate: u32,
    plugins: &Plugins,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Option<Option<Vec<[f32; 2]>>> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    if cores < 2 || std::env::var_os("KFXL_EXPORT_ONE_CORE").is_some() {
        return None;
    }
    render_on(
        cores, song, pattern, song_mode, range, tail, rate, plugins, cancel, progress,
    )
}

/// [`render_range`] on `cores` threads.
#[allow(clippy::too_many_arguments)]
fn render_on(
    cores: usize,
    song: &Song,
    pattern: u64,
    song_mode: bool,
    range: Option<(Tick, Tick)>,
    tail: Tail,
    rate: u32,
    plugins: &Plugins,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Option<Option<Vec<[f32; 2]>>> {
    if needs_realtime(song, plugins) {
        return None;
    }
    // Cutting and stretching change no routing: split before the work.
    let groups = split(song);
    if groups.len() < 2 {
        return None;
    }
    let (song, range) = prepare(song, song_mode, range);
    let song = &*song;
    let vocal = vocals(song, rate);
    let (_offline, used) = go_offline(song, plugins);
    let (first, length) = span(song, pattern, song_mode, range, rate);
    let timeline = Timeline {
        pattern,
        song_mode,
        first,
        length,
    };
    let adopt = |engine: &mut Engine, ids: &[u64]| {
        if let Some(v) = &vocal {
            engine.vocal.store(v.clone());
        }
        for (id, p) in used.iter().filter(|(id, _)| ids.contains(id)) {
            engine.adopt_plugin(crate::plugin::Instance::new(*id, p.clone()));
        }
    };
    let parts: Vec<Mutex<Part>> = groups
        .groups
        .iter()
        .map(|&g| {
            let mut part = Part::new(group_song(song, &groups, g), rate);
            adopt(&mut part.engine, &group_plugins(song, &groups, g));
            Mutex::new(part)
        })
        .collect();
    let master_song = master_song(song);
    let mut master = Engine::new(rate);
    master.clip_output = false;
    adopt(&mut master, &master_plugins(song));

    // From here on as the one-core render, with Master fed the groups' sum.
    let cap = length + (MAX_TAIL_SECONDS * rate as f64) as u64;
    let silent_needed = (SILENT_RUN_SECONDS * rate as f64) as u64;
    let mut main_peak = 0.0f32;
    let mut out: Vec<f32> = Vec::with_capacity(length as usize * 2);
    let mut buf = vec![0.0f32; BLOCK * 2];
    let mut sum = vec![0.0f32; BLOCK * 2];
    let (mut pos, mut silent_run, mut blocks) = (0u64, 0u64, 0u32);
    let sounding = |at: u64| parts.iter().map(|p| lock(p).voices_at(at)).sum::<usize>();
    loop {
        let in_main = pos < length;
        if !in_main
            && (tail == Tail::Cut
                || pos >= cap
                || (silent_run >= silent_needed
                    && master.active_voices() == 0
                    && sounding(pos) == 0))
        {
            break;
        }
        let n = if in_main {
            (length - pos).min(BLOCK as u64)
        } else {
            BLOCK as u64
        } as usize;
        feed(&parts, pos + n as u64, timeline, cores, &mut sum[..n * 2]);
        let slice = &mut buf[..n * 2];
        master.process_master_input(
            &master_song,
            pattern,
            song_mode,
            first + pos,
            &sum[..n * 2],
            slice,
        );
        if in_main {
            main_peak = slice.iter().fold(main_peak, |m, s| m.max(s.abs()));
        } else {
            let floor = (main_peak * 10f32.powf(TAIL_FLOOR_DB / 20.0)).max(SILENCE);
            let rms = (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt();
            silent_run = if rms > floor {
                0
            } else {
                silent_run + n as u64
            };
        }
        out.extend_from_slice(slice);
        pos += n as u64;
        blocks += 1;
        if blocks.is_multiple_of(64) {
            if cancel.load(Ordering::Relaxed) {
                return Some(None);
            }
            progress((pos as f32 / length as f32).min(1.0));
        }
    }
    // Master's own latency (its effect plugins' look-ahead), as the
    // one-core render: render that much more and drop it from the start.
    let lag = master.latency();
    let mut left = lag;
    while left > 0 {
        let n = left.min(BLOCK);
        feed(&parts, pos + n as u64, timeline, cores, &mut sum[..n * 2]);
        master.process_master_input(
            &master_song,
            pattern,
            song_mode,
            first + pos,
            &sum[..n * 2],
            &mut buf[..n * 2],
        );
        out.extend_from_slice(&buf[..n * 2]);
        pos += n as u64;
        left -= n;
    }
    out.drain(..(lag * 2).min(out.len()));
    progress(1.0);
    Some(Some(finish(&out, length, tail)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{FxKind, FxSlot};
    use crate::sequence::{BAR, Clip};

    fn one_core(song: &Song, tail: Tail) -> Vec<[f32; 2]> {
        super::super::render_range(
            song,
            1,
            !song.clips.is_empty(),
            None,
            tail,
            super::super::RATE,
            &Plugins::default(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap()
    }

    fn many_cores(song: &Song, tail: Tail) -> Vec<[f32; 2]> {
        render_on(
            4,
            song,
            1,
            !song.clips.is_empty(),
            None,
            tail,
            super::super::RATE,
            &Plugins::default(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .expect("the song splits")
        .expect("not cancelled")
    }

    /// Two renders of the same song agree to float rounding (groups add up
    /// in another order than the inserts did on one core).
    fn assert_close(a: &[[f32; 2]], b: &[[f32; 2]], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: length");
        let peak = a.iter().flatten().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.01, "{what}: silent ({peak})");
        let worst = a
            .iter()
            .flatten()
            .zip(b.iter().flatten())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "{what}: differs by {worst}");
    }

    /// Kick on insert 1 with a delay (a tail), Snare on 2, Hat on 3 sending
    /// to 2, Bass straight to Master, and a limited Master: three groups.
    fn routed() -> Song {
        let mut song = Song::demo();
        for (k, t) in [1u16, 2, 3, 0].into_iter().enumerate() {
            song.instruments[k].mixer = t;
        }
        song.mixer[1].fx.push(FxSlot::new(FxKind::Delay));
        song.mixer[3]
            .sends
            .push(crate::sequence::Send { to: 2, level: 0.5 });
        song.mixer[0].fx.push(FxSlot::new(FxKind::Limiter));
        song.mixer[0].volume = 0.8;
        song
    }

    #[test]
    fn channels_meet_in_groups_only_through_sends_keys_and_outputs() {
        let song = routed();
        let s = split(&song);
        assert_eq!(s.len(), 3);
        assert_eq!(s.root[2], s.root[3], "a send joins its inserts");
        assert_ne!(s.root[1], s.root[2]);
        for k in 0..3 {
            let t = song.instruments[k].mixer as usize;
            assert_eq!(s.channel(k), s.root[t], "a channel joins its insert");
        }
        assert_eq!(s.channel(3), s.tracks + 3, "Bass plays alone");
        let g = group_song(&song, &s, s.groups[0]);
        assert!(g.mixer[0].fx.is_empty() && g.mixer[0].volume == 1.0);
        assert_eq!(g.instruments.iter().filter(|i| !i.muted).count(), 1);
        let m = master_song(&song);
        assert!(m.instruments.iter().all(|i| i.muted));
        assert!(m.mixer.iter().skip(1).all(|t| t.muted));
        assert_eq!(m.mixer[0].fx.len(), song.mixer[0].fx.len());

        let mut keyed = routed();
        let mut duck = FxSlot::new(FxKind::Compressor);
        duck.sidechain = Some(1);
        keyed.mixer[2].fx.push(duck);
        assert_eq!(split(&keyed).len(), 2, "a sidechain key joins its inserts");
    }

    #[test]
    fn many_cores_match_one_core() {
        let song = routed();
        for tail in [Tail::Cut, Tail::Leave, Tail::Wrap] {
            let a = one_core(&song, tail);
            let b = many_cores(&song, tail);
            assert_close(&a, &b, &format!("{tail:?}"));
        }
    }

    #[test]
    fn many_cores_render_the_same_every_time() {
        let song = routed();
        let a = many_cores(&song, Tail::Leave);
        let b = many_cores(&song, Tail::Leave);
        assert!(a == b, "two multi-core renders differ");
    }

    #[test]
    fn master_automation_plays_once() {
        let mut song = routed();
        let mut fade = crate::sequence::Pattern::new(2, "Master fade");
        fade.automation = Some(crate::automation::Envelope::flat(
            Target::MixerVolume { track: 0 },
            0.25,
            BAR,
        ));
        song.patterns.push(Arc::new(fade));
        song.clips.push(Clip::new(1, 0, 0));
        song.clips.push(Clip::new(2, 0, 1));
        let s = split(&song);
        for &g in &s.groups {
            let gs = group_song(&song, &s, g);
            assert!(gs.patterns.iter().all(|p| p.automation.is_none()));
        }
        let a = one_core(&song, Tail::Cut);
        let b = many_cores(&song, Tail::Cut);
        assert_close(&a, &b, "Master automation");
        let plain = {
            let mut s = song.clone();
            s.clips.pop();
            one_core(&s, Tail::Cut)
        };
        let loud = |f: &[[f32; 2]]| f.iter().flatten().map(|s| s * s).sum::<f32>();
        assert!(loud(&b) < loud(&plain) * 0.5, "the fade plays");
    }
}
