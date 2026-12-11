use super::channels::{ChannelKind, FlpChannel};
use super::mixer::{
    FlpInsert, INSERT_EQ_SLOT, MixerSlotMap, channel_key, fl_fader, insert_eq_freq,
};
use super::parse::le32;
use super::report::FlpReport;
use crate::fx::FxKind;
use crate::sequence::{PPQ, Pattern, Song, Tick};
use std::collections::BTreeMap;

/// Automation points (event 234): a 21-byte header with the count at 17,
/// then 24-byte points: f64 beats since the previous point, f64 value 0..1,
/// f32 tension.
pub(super) fn auto_points(d: &[u8]) -> Vec<(f64, f32, f32)> {
    let n = le32(d, 17) as usize;
    if d.len() < 21 + n * 24 {
        return vec![];
    }
    d[21..21 + n * 24]
        .as_chunks::<24>()
        .0
        .iter()
        .map(|r| {
            let f64_at = |i: usize| f64::from_le_bytes(r[i..i + 8].try_into().expect("8 bytes"));
            let tension = f32::from_le_bytes(r[16..20].try_into().expect("4 bytes"));
            (
                f64_at(0),
                f64_at(8) as f32,
                if tension.is_finite() { tension } else { 0.0 },
            )
        })
        .collect()
}

/// A pattern automation event's raw value as the 0..1 an automation clip
/// would hold for that control; `None` where the scale is unknown.
pub(super) fn event_scale(param: u16, dest: u16) -> Option<fn(i32) -> f32> {
    Some(if dest & 0x2000 != 0 && param & 0xff00 == 0x1f00 {
        match param & 0xff {
            // The slot switch is 0 or 1, not a 0..12800 level.
            0 => |v| v.clamp(0, 1) as f32,
            192 => |v| v as f32 / 16000.0,
            193 => |v| (v as f32 + 6400.0) / 12800.0,
            208..=210 => |v| (v as f32 + 1800.0) / 3600.0,
            216..=218 => |v| v as f32 / 65536.0,
            _ => |v| v as f32 / 12800.0,
        }
    } else if dest & 0x6000 == 0 && param <= 1 {
        |v| v as f32 / 12800.0
    } else {
        return None;
    })
}

/// FL's automation clips: one pattern per controlled target (an FL clip that
/// drives two controls becomes two), with the clip's points. Returns FL
/// channel → the patterns made from it.
pub(super) fn build_automation(
    song: &mut Song,
    channels: &[FlpChannel],
    inserts: &[FlpInsert],
    links: &[(u32, u16, u16)],
    placed: &MixerSlotMap,
    report: &mut FlpReport,
) -> (BTreeMap<u32, Vec<u64>>, BTreeMap<u32, Vec<(Tick, f64)>>) {
    use crate::automation::{Envelope, Playback, Point, Target};
    let mut made: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    // Tempo automation: channel → (tick in the clip, BPM), placed by its clips.
    let mut tempo: BTreeMap<u32, Vec<(Tick, f64)>> = BTreeMap::new();
    let mut next = song.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
    for c in channels
        .iter()
        .filter(|c| c.kind == ChannelKind::Automation)
    {
        let mine: Vec<_> = links.iter().filter(|l| l.0 == c.index).collect();
        if c.points.is_empty() || mine.is_empty() {
            continue;
        }
        for &&(_, param, dest) in &mine {
            // The project tempo (0..1 = FL's default automation range,
            // 60..180 BPM): it becomes the song's tempo track.
            if dest == 0x4000 && param == 5 {
                let mut beats = 0.0;
                let pts = c
                    .points
                    .iter()
                    .map(|&(delta, v, _)| {
                        beats += delta.max(0.0);
                        (
                            (beats * PPQ as f64).round() as Tick,
                            60.0 + v as f64 * 120.0,
                        )
                    })
                    .collect();
                tempo.insert(c.index, pts);
                continue;
            }
            // Destination: 0x2000 = mixer (insert << 6 | slot), 0x4000 alone =
            // the project (tempo, main volume), else a channel. Parameter:
            // 0x8000 | n = plugin parameter n; 0x1F00 | p = mixer parameter p
            // (as in event 225: 192 volume, 193 pan); else a channel
            // parameter (0 volume, 1 pan, ...).
            let why = |w: &str| format!("{} — {w}", c.name);
            let target: Result<(Target, Box<dyn Fn(f32) -> f32>), String> = if dest & 0x2000 != 0 {
                // 0x1000 and 0x4000 are flags here (seen on FL 2024+ links).
                let insert = ((dest & 0x0fff) >> 6) as u32;
                let slot = (dest & 0x3f) as u32;
                let track = insert as u16;
                if (insert as usize) >= song.mixer.len() {
                    Err(why("insert out of range"))
                } else if param & 0x8000 != 0 {
                    let n = param & 0x7fff;
                    let fx = placed
                        .get(&(insert, slot))
                        .and_then(|&(k, _)| song.mixer[insert as usize].fx.get(k).map(|f| (k, f)));
                    let fl = inserts
                        .get(insert as usize)
                        .and_then(|i| i.slots.iter().find(|s| s.slot == slot));
                    match (fx, fl) {
                        (Some((_, f)), _) if f.plugin.is_some() => {
                            let id = f.plugin.as_ref().map(|p| p.id).unwrap_or(0);
                            Ok((
                                Target::PluginParam {
                                    plugin: id,
                                    param: n as u32,
                                },
                                Box::new(|u| u),
                            ))
                        }
                        // Balance / PanOMatic volume (0..320, 256 = 0 dB): the
                        // insert's fader, from where it stands.
                        (Some(_), Some(fl))
                            if n == 1
                                && matches!(
                                    fl.plugin.as_str(),
                                    "Fruity Balance" | "Fruity PanOMatic"
                                ) =>
                        {
                            let fader = song.mixer[insert as usize].volume;
                            Ok((
                                Target::MixerVolume { track },
                                Box::new(move |u: f32| {
                                    (u * 320.0 / 256.0 * fader).min(crate::sequence::FADER_MAX)
                                }),
                            ))
                        }
                        (Some((k, _)), Some(fl))
                            if let Some((extra, conv)) =
                                crate::flp_fx::pass_band(&fl.plugin, &fl.data, n) =>
                        {
                            let at = k + 1 + extra;
                            if song.mixer[insert as usize]
                                .fx
                                .get(at)
                                .is_some_and(|f| f.kind == FxKind::Filter)
                            {
                                Ok((
                                    Target::FxParam {
                                        track,
                                        slot: at as u8,
                                        param: 1,
                                    },
                                    Box::new(conv),
                                ))
                            } else {
                                Err(why("its pass filter found no free slot"))
                            }
                        }
                        (Some((k, _)), Some(fl)) => {
                            match crate::flp_fx::automation(&fl.plugin, n) {
                                Some((ours, conv)) => Ok((
                                    Target::FxParam {
                                        track,
                                        slot: k as u8,
                                        param: ours as u16,
                                    },
                                    Box::new(conv),
                                )),
                                _ => Err(why(&format!(
                                    "{} parameter {n} has no counterpart in the stand-in",
                                    fl.plugin
                                ))),
                            }
                        }
                        (None, Some(fl)) => {
                            Err(why(&format!("its effect {} was not imported", fl.plugin)))
                        }
                        _ => Err(why("its effect slot is empty")),
                    }
                } else if param & 0xff00 == 0x1f00 {
                    match param & 0xff {
                        192 => Ok((
                            Target::MixerVolume { track },
                            Box::new(|u| fl_fader(u * 16000.0)),
                        )),
                        193 => Ok((Target::MixerPan { track }, Box::new(|u| u * 2.0 - 1.0))),
                        1 => match placed.get(&(insert, slot)) {
                            Some(&(k, wet)) => Ok((
                                Target::FxMix {
                                    track,
                                    slot: k as u8,
                                },
                                Box::new(move |u| u * wet),
                            )),
                            None => Err(why("its effect slot was not imported")),
                        },
                        // The insert EQ's gains and frequencies.
                        p @ (208..=210 | 216..=218) => {
                            match placed.get(&(insert, INSERT_EQ_SLOT)) {
                                Some(&(k, _)) => {
                                    let band = (p as usize - 208) % 8;
                                    let gain = p < 216;
                                    let ours = [[1, 3, 6], [0, 2, 5]][!gain as usize][band];
                                    let spec = FxKind::Eq.params()[ours];
                                    let conv: Box<dyn Fn(f32) -> f32> = if gain {
                                        Box::new(move |u| {
                                            ((u * 3600.0 - 1800.0) / 100.0)
                                                .clamp(spec.min, spec.max)
                                        })
                                    } else {
                                        Box::new(move |u| {
                                            insert_eq_freq(u * 65536.0).clamp(spec.min, spec.max)
                                        })
                                    };
                                    Ok((
                                        Target::FxParam {
                                            track,
                                            slot: k as u8,
                                            param: ours as u16,
                                        },
                                        conv,
                                    ))
                                }
                                None => Err(why("the insert EQ is flat here (no slot for it)")),
                            }
                        }
                        0 => match placed.get(&(insert, slot)) {
                            Some(&(k, _)) => Ok((
                                Target::FxEnabled {
                                    track,
                                    slot: k as u8,
                                },
                                Box::new(|u| u),
                            )),
                            None => Err(why("its effect slot was not imported")),
                        },
                        // Send levels to insert p - 64.
                        p @ 64..=191 => {
                            let to = p - 64;
                            if song
                                .mixer
                                .get(track as usize)
                                .is_some_and(|m| m.sends.iter().any(|s| s.to == to))
                            {
                                Ok((Target::SendLevel { track, to }, Box::new(|u| u)))
                            } else if to == 0 {
                                Err(why("the level into Master is not automatable here"))
                            } else {
                                Err(why("the send it moves is not routed here"))
                            }
                        }
                        _ => Err(why("this mixer control is not automatable here")),
                    }
                } else {
                    Err(why("unknown mixer control"))
                }
            } else if dest == 0x4000 && param == 0 {
                // FL's main volume (0.8 = 0 dB, the fader's scale) on top of
                // the Master fader as it stands.
                let master = song.mixer.first().map_or(1.0, |m| m.volume);
                Ok((
                    Target::MixerVolume { track: 0 },
                    Box::new(move |u: f32| {
                        (fl_fader(u * 16000.0) * master).min(crate::sequence::FADER_MAX)
                    }),
                ))
            } else if dest & 0x4000 != 0 {
                Err(why(
                    "this project control (main pitch, ...) is not automatable here",
                ))
            } else {
                let ch = channels.iter().find(|x| x.index == dest as u32);
                match ch.and_then(|x| x.instrument.map(|i| (x, i))) {
                    None => Err(why("its channel was not imported")),
                    Some((x, inst)) => {
                        if param & 0x8000 != 0 {
                            if x.vst.is_some() {
                                Ok((
                                    Target::PluginParam {
                                        plugin: channel_key(x.index),
                                        param: (param & 0x7fff) as u32,
                                    },
                                    Box::new(|u| u),
                                ))
                            } else {
                                Err(why(&format!(
                                    "{} parameters are not automatable from here",
                                    x.plugin
                                )))
                            }
                        } else {
                            match param {
                                0 => Ok((
                                    Target::ChannelVolume { inst },
                                    Box::new(|u| {
                                        (u * 12800.0 / 10000.0)
                                            .powi(2)
                                            .min(crate::sequence::FADER_MAX)
                                    }),
                                )),
                                1 => Ok((Target::ChannelPan { inst }, Box::new(|u| u * 2.0 - 1.0))),
                                _ => Err(why(
                                    "this channel control (filter, pitch, ...) is not automatable here",
                                )),
                            }
                        }
                    }
                }
            };
            let (target, conv) = match target {
                Ok(t) => t,
                Err(e) => {
                    report.automation_notes.push(e);
                    continue;
                }
            };
            // Positions add up; FL's tension bends the curve into a point,
            // ours the curve out of one.
            let mut beats = 0.0;
            let mut points: Vec<Point> = Vec::with_capacity(c.points.len());
            for &(delta, v, tension) in &c.points {
                beats += delta.max(0.0);
                if let Some(prev) = points.last_mut() {
                    prev.tension = tension.clamp(-1.0, 1.0);
                }
                points.push(Point {
                    tick: (beats * PPQ as f64).round() as Tick,
                    value: conv(v.clamp(0.0, 1.0)),
                    tension: 0.0,
                });
            }
            let length = points.last().map_or(1, |p| p.tick).max(1);
            let mut p = Pattern::new(next, &c.name);
            p.color = c.color;
            p.length = length;
            let playback = if c.index >= 0x1_0000 {
                Playback::Events
            } else {
                Playback::Hold
            };
            p.automation = Some(Envelope {
                target,
                points,
                playback,
            });
            song.patterns.push(p.into());
            made.entry(c.index).or_default().push(next);
            report.automations += 1;
            next += 1;
        }
    }
    (made, tempo)
}

/// The song's tempo track from FL's tempo automation clips: each clip's points
/// in playlist time, (clip start, clip-local offset, length, points). The
/// tempo holds between clips (FL keeps the last value) and starts at `base`.
pub(super) fn tempo_map(
    base: f64,
    clips: &mut [(Tick, Tick, Tick, &[(Tick, f64)])],
    events: Vec<(Tick, f64)>,
) -> crate::tempo::TempoMap {
    use crate::tempo::{TEMPO_MAX, TEMPO_MIN, TempoMap, TempoPoint, TempoShape};
    clips.sort_by_key(|c| c.0);
    // (tick, bpm, the curve keeps going to the next point)
    let mut raw: Vec<(Tick, f64, bool)> = vec![(0, base, false)];
    let value = |pts: &[(Tick, f64)], t: Tick| -> f64 {
        let i = pts.partition_point(|p| p.0 <= t);
        match (i.checked_sub(1).map(|i| pts[i]), pts.get(i)) {
            (Some(a), Some(b)) if b.0 > a.0 => {
                a.1 + (b.1 - a.1) * (t - a.0) as f64 / (b.0 - a.0) as f64
            }
            (Some(a), _) => a.1,
            (None, Some(b)) => b.1,
            (None, None) => base,
        }
    };
    for &mut (start, offset, len, pts) in clips.iter_mut() {
        let end = offset + len;
        raw.push((start, value(pts, offset), true));
        for &(t, bpm) in pts.iter().filter(|p| p.0 > offset && p.0 < end) {
            raw.push((start + t - offset, bpm, true));
        }
        // The clip's last value holds after it.
        if let Some(last) = raw.last_mut() {
            last.2 = false;
        }
    }
    raw.extend(events.into_iter().map(|(tick, bpm)| (tick, bpm, false)));
    raw.sort_by_key(|p| p.0);
    let mut map = TempoMap::default();
    for (tick, bpm, ramp) in raw {
        let bpm = bpm.clamp(TEMPO_MIN, TEMPO_MAX);
        let shape = if ramp {
            TempoShape::Linear
        } else {
            TempoShape::Step
        };
        match map.points.last_mut() {
            // Two points on one tick: FL's jump. The later value wins; the
            // segment before it holds if it was flat.
            Some(p) if p.tick >= tick => {
                p.bpm = bpm;
                p.shape = shape;
            }
            _ => map.points.push(TempoPoint { tick, bpm, shape }),
        }
    }
    // A ramp into a jump: the curve before it is flat or close enough.
    for i in 1..map.points.len() {
        if map.points[i - 1].bpm == map.points[i].bpm {
            map.points[i - 1].shape = TempoShape::Step;
        }
    }
    map
}
