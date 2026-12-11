use super::channels::{dwp_name, wrapper_vst};
use super::parse::*;
use super::playlist::playlist_items;
use super::*;
use crate::fx::FxKind;
use crate::sequence::{BAR, Clip, FlPluginState, PPQ};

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
        let b = (n & 0x7f) as u8;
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
fn note(pos: u32, ch: u16, len: u32, key: u16, vel: u8) -> Vec<u8> {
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

#[test]
fn native_host_keeps_generator_state_pitch_and_separate_outputs() {
    let mut data = Vec::new();
    for (index, plugin, state) in [
        (0, "FLEX", b"preset A"),
        (1, "Synth", b"preset B"),
        (2, "Sakura", b"preset C"),
    ] {
        ev_num(&mut data, CH_NEW, index);
        ev_num(&mut data, CH_TYPE, 2);
        ev_num(&mut data, CH_ENABLED, 0);
        ev_num(&mut data, CH_INSERT, 9);
        ev_data(&mut data, PLUGIN_INTERNAL, &utf16(plugin));
        ev_data(&mut data, PLUGIN_DATA, state);
        let mut levels = [0; 12];
        levels[8..].copy_from_slice(&30i32.to_le_bytes());
        ev_data(&mut data, CH_LEVELS, &levels);
    }
    ev_num(&mut data, PAT_NEW, 1);
    ev_data(&mut data, PAT_NOTES, &note(0, 0, 96, 60, 100));
    ev_num(&mut data, ARR_NEW, 0);
    ev_data(&mut data, PLAYLIST, &item(0, 1, 96, 0));
    for _ in 0..3 {
        ev_data(&mut data, INSERT_FLAGS, &[0; 12]);
        ev_data(&mut data, INSERT_ROUTING, &[1]);
        ev_num(&mut data, INSERT_OUTPUT, u32::MAX);
    }
    let mut input = b"FLhd\x06\0\0\0\0\0\x03\0\x60\0FLdt".to_vec();
    input.extend_from_slice(&(data.len() as u32).to_le_bytes());
    input.extend(data);
    let (hosted, midi) = native_host_flp(&input, &[0, 2]).unwrap();
    let (_, report) = read_flp(&hosted).unwrap();
    assert_eq!(midi, vec![1, 3]);
    assert_eq!(report.channels.len(), 4);
    assert!(!report.channels[0].enabled);
    assert_eq!(report.channels[0].data, b"preset A");
    for (index, insert, data) in [(1, 1, b"preset A"), (3, 2, b"preset C")] {
        let channel = &report.channels[index];
        assert!(channel.enabled);
        assert_eq!(channel.insert, Some(insert));
        assert_eq!(channel.data, data);
        assert_eq!(channel.pitch, 30);
    }
    assert!(!report.channels[2].enabled);
    assert!(report.channels[2].data.is_empty());
    let (_, evs) = events(&hosted).unwrap();
    assert!(
        !evs.iter()
            .any(|(id, _)| matches!(*id, PAT_NOTES | PLAYLIST))
    );
    assert_eq!(
        evs.into_iter()
            .filter_map(|(id, v)| match (id, v) {
                (INSERT_OUTPUT, Value::Num(n)) => Some(n),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![u32::MAX, 1, 2],
    );
}
fn item(pos: u32, pattern: u16, len: u32, track: u16) -> Vec<u8> {
    let mut r = vec![0u8; 80];
    r[0..4].copy_from_slice(&pos.to_le_bytes());
    r[4..6].copy_from_slice(&20480u16.to_le_bytes());
    r[6..8].copy_from_slice(&(20480 + pattern).to_le_bytes());
    r[8..12].copy_from_slice(&len.to_le_bytes());
    r[12..14].copy_from_slice(&(499 - track).to_le_bytes());
    r[24..28].copy_from_slice(&(-1i32).to_le_bytes());
    r
}

/// A small FL 2025-style project: two channels, one pattern, two clips.
fn sample_flp() -> Vec<u8> {
    let mut d = Vec::new();
    ev_data(&mut d, FL_VERSION, b"25.1.6.4997\0");
    ev_num(&mut d, TEMPO, 140_000);
    ev_num(&mut d, METER_NUM, 3);
    ev_num(&mut d, METER_DEN, 4);
    ev_num(&mut d, CH_NEW, 0);
    ev_num(&mut d, CH_TYPE, 5);
    ev_data(&mut d, PLUGIN_NAME, &utf16("Automation Clip"));
    ev_num(&mut d, CH_NEW, 1);
    ev_num(&mut d, CH_TYPE, 2);
    ev_data(&mut d, PLUGIN_INTERNAL, &utf16("FLEX"));
    ev_data(&mut d, PLUGIN_NAME, &utf16("Lead"));
    let levels: Vec<u8> = [9600u32, 10000, 30, 256, 0, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    ev_data(&mut d, CH_LEVELS, &levels);
    ev_num(&mut d, PAT_NEW, 1);
    ev_data(&mut d, PAT_NAME, &utf16("Verse"));
    ev_num(&mut d, PAT_COLOR, 0x0000_33ff);
    let mut notes = note(0, 1, 96, 60, 100);
    let mut fine = note(192, 1, 48, 64, 128);
    fine[16] = 133;
    notes.extend(fine);
    notes.extend(note(96, 0, 24, 60, 100));
    // A slide note on the lead, under the second bar of its C note.
    let mut slide = note(48, 1, 24, 67, 100);
    slide[4..6].copy_from_slice(&0x0008u16.to_le_bytes());
    notes.extend(slide);
    ev_data(&mut d, PAT_NOTES, &notes);
    ev_num(&mut d, ARR_NEW, 0);
    let mut pl = item(0, 1, 384, 0);
    pl.extend(item(384, 1, 384, 2));
    ev_data(&mut d, PLAYLIST, &pl);
    let mut t = vec![0u8; 70];
    t[0..4].copy_from_slice(&3u32.to_le_bytes());
    t[4..8].copy_from_slice(&0x0011_2233u32.to_le_bytes());
    t[12] = 1;
    ev_data(&mut d, TRACK_DATA, &t);
    ev_data(&mut d, TRACK_NAME, &utf16("Drums"));
    let mut out = b"FLhd".to_vec();
    out.extend_from_slice(&6u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&96u16.to_le_bytes());
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(d.len() as u32).to_le_bytes());
    out.extend(d);
    out
}

#[test]
fn reads_tempo_channels_patterns_notes_and_playlist() {
    let (song, report) = read_flp(&sample_flp()).unwrap();
    assert_eq!(song.tempo, 140.0);
    assert_eq!(report.meter, (3, 4));
    assert_eq!(report.fl_version, "25.1.6.4997");
    // The automation channel is not an instrument; its note is left out.
    assert_eq!(song.instruments.len(), 1);
    assert_eq!(song.instruments[0].name, "Lead");
    assert!((song.instruments[0].pan - 0.5).abs() < 1e-6);
    assert!((song.instruments[0].volume - 1.0).abs() < 1e-6);
    assert_eq!(report.dropped_notes, 1);
    let p = &song.patterns[0];
    assert_eq!(
        (p.id, p.name.as_str(), p.color),
        (1, "Verse", Some(0xff3300))
    );
    // 96 PPQ → 480: a quarter note at 0, an eighth at beat 3.
    assert_eq!(p.notes.len(), 2);
    assert_eq!(p.slides.len(), 1);
    assert_eq!(
        (
            p.slides[0].start,
            p.slides[0].length,
            p.slides[0].target,
            p.slides[0].instrument
        ),
        (PPQ / 2, PPQ / 4, 67, 1)
    );
    assert_eq!((p.slides[0].group, p.notes[0].group), (0, 0));
    assert_eq!(report.slides, 1);
    assert_eq!(
        (
            p.notes[0].start,
            p.notes[0].length,
            p.notes[0].pitch,
            p.notes[0].velocity
        ),
        (0, PPQ, 60, 100)
    );
    assert_eq!(
        (p.notes[1].start, p.notes[1].length, p.notes[1].velocity),
        (2 * PPQ, PPQ / 2, 127)
    );
    // Standalone FL applies the channel's +30 cent knob.
    assert_eq!(report.channels[1].pitch, 30);
    assert_eq!((p.notes[0].pitch, p.notes[0].fine), (60, 0.0));
    assert_eq!((p.notes[1].pitch, p.notes[1].fine), (65, 30.0));
    assert_eq!(p.length, BAR);
    assert_ne!(p.notes[0].id, p.notes[1].id);
    assert_eq!(song.clips.len(), 2);
    assert_eq!(
        (
            song.clips[1].start,
            song.clips[1].track,
            song.clips[1].length
        ),
        (BAR, 2, Some(BAR))
    );
    assert_eq!(song.tracks[2].name, "Drums");
    assert_eq!(song.tracks[2].color, Some(0x332211));
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.starts_with("Automation Clip: automation clip"))
    );
}

#[test]
fn one_channel_project_keeps_settings_and_that_channel_only() {
    let full = sample_flp();
    let one = channel_flp(&full, 1).unwrap();
    let (song, report) = read_flp(&one).unwrap();
    assert_eq!(song.tempo, 140.0);
    assert_eq!(report.channels.len(), 1);
    assert_eq!(
        (
            report.channels[0].index,
            report.channels[0].name.as_str(),
            report.channels[0].plugin.as_str()
        ),
        (0, "Lead", "FLEX")
    );
    assert_eq!(report.patterns, 0);
    assert!(song.clips.is_empty());
    let st = fl_vsti_state(&full, 1).unwrap();
    assert!(st.starts_with(b"KFV2C") && st[5 + FL_VSTI_HEADER.len()..].starts_with(b"FLhd"));
    assert!(channel_flp(&full, 9).is_err());
}

#[test]
fn directwave_program_name_is_found() {
    let d = b"\x01\x00junk\x00Piano 2.dwph\x00more %FLStudioFactoryData%\\Piano 2\\x.wav";
    assert_eq!(dwp_name(d).as_deref(), Some("Piano 2.dwp"));
    assert_eq!(dwp_name(b"nothing here"), None);
}

#[test]
fn mixer_inserts_routing_and_effects() {
    let mut d = Vec::new();
    ev_num(&mut d, CH_NEW, 0);
    ev_num(&mut d, CH_TYPE, 2);
    ev_data(&mut d, PLUGIN_INTERNAL, &utf16("Sytrus"));
    ev_num(&mut d, CH_INSERT, 20);
    // Channel 1 automates insert 20's fader and its reverb's room size.
    let link = |param: u16, dest: u16| -> Vec<u8> {
        let mut r = vec![0u8; 20];
        r[2..4].copy_from_slice(&1u16.to_le_bytes());
        r[8..10].copy_from_slice(&param.to_le_bytes());
        r[10..12].copy_from_slice(&dest.to_le_bytes());
        r
    };
    ev_data(&mut d, AUTO_LINK, &link(0x1fc0, 0x2000 | 20 << 6));
    ev_data(&mut d, AUTO_LINK, &link(0x8003, 0x2000 | 20 << 6));
    ev_data(&mut d, AUTO_LINK, &link(0x0005, 0x4000));
    ev_num(&mut d, CH_NEW, 1);
    ev_num(&mut d, CH_TYPE, 5);
    ev_data(&mut d, PLUGIN_NAME, &utf16("Swell"));
    let mut pts = [1u32.to_le_bytes(), 64u32.to_le_bytes()].concat();
    pts.push(0);
    pts.extend([4u32, 3, 3].iter().flat_map(|v| v.to_le_bytes()));
    for (pos, v, t) in [(0.0f64, 0.8f64, 0.0f32), (4.0, 0.0, 0.0), (4.0, 1.0, -0.5)] {
        pts.extend(pos.to_le_bytes());
        pts.extend(v.to_le_bytes());
        pts.extend(t.to_le_bytes());
        pts.extend([0, 0, 0, 2]);
    }
    ev_data(&mut d, AUTO_POINTS, &pts);
    let mut clip = item(96 * 4, 0, 96 * 8, 1);
    clip[6..8].copy_from_slice(&1u16.to_le_bytes());
    clip[24..28].copy_from_slice(&2.0f32.to_le_bytes());
    ev_num(&mut d, ARR_NEW, 0);
    ev_data(&mut d, PLAYLIST, &clip);
    let flags = |on: bool| {
        [0u32, if on { 0x0c } else { 0x04 }, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>()
    };
    let mut routes = vec![0u8; 127];
    for i in 0..22u32 {
        ev_data(&mut d, INSERT_FLAGS, &flags(i != 3));
        if i == 20 {
            ev_data(&mut d, PLUGIN_INTERNAL, &utf16("Fruity Reeverb 2"));
            let verb: Vec<u8> = [
                10001i32, 75, 40, 0, 30, 100, 40, 68, 300, 2000, 0, 128, 64, 64, 684, 0,
            ]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
            ev_data(&mut d, PLUGIN_DATA, &verb);
            ev_num(&mut d, SLOT_INDEX, 0);
            ev_data(&mut d, PLUGIN_INTERNAL, &utf16("Edison"));
            ev_num(&mut d, SLOT_INDEX, 1);
            ev_num(&mut d, SLOT_INDEX, 2);
            routes.fill(0);
            routes[21] = 1;
        } else {
            routes.fill(0);
            routes[0] = 1;
        }
        ev_data(&mut d, INSERT_ROUTING, &routes);
        // FL writes the next insert's name after this one's output.
        ev_num(&mut d, INSERT_OUTPUT, 0);
        if i == 19 {
            ev_data(&mut d, INSERT_NAME, &utf16("Lead bus"));
        }
    }
    let rec = |pid: u8, ins: u16, slot: u16, v: i32| -> Vec<u8> {
        [
            vec![0, 0, 0, 0, pid, 0],
            ((ins << 6) | slot).to_le_bytes().to_vec(),
            v.to_le_bytes().to_vec(),
        ]
        .concat()
    };
    let params = [
        rec(192, 20, 0, 16000),
        rec(193, 20, 0, -3200),
        rec(64 + 21, 20, 0, 6400),
        rec(1, 20, 0, 6400),
        rec(208, 20, 0, -600),
        rec(217, 20, 0, 40000),
        rec(194, 20, 0, 32),
        rec(210, 21, 0, 300),
    ]
    .concat();
    ev_data(&mut d, MIXER_PARAMS, &params);
    let mut f = b"FLhd".to_vec();
    f.extend_from_slice(&6u32.to_le_bytes());
    f.extend_from_slice(&[0, 0, 1, 0, 96, 0]);
    f.extend_from_slice(b"FLdt");
    f.extend_from_slice(&(d.len() as u32).to_le_bytes());
    f.extend(d);
    let (song, report) = read_flp(&f).unwrap();
    assert_eq!(song.mixer.len(), 22);
    assert_eq!(song.instruments[0].mixer, 20);
    let t = &song.mixer[20];
    assert_eq!(t.name, "Lead bus");
    assert!((t.volume - crate::sequence::FADER_MAX).abs() < 1e-6);
    assert!((t.pan + 0.5).abs() < 1e-6);
    assert!(!t.to_master);
    assert_eq!(t.sends.len(), 1);
    assert_eq!((t.sends[0].to, t.sends[0].level), (21, 0.5));
    // The reverb, then FL's insert EQ: low band -6 dB at FL's 90 Hz.
    assert_eq!(t.fx.len(), 2);
    assert_eq!(t.fx[1].kind, FxKind::Eq);
    assert_eq!(t.fx[1].params[1], -6.0);
    assert!(
        (t.fx[1].params[0] - 89.5).abs() < 0.5,
        "{}",
        t.fx[1].params[0]
    );
    // A moved mid band: an EQ slot (FL's 40000 ≈ 3.2 kHz).
    assert!(
        (t.fx[1].params[2] - 3186.0).abs() < 2.0,
        "{}",
        t.fx[1].params[2]
    );
    assert_eq!(t.sep, -0.5, "half way to mono");
    // FL's EQ on its usual bands: the strip EQ.
    assert_eq!(song.mixer[21].eq, [0.0, 0.0, 3.0]);
    assert_eq!(report.insert_eqs, 2);
    assert_eq!(t.fx[0].kind, FxKind::RoomReverb);
    // Its settings carried over, so it plays: room size 30, low cut 75 Hz,
    // wet 64/128.
    assert!(t.fx[0].enabled && (t.fx[0].mix - 0.5).abs() < 1e-6);
    assert_eq!(
        (t.fx[0].params[0], t.fx[0].params[3], t.fx[0].params[4]),
        (30.0, 75.0, 50.0)
    );
    assert!(song.mixer[3].muted && !song.mixer[4].muted);
    assert!(song.mixer[5].to_master);
    assert_eq!(report.skipped_effects, ["Edison"]);
    assert_eq!((report.converted_effects, report.stand_in_effects), (1, 0));
    // Automation: two targets → two patterns, each with a clip at bar 2;
    // tempo automation is reported, not moved.
    use crate::automation::Target;
    let autos: Vec<_> = song
        .patterns
        .iter()
        .filter_map(|p| p.automation.as_ref().map(|e| (p, e)))
        .collect();
    assert_eq!(autos.len(), 2);
    let (p, vol) = autos[0];
    assert_eq!(vol.target, Target::MixerVolume { track: 20 });
    assert_eq!(p.name, "Swell");
    assert_eq!(
        vol.points.iter().map(|p| p.tick).collect::<Vec<_>>(),
        [0, 4 * PPQ, 8 * PPQ]
    );
    // 0.8 of FL's fader = 0 dB; tension -0.5 bends the curve into the
    // last point, ours sits on the point before.
    assert!((vol.points[0].value - 1.0).abs() < 1e-5 && vol.points[1].value == 0.0);
    assert_eq!((vol.points[1].tension, vol.points[2].tension), (-0.5, 0.0));
    assert_eq!(
        autos[1].1.target,
        Target::FxParam {
            track: 20,
            slot: 0,
            param: 0
        }
    );
    assert_eq!(autos[1].1.points[2].value, 100.0);
    let clips: Vec<_> = song
        .clips
        .iter()
        .filter(|c| autos.iter().any(|(p, _)| p.id == c.pattern))
        .collect();
    assert_eq!(clips.len(), 2);
    assert_eq!(
        (
            clips[0].start,
            clips[0].length,
            clips[0].track,
            clips[0].offset
        ),
        (BAR, Some(2 * BAR), 1, 2 * PPQ)
    );
    assert_eq!(report.automations, 2);
    // The same clip drives the tempo (0.8 → 156, 0 → 60, 1 → 180 BPM over
    // its 2 bars from 2 beats in): the song's tempo track.
    use crate::tempo::TempoShape::*;
    let t: Vec<_> = song
        .tempo_map
        .points
        .iter()
        .map(|p| (p.tick, p.bpm.round(), p.shape))
        .collect();
    assert_eq!(
        t,
        [
            (0, 120.0, Step),
            (BAR, 108.0, Linear),
            (BAR + 2 * PPQ, 60.0, Linear),
            (BAR + 6 * PPQ, 180.0, Step)
        ]
    );
}

#[test]
fn audio_clips_play_their_sample_from_their_start() {
    let mut d = Vec::new();
    ev_num(&mut d, TEMPO, 120_000);
    ev_num(&mut d, CH_NEW, 0);
    // FL 2025 writes audio clip channels as type 4 without a plugin.
    ev_num(&mut d, CH_TYPE, 4);
    ev_data(&mut d, PLUGIN_NAME, &utf16("Vox"));
    ev_data(&mut d, SAMPLE_PATH, &utf16("C:\\vox.wav"));
    ev_num(&mut d, ARR_NEW, 0);
    let clip = |bar: u32, ms: f32, len_bars: u32| {
        let mut r = item(96 * 4 * bar, 0, 96 * 4 * len_bars, 0);
        r[6..8].copy_from_slice(&0u16.to_le_bytes());
        r[24..28].copy_from_slice(&ms.to_le_bytes());
        r
    };
    // Audio clip offsets are milliseconds into the sample.
    let pl = [clip(0, -1.0, 2), clip(4, 0.0, 1), clip(8, 3000.0, 1)].concat();
    ev_data(&mut d, PLAYLIST, &pl);
    let mut f = b"FLhd".to_vec();
    f.extend_from_slice(&6u32.to_le_bytes());
    f.extend_from_slice(&[0, 0, 1, 0, 96, 0]);
    f.extend_from_slice(b"FLdt");
    f.extend_from_slice(&(d.len() as u32).to_le_bytes());
    f.extend(d);
    let (song, report) = read_flp(&f).unwrap();
    assert_eq!(report.audio_imported, 3);
    assert_eq!(song.clips.len(), 3);
    // Two start points → two one-note patterns (keys 60 and 61); the
    // whole-sample one is as long as its longest clip.
    let key = |c: &Clip| {
        song.patterns
            .iter()
            .find(|p| p.id == c.pattern)
            .map(|p| (p.notes[0].pitch, p.notes[0].length))
            .unwrap()
    };
    assert_eq!(key(&song.clips[0]), (60, 2 * BAR));
    assert_eq!(song.clips[0].pattern, song.clips[1].pattern);
    assert_eq!(key(&song.clips[2]), (61, BAR));
    assert_eq!(
        (song.clips[2].start, song.clips[2].length),
        (8 * BAR, Some(BAR))
    );
    assert_eq!(
        report.audio_slices,
        [(
            song.instruments[0].id,
            AudioSlices {
                slices: vec![AudioSlice::at(0.0), AudioSlice::at(3.0)],
                tune_cents: 0.0
            }
        )]
    );
    let preset = crate::sequence::SamplePreset::from_sample("v", 1000, vec![[0.0; 2]; 5000]);
    let cut = slice_preset(
        preset,
        &AudioSlices {
            slices: vec![AudioSlice::at(0.0), AudioSlice::at(3.0)],
            tune_cents: 0.0,
        },
    );
    assert_eq!(cut.zones.len(), 2);
    assert_eq!(
        (
            cut.zones[1].root,
            cut.zones[1].low,
            cut.zones[1].high,
            cut.zones[1].offset
        ),
        (61, 61, 61, 3000)
    );
    assert_eq!(
        (cut.zones[0].low, cut.zones[0].high, cut.zones[0].offset),
        (60, 60, 0)
    );

    // Played by the engine: a sample quiet for 3 s, loud after. The clip
    // at bar 0 sounds quiet, the one starting 3 s in sounds loud.
    let rate = 8000;
    let frames: Vec<[f32; 2]> = (0..rate * 6)
        .map(|i| {
            let a = if i < rate * 3 { 0.1 } else { 0.6 };
            let v = a * (i as f32 * 0.25).sin();
            [v, v]
        })
        .collect();
    let preset = crate::sequence::SamplePreset::from_sample("v", rate as u32, frames);
    let mut song = song;
    let id = song.instruments[0].id;
    song.set_sampler_preset(id, slice_preset(preset, &report.audio_slices[0].1))
        .unwrap();
    let out = crate::render::render_audio(
        &song,
        0,
        true,
        crate::render::Tail::Cut,
        &Default::default(),
        &mut |_| {},
    )
    .unwrap();
    let bar = 2 * crate::render::RATE as usize; // 120 BPM, 4/4
    let peak = |from: usize| crate::render::peak(&out[from..from + bar / 4]);
    let (quiet, loud) = (peak(bar / 4), peak(8 * bar + bar / 4));
    assert!(
        quiet > 0.01 && loud > quiet * 3.0,
        "quiet {quiet} loud {loud}"
    );
}

#[test]
fn solo_project_keeps_one_channel_dry() {
    let full = sample_flp();
    let solo = solo_channel_flp(&full, 1).unwrap();
    let (song, report) = read_flp(&solo).unwrap();
    assert!(report.channels.iter().all(|c| c.enabled == (c.index == 1)));
    assert_eq!(song.patterns[0].notes.len(), 2);
    assert!(solo_channel_flp(&full, 7).is_err());
}

#[test]
fn mixer_addresses_keep_old_and_new_inserts_in_order() {
    assert_eq!(mixer_address(0x2001), Some((0, 1)));
    assert_eq!(mixer_address(0x3f80), Some((126, 0)));
    assert_eq!(mixer_address(0x7001), Some((0, 1)));
    assert_eq!(mixer_address(0x7349), Some((13, 9)));
    assert_eq!(mixer_address(0x8001), Some((64, 1)));
    assert_eq!(mixer_address(0x8f80), Some((126, 0)));
    assert_eq!(mixer_address(0x4000), None);
    assert_eq!(mixer_address(0xe000), None);
}

#[test]
fn rejects_other_files() {
    assert!(read_flp(b"RIFF....").is_err());
    let mut bad = sample_flp();
    bad.truncate(40);
    // A cut file reads what it can or reports truncation, never panics.
    let _ = read_flp(&bad);
}

#[test]
fn playlist_layout_mute_bit_and_stretch_pitch() {
    // 88-byte records (FL 25.2+): the layout event says so; the sample
    // window is in ticks.
    let mut r = item(0, 0, 96, 0);
    r.resize(88, 0);
    r[18..20].copy_from_slice(&0x2040u16.to_le_bytes());
    r[24..28].copy_from_slice(&48i32.to_le_bytes());
    let two = [r.clone(), r].concat();
    let items = playlist_items(&two, Some(0xF));
    assert_eq!(items.len(), 2);
    assert!(items[0].muted && items[0].window_ticks);
    // 48 ticks at 120 BPM, PPQ 96 = a quarter second.
    assert!((items[0].audio_start(60.0 / 120.0 / 96.0) - 0.25).abs() < 1e-9);
    // FL 2025.1 (layout 7): 80 bytes, offset in ms; 0x1000 alone is not mute.
    let mut r = item(0, 0, 96, 0);
    r[18..20].copy_from_slice(&0x1040u16.to_le_bytes());
    r[24..28].copy_from_slice(&967.7419f32.to_le_bytes());
    let items = playlist_items(&r, Some(7));
    assert!(!items[0].muted && !items[0].window_ticks);
    assert!((items[0].audio_start(1.0) - 0.9677419).abs() < 1e-6);
    // Without the event the size is found from the records.
    assert_eq!(playlist_items(&[r.clone(), r].concat(), None).len(), 2);

    let resample = FlpStretch {
        pitch: 300,
        multiplier: 10000,
        mode: 0,
    };
    assert_eq!(resample.cents(), 1500.0);
    let auto = FlpStretch {
        mode: 5,
        ..resample
    };
    assert_eq!(auto.cents(), 300.0);
    let preset = crate::sequence::SamplePreset::from_sample("v", 1000, vec![[0.0; 2]; 100]);
    let one = slice_preset(
        preset,
        &AudioSlices {
            slices: vec![AudioSlice::at(0.0)],
            tune_cents: -400.0,
        },
    );
    assert_eq!(one.zones.len(), 1);
    assert_eq!(one.zones[0].tune_cents, -400.0);

    // Fades: a clip window 0.01..0.05 s fading 10 ms in and 20 ms out.
    let mut r = item(0, 0, 96, 0);
    r[6..8].copy_from_slice(&0u16.to_le_bytes());
    r[24..28].copy_from_slice(&10f32.to_le_bytes());
    r[28..32].copy_from_slice(&50f32.to_le_bytes());
    r[36..40].copy_from_slice(&10f32.to_le_bytes());
    r[44..48].copy_from_slice(&20f32.to_le_bytes());
    let cut = playlist_items(&r, Some(7))[0].audio_slice(1.0);
    assert_eq!(cut.end, Some(0.05));
    let preset = crate::sequence::SamplePreset::from_sample("v", 1000, vec![[1.0; 2]; 100]);
    let z = &slice_preset(
        preset,
        &AudioSlices {
            slices: vec![AudioSlice::at(0.0), cut],
            tune_cents: 0.0,
        },
    )
    .zones[1];
    assert_eq!((z.offset, z.end, z.fade_in, z.fade_out), (10, 50, 10, 20));
    assert_eq!(z.fade_gain(10.0), 0.0);
    assert_eq!(z.fade_gain(15.0), 0.5);
    assert_eq!(z.fade_gain(25.0), 1.0);
    assert_eq!(z.fade_gain(40.0), 0.5);
}

/// The FL 21 demo with vocal audio clips: offsets are milliseconds.
#[test]
fn demo_audio_clips_start_where_fl_starts_them() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = std::path::Path::new(&home).join(
        ".local/share/keyframexl/wine32-prefix/drive_c/Program Files/Image-Line/FL Studio 21/Data/Demo projects/NewStuff.flp",
    );
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let (_, report) = read_flp(&bytes).unwrap();
    let all: Vec<f64> = report
        .audio_slices
        .iter()
        .flat_map(|(_, s)| s.slices.iter().map(|x| x.start))
        .collect();
    assert!(all.iter().any(|s| (s - 0.9677419).abs() < 1e-4), "{all:?}");
    // The longest sample there (KARRA LEAD VOCAL.ogg) is 226 s.
    assert!(
        all.iter().all(|s| *s < 226.0),
        "offsets inside the samples: {all:?}"
    );
    assert!(report.audio_slices.iter().any(|(_, s)| s.tune_cents != 0.0));
    // Its first vocal clip fades in 25.2 ms and out 10.08 ms, ending at 3871 ms.
    assert!(report.audio_faded > 0);
    let faded = report
        .audio_slices
        .iter()
        .flat_map(|(_, s)| &s.slices)
        .find(|x| (x.start - 0.9677419).abs() < 1e-4 && x.fade_in > 0.0)
        .copied()
        .unwrap();
    assert!((faded.fade_in - 0.0252).abs() < 1e-4, "{faded:?}");
    assert!((faded.end.unwrap() - 3.871).abs() < 1e-3, "{faded:?}");
}

#[test]
fn user_projects_when_present() {
    // Real FL 2025 projects on the developer machine; skipped elsewhere.
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = std::path::Path::new(&home)
        .join("Документи/Image-Line/FL Studio/Projects/Dear Abonent/Dear Abonent-backip.flp");
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let (song, report) = read_flp(&bytes).unwrap();
    assert!((song.tempo - 94.661).abs() < 1e-3);
    assert_eq!(report.patterns, 18);
    assert!(report.notes > 100);
    assert!(report.clips > 20);
    assert!(song.instruments.iter().any(|i| i.name == "Good 80 Super"));
    // Channels keep FL's inserts; inserts keep their faders and effects.
    assert!(song.instruments.iter().any(|i| i.mixer == 12));
    assert!(song.mixer.iter().map(|t| t.fx.len()).sum::<usize>() > 10);
    assert_eq!(report.inserts[0].volume, Some(12170));
    assert_eq!(report.inserts[4].volume, Some(14423));
    assert_eq!(report.inserts[7].volume, Some(10059));
    assert!(song.mixer[0].volume < 1.0);
    assert!(song.mixer[4].volume > 1.0);
    assert_eq!(report.inserts[0].slots[1].mix, 0.0);
    let phone_eq = song.mixer[0]
        .fx
        .iter()
        .position(|fx| fx.kind == FxKind::ParamEq)
        .unwrap();
    let mix = crate::automation::Target::FxMix {
        track: 0,
        slot: phone_eq as u8,
    };
    assert_eq!(mix.current(&song), Some(0.0));
    let mut values = Vec::with_capacity(16);
    let master_mix = |raw_tick, values: &mut Vec<_>| {
        crate::automation::values_at(&song, raw_tick * PPQ / 96, values);
        crate::automation::find(values, mix)
    };
    assert_eq!(master_mix(2200, &mut values), None);
    assert!(master_mix(5800, &mut values).is_some_and(|v| v > 0.0 && v < 1.0));
    assert_eq!(master_mix(6044, &mut values), master_mix(6070, &mut values));
    assert!(report.inserts[0].slots.iter().any(|s| !s.enabled));
    assert!(
        song.tempo_map.points.iter().any(|p| {
            (p.bpm - 58.378).abs() < 1e-6 && p.shape == crate::tempo::TempoShape::Step
        })
    );
    assert!(
        song.patterns
            .iter()
            .any(|p| p.automation.as_ref().is_some_and(|env| {
                matches!(
                    env.target,
                    crate::automation::Target::FxMix { track: 8, .. }
                ) && env.points.len() > 2
            }))
    );
    song.validate().unwrap();
}

#[test]
fn user_project_plugins_carry_their_state() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = std::path::Path::new(&home)
        .join("Документи/Image-Line/FL Studio/Projects/Dear Abonent/Dear Abonent-backip.flp");
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let (song, report) = read_flp(&bytes).unwrap();
    let vst = |n: &str| {
        report
            .channels
            .iter()
            .find_map(|c| c.vst.clone().filter(|v| v.name == n))
            .unwrap()
    };
    let ssd = vst("SSDSampler5");
    assert!(!ssd.vst3 && ssd.state.starts_with(b"KFV2CVC2!"));
    let piano = vst("Grand Piano");
    assert!(piano.vst3 && piano.path.ends_with("Grand Piano.vst3") && piano.state.len() > 1000);
    use base64::Engine as _;
    let decode = |state: &FlPluginState| {
        base64::engine::general_purpose::STANDARD
            .decode(state.state.as_bytes())
            .unwrap()
    };
    for (name, plugin) in [("Bass", "Sakura"), ("Good 80 Super", "FLEX")] {
        let state = song
            .instruments
            .iter()
            .find(|i| i.name == name)
            .unwrap()
            .fl_plugin
            .as_ref()
            .unwrap();
        assert_eq!(state.name, plugin);
        assert_eq!(
            decode(state),
            report
                .channels
                .iter()
                .find(|c| c.name == name)
                .unwrap()
                .data
        );
    }
    let eq = &song.mixer[0].fl_slots[1];
    assert_eq!(eq.plugin.name, "Fruity Parametric EQ 2");
    assert_eq!(decode(&eq.plugin), report.inserts[0].slots[1].data);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("import.kfxl");
    crate::project_io::save(&song, &path).unwrap();
    let reopened = crate::project_io::open(&path).unwrap();
    assert_eq!(reopened.mixer[0].fl_slots, song.mixer[0].fl_slots);
    assert_eq!(
        reopened.instruments[9].fl_plugin,
        song.instruments[9].fl_plugin
    );
}

#[test]
fn vst_wrapper_data_gives_name_kind_and_state() {
    fn rec(id: u32, d: &[u8]) -> Vec<u8> {
        [
            id.to_le_bytes().as_slice(),
            &(d.len() as u64).to_le_bytes(),
            d,
        ]
        .concat()
    }
    let chunk = b"VC2!state";
    let mut v2 = vec![0xf7, 0xff, 0xff, 0xff, 0x0d, 0xfe, 0xff, 0xff, 0xff];
    v2.extend((chunk.len() as u64).to_le_bytes());
    v2.extend([0, 0, 0, 0]);
    v2.extend(chunk);
    let d = [
        vec![12, 0, 0, 0],
        rec(50, &[4, 0, 0, 0]),
        rec(54, b"Synth X"),
        rec(56, b"Vendor"),
        rec(53, &v2),
    ]
    .concat();
    let v = wrapper_vst(&d).unwrap();
    assert_eq!(
        (v.name.as_str(), v.vendor.as_str(), v.vst3),
        ("Synth X", "Vendor", false)
    );
    assert_eq!(v.state, b"KFV2CVC2!state");
    let v3state = [
        vec![1, 0, 0, 0],
        rec(1, &[0; 64]),
        rec(3, b"component"),
        rec(4, &[0; 8]),
    ]
    .concat();
    let d = [
        vec![12, 0, 0, 0],
        rec(50, &[8, 0, 0, 0]),
        rec(54, b"Piano"),
        rec(53, &v3state),
    ]
    .concat();
    let v = wrapper_vst(&d).unwrap();
    assert!(v.vst3);
    assert_eq!(v.state, b"component");
}

#[test]
#[cfg(unix)]
fn fl_paths_resolve_into_the_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let pfx = dir.path();
    std::fs::create_dir_all(pfx.join("drive_c/Program Files/Image-Line/FL Studio 2025/Data"))
        .unwrap();
    std::fs::write(
        pfx.join("drive_c/Program Files/Image-Line/FL Studio 2025/Data/Kick.wav"),
        b"",
    )
    .unwrap();
    std::fs::create_dir_all(pfx.join("dosdevices")).unwrap();
    std::os::unix::fs::symlink("../drive_c", pfx.join("dosdevices/c:")).unwrap();
    let install = pfx.join("dosdevices/c:/Program Files/Image-Line/FL Studio 2025");
    let got = resolve_path("%FLStudioFactoryData%\\Data\\Kick.wav", pfx, Some(&install)).unwrap();
    assert!(got.ends_with("Data/Kick.wav") && got.exists());
    // Different case than on disk, as Windows paths often are.
    let got = resolve_path(
        "C:\\program files\\image-line\\FL STUDIO 2025\\data\\kick.WAV",
        pfx,
        None,
    )
    .unwrap();
    assert!(got.exists());
    assert!(resolve_path("C:\\nothing\\here.wav", pfx, None).is_none());
}
