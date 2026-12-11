use super::automation::{auto_points, build_automation, event_scale, tempo_map};
use super::channels::*;
use super::mixer::{FlpInsert, FlpSlot, build_mixer};
use super::parse::*;
use super::playlist::{Item, playlist_items};
use super::report::FlpReport;
use super::samples::{AudioSlice, AudioSlices};
use crate::sequence::{
    BAR, Clip, FlPluginState, Glide, Instrument, InstrumentKind, Note, PPQ, Pattern, Song, Tick,
    Track,
};
use std::collections::BTreeMap;

/// Read an FL project into a new song.
pub fn read_flp(bytes: &[u8]) -> Result<(Song, FlpReport), String> {
    let (ppq, evs) = events(bytes)?;
    let scale = |t: u32| -> Tick { (t as u64 * PPQ as u64 / ppq as u64) as Tick };
    let mut report = FlpReport {
        tempo: 120.0,
        meter: (4, 4),
        ..Default::default()
    };
    let mut channels: Vec<FlpChannel> = Vec::new();
    // Pattern number → (name, colour, raw notes).
    let mut patterns: BTreeMap<u32, (String, Option<u32>, Vec<u8>)> = BTreeMap::new();
    // Pattern number → its automation events (event 223).
    let mut pattern_events: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    // Read after all events: the layout event may come after the records.
    let mut playlist: Vec<&[u8]> = Vec::new();
    let mut playlist_layout: Option<u32> = None;
    let mut tracks: BTreeMap<u32, Track> = BTreeMap::new();
    #[derive(PartialEq)]
    enum Ctx {
        None,
        Channel,
        Pattern(u32),
        Mixer,
    }
    let mut ctx = Ctx::None;
    let mut track: Option<u32> = None;
    let mut inserts: Vec<FlpInsert> = Vec::new();
    // The slot being described (its plugin events come before its index).
    let mut slot = FlpSlot::default();
    // An insert's name is written after its last event, ahead of the next.
    let (mut insert_open, mut next_name) = (false, None::<String>);
    let mut params: &[u8] = &[];
    let mut initialized: &[u8] = &[];
    // Automation links: (source channel, FL parameter, destination).
    let mut links: Vec<(u32, u16, u16)> = Vec::new();
    for (id, v) in evs {
        if MIXER_START.contains(&id) {
            ctx = Ctx::Mixer;
        }
        match (id, v) {
            (CH_NEW, Value::Num(i)) => {
                channels.push(FlpChannel {
                    index: i,
                    enabled: true,
                    ..Default::default()
                });
                ctx = Ctx::Channel;
            }
            (PAT_NEW, Value::Num(i)) => {
                patterns.entry(i).or_default();
                ctx = Ctx::Pattern(i);
            }
            (ARR_NEW, _) => report.arrangements += 1,
            (TEMPO, Value::Num(t)) => report.tempo = t as f64 / 1000.0,
            (METER_NUM, Value::Num(n)) if n > 0 => report.meter.0 = n,
            (METER_DEN, Value::Num(n)) if n > 0 => report.meter.1 = n,
            (FL_VERSION, Value::Data(d)) => {
                report.fl_version = String::from_utf8_lossy(d)
                    .trim_end_matches('\0')
                    .to_string()
            }
            (PLAYLIST_LAYOUT, Value::Num(l)) => playlist_layout = Some(l),
            (PLAYLIST, Value::Data(d)) if report.arrangements <= 1 => playlist.push(d),
            (TRACK_DATA, Value::Data(d)) if report.arrangements <= 1 => {
                let i = le32(d, 0);
                track = Some(i);
                let t = Track {
                    name: String::new(),
                    muted: d.get(12) == Some(&0),
                    color: Some(rgb(le32(d, 4))),
                };
                tracks.insert(i, t);
            }
            (MIXER_PARAMS, Value::Data(d)) => params = d,
            (INITIALIZED_CONTROLS, Value::Data(d)) => initialized = d,
            (AUTO_LINK, Value::Data(d)) if d.len() >= 12 => {
                links.push((le16(d, 2) as u32, le16(d, 8), le16(d, 10)))
            }
            (INSERT_FLAGS, Value::Data(d)) => {
                let flags = le32(d, 4);
                inserts.push(FlpInsert {
                    index: inserts.len() as u32,
                    enabled: flags & 8 != 0,
                    bypass_effects: flags & 4 == 0,
                    name: next_name.take().unwrap_or_default(),
                    ..Default::default()
                });
                slot = FlpSlot::default();
                insert_open = true;
            }
            (INSERT_OUTPUT, _) => insert_open = false,
            (INSERT_NAME, Value::Data(d)) if ctx == Ctx::Mixer => match inserts.last_mut() {
                Some(ins) if insert_open => ins.name = text(d),
                _ => next_name = Some(text(d)),
            },
            (TRACK_NAME, Value::Data(d)) => {
                if let Some(t) = track.and_then(|i| tracks.get_mut(&i)) {
                    t.name = text(d);
                }
            }
            _ => {}
        }
        match ctx {
            Ctx::Channel => {
                let Some(c) = channels.last_mut() else {
                    continue;
                };
                match (id, v) {
                    (CH_TYPE, Value::Num(t)) => {
                        c.kind = match t {
                            0 => ChannelKind::Sampler,
                            2 | 4 => ChannelKind::Generator,
                            3 => ChannelKind::Layer,
                            5 => ChannelKind::Automation,
                            t => ChannelKind::Other(t),
                        }
                    }
                    (CH_ENABLED, Value::Num(e)) => c.enabled = e != 0,
                    (CH_INSERT, Value::Num(i)) => c.insert = Some(i),
                    (PLUGIN_INTERNAL, Value::Data(d)) => c.plugin = text(d),
                    (PLUGIN_DATA, Value::Data(d)) => {
                        if c.plugin == "Fruity Wrapper" {
                            c.vst = wrapper_vst(d);
                        } else if c.plugin == "DirectWave" {
                            c.dwp = dwp_name(d);
                        }
                        c.data = d.to_vec();
                    }
                    (PLUGIN_NAME, Value::Data(d)) => c.name = text(d),
                    (SAMPLE_PATH, Value::Data(d)) => {
                        c.sample = Some(text(d)).filter(|s| !s.is_empty())
                    }
                    (CH_COLOR, Value::Num(col)) => c.color = Some(rgb(col)),
                    (AUTO_POINTS, Value::Data(d)) => c.points = auto_points(d),
                    (CH_PARAMS, Value::Data(d)) if d.len() >= 112 => {
                        c.stretch = Some(FlpStretch {
                            pitch: le32(d, 100) as i32,
                            multiplier: le32(d, 104) as i32,
                            mode: le32(d, 108) as i32,
                        })
                        .filter(|s| s.pitch != 0 || s.multiplier != 0);
                    }
                    (CH_LEVELS, Value::Data(d)) if d.len() >= 8 => {
                        c.pan = Some(le32(d, 0));
                        c.volume = Some(le32(d, 4));
                        c.pitch = le32(d, 8) as i32;
                    }
                    _ => {}
                }
            }
            Ctx::Pattern(i) => {
                let p = patterns.entry(i).or_default();
                match (id, v) {
                    (PAT_NAME, Value::Data(d)) => p.0 = text(d),
                    (PAT_COLOR, Value::Num(c)) => p.1 = Some(rgb(c)),
                    (PAT_NOTES, Value::Data(d)) => p.2.extend_from_slice(d),
                    (PAT_EVENTS, Value::Data(d)) => {
                        pattern_events.entry(i).or_default().extend_from_slice(d)
                    }
                    _ => {}
                }
            }
            Ctx::Mixer => {
                let Some(ins) = inserts.last_mut() else {
                    continue;
                };
                match (id, v) {
                    (PLUGIN_INTERNAL, Value::Data(d)) => slot.plugin = text(d),
                    (PLUGIN_NAME, Value::Data(d)) => slot.name = text(d),
                    (PLUGIN_DATA, Value::Data(d)) => {
                        if slot.plugin == "Fruity Wrapper" {
                            slot.vst = wrapper_vst(d);
                        }
                        slot.data = d.to_vec();
                    }
                    (SLOT_INDEX, Value::Num(i)) => {
                        let done = std::mem::take(&mut slot);
                        if !done.plugin.is_empty() {
                            ins.slots.push(FlpSlot {
                                slot: i,
                                enabled: true,
                                mix: 1.0,
                                ..done
                            });
                        }
                    }
                    (INSERT_ROUTING, Value::Data(d)) => ins.routes = d.to_vec(),
                    _ => {}
                }
            }
            Ctx::None => {}
        }
    }

    // Mixer parameters: 12-byte records, the insert and slot packed in one
    // word (insert << 6 | slot), the value last.
    let initial_mixer_values = initialized
        .as_chunks::<12>()
        .0
        .iter()
        .filter(|r| r[5] == 0x1f);
    for r in params
        .as_chunks::<12>()
        .0
        .iter()
        .chain(initial_mixer_values)
    {
        let (pid, packed, value) = (r[4], le16(r, 6), le32(r, 8) as i32);
        let Some((insert, at)) = mixer_address(packed) else {
            continue;
        };
        let Some(ins) = inserts.get_mut(insert) else {
            continue;
        };
        match pid {
            0 => ins
                .slots
                .iter_mut()
                .filter(|s| s.slot == at)
                .for_each(|s| s.enabled = value != 0),
            1 => ins
                .slots
                .iter_mut()
                .filter(|s| s.slot == at)
                .for_each(|s| s.mix = (value as f32 / 12800.0).clamp(0.0, 1.0)),
            64..=191 => {
                ins.levels.insert(pid as u32 - 64, value);
            }
            192 => ins.volume = Some(value),
            193 => ins.pan = Some(value),
            194 => ins.sep = Some(value),
            208..=210 | 216..=218 | 224..=226 => {
                let eq = ins
                    .eq
                    .get_or_insert([0, 0, 0, 5777, 33145, 55825, 17500, 17500, 17500]);
                eq[(pid as usize - 208) / 8 * 3 + (pid as usize - 208) % 8] = value;
            }
            _ => {}
        }
    }

    let mut song = Song::default();
    song.instruments.clear();
    song.patterns.clear();
    song.clips.clear();
    song.tempo = report.tempo.clamp(10.0, 999.0);
    // FL channel index → instrument id.
    let mut by_channel: BTreeMap<u32, u64> = BTreeMap::new();
    for (n, c) in channels.iter_mut().enumerate() {
        // Audio clip channels: type 4 with no plugin, just a sample.
        if c.kind == ChannelKind::Generator && c.plugin.is_empty() {
            c.kind = ChannelKind::Sampler;
        }
        if c.name.is_empty() {
            c.name = if c.plugin.is_empty() {
                format!("Channel {}", n + 1)
            } else {
                c.plugin.clone()
            };
        }
        // FL's own generators FL Studio VSTi would play: a Tide stand-in
        // where there is one, so the channel is not silent without it.
        let stand_in = (c.in_fl_vsti() || c.plugin.eq_ignore_ascii_case("FLEX"))
            .then(|| crate::flp_gen::stand_in(&c.plugin, &c.data))
            .flatten();
        let kind = match (c.kind, stand_in) {
            (ChannelKind::Generator, Some((patch, line))) => {
                report
                    .generator_stand_ins
                    .push(format!("{}: {line}", c.name));
                InstrumentKind::Synth { patch }
            }
            (ChannelKind::Sampler | ChannelKind::Generator, _) => {
                InstrumentKind::Sampler { preset: None }
            }
            _ => continue,
        };
        let id = song.instruments.len() as u64 + 1;
        let mut inst = Instrument::new(id, &c.name, kind);
        if !c.plugin.is_empty() {
            inst.fl_plugin = Some(FlPluginState::new(&c.plugin, &c.data));
        }
        // FL's channel volume runs 0..12800 with 10000 at 0 dB, roughly as
        // amplitude squared; pan 0..12800 with the centre at 6400.
        if let Some(v) = c.volume {
            inst.volume = ((v as f32 / 10000.0).powi(2)).min(crate::sequence::FADER_MAX);
        }
        if let Some(p) = c.pan {
            inst.pan = ((p as f32 - 6400.0) / 6400.0).clamp(-1.0, 1.0);
        }
        inst.muted = !c.enabled;
        song.instruments.push(inst);
        by_channel.insert(c.index, id);
        c.instrument = Some(id);
    }
    // Channel index → its pitch knob in cents, where KeyFrameXL has to apply
    // it (hosted FL channels apply their own).
    let channel_pitch: BTreeMap<u32, i32> = channels
        .iter()
        .filter(|c| c.pitch != 0 && !c.in_fl_vsti() && !c.in_native_bridge())
        .map(|c| (c.index, c.pitch))
        .collect();
    let native: std::collections::BTreeSet<_> = channels
        .iter()
        .filter(|c| c.in_native_bridge())
        .filter_map(|c| c.instrument)
        .collect();
    for (number, (name, color, raw)) in &patterns {
        let title = if name.is_empty() {
            format!("Pattern {number}")
        } else {
            name.clone()
        };
        let mut p = Pattern::new(*number as u64, &title);
        p.color = *color;
        // FL slide notes draw as slides, not notes: they become glides after
        // the pattern is read, once the note they bend is known.
        let mut sliding = Vec::new();
        for r in raw.as_chunks::<24>().0 {
            let channel = le16(r, 6) as u32;
            let Some(&inst) = by_channel.get(&channel) else {
                report.dropped_notes += 1;
                continue;
            };
            // FL's note fine pitch: 0..240, 120 = in tune, one step = 10 cents
            // (±1200). With the channel's pitch knob, whole semitones move
            // the key, the rest (±50 cents) stays as the note's fine pitch.
            let cents =
                (r[16] as i32 - 120) * 10 + channel_pitch.get(&channel).copied().unwrap_or(0);
            let semis = (cents as f32 / 100.0).round() as i32;
            let key = (le16(r, 12) as i32 + semis).clamp(0, 127) as u8;
            if le16(r, 4) & 0x08 != 0 {
                sliding.push((
                    inst,
                    scale(le32(r, 0)),
                    scale(le32(r, 8)).max(1),
                    le16(r, 14) as u8,
                    key,
                ));
                continue;
            }
            // FL velocity is 0..128 with MIDI's scale (100 = MIDI 100).
            let mut note = Note::new(
                inst,
                scale(le32(r, 0)),
                scale(le32(r, 8)).max(1),
                key,
                r[21].clamp(1, 127),
            );
            note.pan = ((r[20] as f32 - 64.0) / 64.0).clamp(-1.0, 1.0);
            note.release = r[18] as f32 / 128.0;
            note.fine = (cents - semis * 100) as f32;
            note.mod_x = r[22] as f32 / 128.0;
            note.mod_y = r[23] as f32 / 128.0;
            note.group = le16(r, 14).min(255) as u8;
            if native.contains(&inst) {
                note.color = note.group;
            }
            p.notes.push(note);
        }
        // A slide bends the note sounding under its start: FL's group when
        // both carry one, else the top sounding note takes a group of its own
        // (a slide's group is its target channel here).
        let mut used = p.notes.iter().map(|n| n.group).max().unwrap_or(0);
        for (inst, start, length, group, target) in sliding {
            let mut active: Vec<usize> = p
                .notes
                .iter()
                .enumerate()
                .filter(|(_, n)| {
                    n.instrument == inst
                        && n.start <= start
                        && n.end() > start
                        && (!native.contains(&inst) || n.group == group)
                })
                .map(|(i, _)| i)
                .collect();
            active.sort_by_key(|&i| std::cmp::Reverse(p.notes[i].pitch));
            let Some(&top) = active.first() else {
                report.slides_dropped += 1;
                continue;
            };
            // A slide names its group: only notes in it can bend. Unnamed
            // notes (group 0) take the slide's group when nothing else can.
            let in_group: Vec<usize> = active
                .iter()
                .copied()
                .filter(|&i| p.notes[i].group == group)
                .collect();
            let g = if native.contains(&inst) || (group != 0 && !in_group.is_empty()) {
                group
            } else if group == 0 && p.notes[top].group != 0 {
                p.notes[top].group
            } else if group != 0 {
                for &i in &active {
                    p.notes[i].group = group;
                }
                group
            } else {
                used = used.saturating_add(1).max(1);
                for &i in &active {
                    p.notes[i].group = used;
                }
                used
            };
            p.slides.push(Glide {
                start,
                length,
                target,
                group: g,
                instrument: inst,
            });
        }
        let end = p.notes.iter().map(|n| n.end()).max().unwrap_or(0);
        p.length = (end.max(1) + BAR - 1) / BAR * BAR;
        report.notes += p.notes.len();
        report.slides += p.slides.len();
        song.patterns.push(p.into());
    }
    report.patterns = song.patterns.len();
    // Inserts that only automation names still have to exist.
    let automated = links
        .iter()
        .filter(|l| l.2 & 0x2000 != 0)
        .map(|l| ((l.2 & 0x0fff) >> 6) as u32)
        .max()
        .unwrap_or(0);
    // Inserts whose EQ is automated get one even when it is flat.
    let eq_automated: Vec<u32> = links
        .iter()
        .filter(|l| {
            l.2 & 0x2000 != 0
                && matches!(l.1 & 0xff, 208..=210 | 216..=218)
                && l.1 & 0xff00 == 0x1f00
        })
        .map(|l| ((l.2 & 0x0fff) >> 6) as u32)
        .collect();
    let placed = build_mixer(
        &mut song,
        &channels,
        &inserts,
        automated,
        &eq_automated,
        &mut report,
    );
    // Automation recorded into patterns (FL's event editor; a tempo
    // ritardando, knob moves): each pattern's events per control become an
    // automation channel of their own, placed wherever the pattern is.
    let mut auto_channels = channels.clone();
    let mut auto_links = links.clone();
    let mut pattern_autos: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut pattern_tempos: BTreeMap<u32, Vec<(Tick, f64)>> = BTreeMap::new();
    for (number, raw) in &pattern_events {
        let mut by_control: BTreeMap<(u16, u16), Vec<(u32, i32)>> = BTreeMap::new();
        for r in raw.as_chunks::<12>().0 {
            by_control
                .entry((le16(r, 4), le16(r, 6)))
                .or_default()
                .push((le32(r, 0), le32(r, 8) as i32));
        }
        let (pname, pcolor) = patterns
            .get(number)
            .map(|p| (p.0.clone(), p.1))
            .unwrap_or_default();
        for ((param, dest), mut evs) in by_control {
            if (param, dest) == (5, 0x4000) {
                evs.sort_by_key(|e| e.0);
                let points = evs
                    .into_iter()
                    .map(|(pos, value)| (scale(pos), value as f64 / 1000.0));
                pattern_tempos.entry(*number).or_default().extend(points);
                continue;
            }
            let Some(norm) = event_scale(param, dest) else {
                report.pattern_events_skipped += evs.len();
                continue;
            };
            evs.sort_by_key(|e| e.0);
            let mut points = Vec::with_capacity(evs.len());
            let mut at = 0u32;
            for (pos, v) in evs {
                points.push(((pos - at) as f64 / ppq as f64, norm(v), 0.0));
                at = pos;
            }
            let index = 0x1_0000 + auto_channels.len() as u32;
            auto_channels.push(FlpChannel {
                index,
                name: if pname.is_empty() {
                    format!("Pattern {number} events")
                } else {
                    format!("{pname} (events)")
                },
                kind: ChannelKind::Automation,
                color: pcolor,
                enabled: true,
                points,
                ..Default::default()
            });
            auto_links.push((index, param, dest));
            pattern_autos.entry(*number).or_default().push(index);
        }
    }
    let (autos, tempo) = build_automation(
        &mut song,
        &auto_channels,
        &inserts,
        &auto_links,
        &placed,
        &mut report,
    );
    let mut tempo_clips: Vec<(Tick, Tick, Tick, &[(Tick, f64)])> = Vec::new();
    let mut tempo_events = Vec::new();
    // Audio clips: per sampler channel, the start points used (in beats) and
    // a one-note pattern for each.
    let mut slices: BTreeMap<u64, AudioSlices> = BTreeMap::new();
    let mut audio_patterns: BTreeMap<(u64, usize), u64> = BTreeMap::new();
    let mut next_id = song.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
    let items: Vec<Item> = playlist
        .iter()
        .flat_map(|d| playlist_items(d, playlist_layout))
        .collect();
    let seconds_per_tick = 60.0 / report.tempo.max(1.0) / ppq.max(1) as f64;
    for it in &items {
        let active = !it.muted && !tracks.get(&(it.track + 1)).is_some_and(|t| t.muted);
        // A tempo automation clip (it may drive other controls too).
        if it.index < 20480
            && let Some(pts) = tempo.get(&(it.index as u32))
        {
            let offset = if it.start_beats.is_finite() && it.start_beats > 0.0 {
                (it.start_beats as f64 * PPQ as f64).round() as Tick
            } else {
                0
            };
            if active {
                tempo_clips.push((
                    scale(it.position),
                    offset,
                    scale(it.length).max(1),
                    pts.as_slice(),
                ));
            }
            if !autos.contains_key(&(it.index as u32)) {
                continue;
            }
        }
        if it.index > 20480 {
            let pattern = (it.index - 20480) as u64;
            if !song.patterns.iter().any(|p| p.id == pattern) {
                continue;
            }
            let offset = if it.start_offset > 0 {
                scale(it.start_offset as u32)
            } else {
                0
            };
            song.clips.push(Clip {
                pattern,
                start: scale(it.position),
                track: it.track,
                offset,
                length: Some(scale(it.length).max(1)),
                muted: it.muted,
            });
            if active && let Some(points) = pattern_tempos.get(&(pattern as u32)) {
                let end = offset + scale(it.length).max(1);
                let start = scale(it.position);
                let first = points.partition_point(|p| p.0 < offset);
                if let Some(previous) = first.checked_sub(1) {
                    tempo_events.push((start, points[previous].1));
                }
                tempo_events.extend(
                    points[first..]
                        .iter()
                        .take_while(|p| p.0 < end)
                        .map(|&(tick, bpm)| (start + tick - offset, bpm)),
                );
            }
            // The pattern's own automation plays along.
            for ch in pattern_autos.get(&(pattern as u32)).into_iter().flatten() {
                if active && let Some(pts) = tempo.get(ch) {
                    tempo_clips.push((
                        scale(it.position),
                        offset,
                        scale(it.length).max(1),
                        pts.as_slice(),
                    ));
                }
                for &a in autos.get(ch).into_iter().flatten() {
                    song.clips.push(Clip {
                        pattern: a,
                        start: scale(it.position),
                        track: it.track,
                        offset,
                        length: Some(scale(it.length).max(1)),
                        muted: it.muted,
                    });
                }
            }
        } else if let Some(made) = autos.get(&(it.index as u32)) {
            for &pattern in made {
                song.clips.push(Clip {
                    pattern,
                    start: scale(it.position),
                    track: it.track,
                    offset: if it.start_beats.is_finite() && it.start_beats > 0.0 {
                        (it.start_beats as f64 * PPQ as f64).round() as Tick
                    } else {
                        0
                    },
                    length: Some(scale(it.length).max(1)),
                    muted: it.muted,
                });
            }
        } else if channels
            .iter()
            .any(|c| c.index == it.index as u32 && c.kind == ChannelKind::Automation)
        {
            report.automation_clips += 1;
        } else if let Some(c) = channels.iter().find(|c| {
            c.index == it.index as u32 && c.kind == ChannelKind::Sampler && c.sample.is_some()
        }) && let Some(inst) = c.instrument
        {
            // FL's audio clip: its channel's sample from the clip's start
            // offset, for the clip's length. Each start point is a key of
            // the sampler (60 = the beginning, 61.. = later points).
            let at = it.audio_slice(seconds_per_tick);
            if c.stretch.is_some_and(|s| s.mode != 0) {
                report.audio_stretched += 1;
            }
            if at.fade_in > 0.0 || at.fade_out > 0.0 {
                report.audio_faded += 1;
            }
            let entry = slices.entry(inst).or_insert_with(|| AudioSlices {
                slices: vec![AudioSlice::at(0.0)],
                tune_cents: c.stretch.map_or(0.0, |s| s.cents()),
            });
            let starts = &mut entry.slices;
            let k = match starts.iter().position(|b| b.same(&at)) {
                Some(k) => k,
                None if starts.len() < 68 => {
                    starts.push(at);
                    starts.len() - 1
                }
                None => 0,
            };
            let len = scale(it.length).max(1);
            let pattern = *audio_patterns.entry((inst, k)).or_insert_with(|| {
                let mut p = Pattern::new(next_id, &c.name);
                p.color = c.color;
                p.notes.push(Note::new(inst, 0, len, 60 + k as u8, 127));
                song.patterns.push(p.into());
                next_id += 1;
                next_id - 1
            });
            if let Some(p) = song.pattern_mut(pattern) {
                let n = &mut p.notes[0];
                n.length = n.length.max(len);
                p.length = p.length.max(len);
            }
            song.clips.push(Clip {
                pattern,
                start: scale(it.position),
                track: it.track,
                offset: 0,
                length: Some(len),
                muted: it.muted,
            });
            report.audio_imported += 1;
        } else {
            report.audio_clips += 1;
        }
    }
    if !tempo_clips.is_empty() || !tempo_events.is_empty() {
        song.tempo_map = tempo_map(song.tempo, &mut tempo_clips, tempo_events);
        report.tempo_points = song.tempo_map.points.len();
    }
    report.audio_slices = slices
        .into_iter()
        .filter(|(_, s)| s.slices.len() > 1 || s.tune_cents != 0.0)
        .collect();
    report.clips = song.clips.len();
    let last = song.clips.iter().map(|c| c.track).max();
    if let Some(last) = last {
        song.tracks = (0..=last)
            .map(|t| tracks.get(&(t + 1)).cloned().unwrap_or_default())
            .collect();
    }
    if song.patterns.is_empty() {
        song.patterns.push(Pattern::new(1, "Pattern 1").into());
    }
    fit_limits(&mut song);
    song.ensure_note_ids();
    report.channels = channels;
    report.inserts = inserts;
    Ok((song, report))
}

/// Keep what FL allows inside KeyFrameXL's limits (`Song::validate`): pattern
/// lengths on the step grid and at most `MAX_BARS`, notes inside their
/// pattern, clips inside theirs. Automation patterns grow to their furthest
/// clip (FL holds the last value).
fn fit_limits(song: &mut Song) {
    use crate::sequence::{MAX_BARS, STEP};
    let max = MAX_BARS * BAR;
    song.clips.retain(|c| c.start >= 0 && c.start < max);
    for c in &mut song.clips {
        c.length = c.length.map(|l| l.clamp(1, max));
        if let Some(p) = song.patterns.iter_mut().find(|p| p.id == c.pattern)
            && p.automation.is_some()
        {
            let p = std::sync::Arc::make_mut(p);
            p.length = p.length.max(c.offset + c.length.unwrap_or(1)).min(max);
        }
    }
    for p in song.patterns.iter_mut().map(std::sync::Arc::make_mut) {
        p.length = ((p.length.max(1) + STEP - 1) / STEP * STEP).min(max);
        let len = p.length;
        p.notes.retain(|n| n.start >= 0 && n.start < len);
        for n in &mut p.notes {
            n.length = n.length.clamp(1, len - n.start);
            n.velocity = n.velocity.clamp(1, 127);
            n.pan = n.pan.clamp(-1.0, 1.0);
            n.release = n.release.clamp(0.0, 1.0);
            n.fine = n.fine.clamp(-100.0, 100.0);
            n.mod_x = n.mod_x.clamp(0.0, 1.0);
            n.mod_y = n.mod_y.clamp(0.0, 1.0);
        }
        p.slides.retain(|s| {
            s.start >= 0 && s.length > 0 && s.start + s.length <= len && s.target <= 127
        });
        if let Some(env) = &mut p.automation {
            env.points.retain(|q| q.tick <= len);
        }
    }
    let lens: BTreeMap<u64, Tick> = song.patterns.iter().map(|p| (p.id, p.length)).collect();
    for c in &mut song.clips {
        if let Some(&len) = lens.get(&c.pattern)
            && c.offset >= len
        {
            c.offset %= len;
        }
    }
}
