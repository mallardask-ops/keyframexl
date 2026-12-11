use super::parse::*;

/// FL Studio VSTi's state: a 737-byte header of its own, then a whole FL
/// project. The header is the one the plugin saves for its default project.
pub const FL_VSTI_HEADER: &[u8] = include_bytes!("../../assets/fl-vsti-header.bin");

/// A project holding only channel `index` of `bytes` (as channel 0, so it
/// is the selected one and plays FL Studio VSTi's MIDI input): the project's
/// own settings before the first pattern or channel, then that channel's
/// events up to the next channel, pattern, arrangement or the mixer.
pub fn channel_flp(bytes: &[u8], index: u32) -> Result<Vec<u8>, String> {
    let (_, evs, data_start) = events_at(bytes)?;
    let first = evs
        .iter()
        .position(|(id, _, _)| *id == CH_NEW || *id == PAT_NEW)
        .ok_or("No channels in the project")?;
    let start = evs
        .iter()
        .position(|(id, v, _)| *id == CH_NEW && matches!(v, Value::Num(i) if *i == index))
        .ok_or("No such channel")?;
    let stop = evs[start + 1..]
        .iter()
        .position(|(id, _, _)| [CH_NEW, PAT_NEW, ARR_NEW].contains(id) || MIXER_START.contains(id))
        .map_or(evs.len(), |n| start + 1 + n);
    let mut body = Vec::new();
    for (_, _, r) in &evs[..first] {
        body.extend_from_slice(&bytes[r.clone()]);
    }
    body.extend_from_slice(&[CH_NEW, 0, 0]);
    for (_, _, r) in &evs[start + 1..stop] {
        body.extend_from_slice(&bytes[r.clone()]);
    }
    let mut out = bytes[..data_start - 8].to_vec();
    // The header's channel count (bytes 10..12): one.
    if out.len() >= 12 {
        out[10..12].copy_from_slice(&1u16.to_le_bytes());
    }
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    Ok(out)
}

/// The project with only channel `index` sounding, dry: every other channel
/// switched off, this one played straight into Master, and Master's effects,
/// EQ and fader neutral. FL Studio renders it for a channel that cannot play
/// here (FLEX): the insert effects then come from KeyFrameXL's own mixer.
pub fn solo_channel_flp(bytes: &[u8], index: u32) -> Result<Vec<u8>, String> {
    let (_, evs, data_start) = events_at(bytes)?;
    if !evs
        .iter()
        .any(|(id, v, _)| *id == CH_NEW && matches!(v, Value::Num(i) if *i == index))
    {
        return Err("No such channel".into());
    }
    let mut body = Vec::with_capacity(bytes.len());
    let mut channel: Option<u32> = None;
    let mut directwave = false;
    let mut mixer = false;
    for (id, v, r) in &evs {
        match (*id, v) {
            (CH_NEW, Value::Num(i)) => {
                channel = Some(*i);
                directwave = false;
            }
            (PAT_NEW, _) | (ARR_NEW, _) => channel = None,
            (i, _) if MIXER_START.contains(&i) => {
                channel = None;
                mixer = true;
            }
            (PLUGIN_INTERNAL, Value::Data(d)) if channel.is_some() => {
                directwave = text(d) == "DirectWave";
            }
            _ => {}
        }
        // The dry render routes straight to Master and needs no mixer plugins.
        if mixer
            && matches!(
                *id,
                PLUGIN_INTERNAL | PLUGIN_NAME | PLUGIN_WRAPPER | PLUGIN_DATA
            )
        {
            continue;
        }
        match (*id, v, channel) {
            // A muted DirectWave still searches for every missing sample at load.
            (PLUGIN_DATA, _, Some(c)) if c != index && directwave => continue,
            (CH_ENABLED, _, Some(c)) => {
                body.extend_from_slice(&[CH_ENABLED, (c == index) as u8]);
                continue;
            }
            (CH_INSERT, _, Some(c)) if c == index => {
                body.push(CH_INSERT);
                body.extend_from_slice(&0u16.to_le_bytes());
                continue;
            }
            (MIXER_PARAMS, Value::Data(d), _) => {
                let mut d = d.to_vec();
                for rec in d.as_chunks_mut::<12>().0 {
                    let (pid, packed) = (rec[4], u16::from_le_bytes([rec[6], rec[7]]));
                    if packed == 0x4000 && pid == 0 && rec[5] == 0 {
                        rec[8..12].copy_from_slice(&12800i32.to_le_bytes());
                        continue;
                    }
                    if mixer_address(packed).map(|(insert, _)| insert) != Some(0) {
                        continue;
                    }
                    let value: Option<i32> = match pid {
                        0 => Some(0),
                        192 => Some(12800),
                        193 | 194 | 208..=210 => Some(0),
                        _ => None,
                    };
                    if let Some(v) = value {
                        rec[8..12].copy_from_slice(&v.to_le_bytes());
                    }
                }
                body.push(MIXER_PARAMS);
                let mut n = d.len();
                loop {
                    let b = (n & 0x7f) as u8;
                    n >>= 7;
                    body.push(if n > 0 { b | 0x80 } else { b });
                    if n == 0 {
                        break;
                    }
                }
                body.extend_from_slice(&d);
                continue;
            }
            _ => {}
        }
        body.extend_from_slice(&bytes[r.clone()]);
        // Channels without the switch are on: say it right away.
        if let (CH_NEW, Value::Num(i)) = (*id, v) {
            body.extend_from_slice(&[CH_ENABLED, (*i == index) as u8]);
        }
    }
    let mut out = bytes[..data_start - 8].to_vec();
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    Ok(out)
}

/// FL Studio VSTi state (KeyFrameXL's VST2 format) playing channel `index`.
pub fn fl_vsti_state(bytes: &[u8], index: u32) -> Result<Vec<u8>, String> {
    Ok([
        b"KFV2C".as_slice(),
        FL_VSTI_HEADER,
        &channel_flp(bytes, index)?,
    ]
    .concat())
}

/// A playback-only project for the standalone FL bridge. Keep channel
/// indices stable for FL's MIDI scripting API; only the requested generators
/// retain their plugin state. Each one goes to its own stereo ASIO output.
pub fn native_host_flp(bytes: &[u8], channels: &[u32]) -> Result<(Vec<u8>, Vec<u32>), String> {
    if channels.is_empty() || channels.len() > 16 {
        return Err("The FL bridge needs between one and sixteen channels".into());
    }
    let (_, evs, data_start) = events_at(bytes)?;
    let mut initial = vec![CH_NEW, 0, 0, CH_TYPE, 0, CH_ENABLED, 0, CH_INSERT, 0, 0];
    // The first FLEX instance can fail during a cold Wine start. Initialize
    // it on an unused channel before loading any of the routed presets.
    for (first, (id, value, _)) in evs.iter().enumerate() {
        if *id != CH_NEW || !matches!(value, Value::Num(i) if channels.contains(i)) {
            continue;
        }
        let events = evs[first + 1..].iter().take_while(|(id, _, _)| {
            !matches!(*id, PAT_NEW | CH_NEW | ARR_NEW) && !MIXER_START.contains(id)
        });
        if events.clone().any(|(id, value, _)| {
            *id == PLUGIN_INTERNAL
                && matches!(value, Value::Data(d) if text(d).eq_ignore_ascii_case("FLEX"))
        }) {
            initial[4] = 2;
            for (id, value, range) in events {
                match (*id, value) {
                    (PLUGIN_INTERNAL | PLUGIN_DATA, _) => {
                        initial.extend_from_slice(&bytes[range.clone()])
                    }
                    (PLUGIN_WRAPPER, Value::Data(data)) if data.len() >= 20 => {
                        write_hidden_wrapper(&mut initial, data);
                    }
                    _ => {}
                }
            }
            break;
        }
    }
    let mut body = Vec::new();
    let mut channel = None;
    let mut insert = None;
    let mut found = 0;
    let mut outputs = 0;
    let mut ordinal = 0u16;
    let mut midi = vec![0; channels.len()];
    for (id, value, range) in evs {
        match (id, value) {
            (CH_NEW, Value::Num(index)) => {
                let slot = channels.iter().position(|&c| c == index);
                channel = Some(slot);
                if ordinal == 0 {
                    body.extend_from_slice(&initial);
                }
                ordinal = ordinal
                    .checked_add(1)
                    .ok_or("Too many channels for the FL bridge")?;
                body.push(CH_NEW);
                body.extend_from_slice(&ordinal.to_le_bytes());
                if let Some(slot) = slot {
                    found += 1;
                    midi[slot] = u32::from(ordinal);
                    body.extend_from_slice(&[CH_ENABLED, 1, CH_INSERT, slot as u8 + 1, 0]);
                } else {
                    body.extend_from_slice(&[CH_TYPE, 0, CH_ENABLED, 0]);
                }
                continue;
            }
            (PAT_NEW | ARR_NEW, _) => channel = None,
            (i, _) if MIXER_START.contains(&i) => {
                channel = None;
                if i == INSERT_FLAGS {
                    insert = Some(insert.map_or(0, |n| n + 1));
                }
            }
            _ => {}
        }
        if matches!(
            id,
            PAT_EVENTS | INITIALIZED_CONTROLS | AUTO_LINK | PAT_NOTES | PLAYLIST
        ) || matches!(channel, Some(None))
        {
            continue;
        }
        if matches!(channel, Some(Some(_))) {
            match (id, value) {
                (CH_ENABLED | CH_INSERT, _) => continue,
                (PLUGIN_WRAPPER, Value::Data(data)) if data.len() >= 20 => {
                    write_hidden_wrapper(&mut body, data);
                    continue;
                }
                (CH_LEVELS, Value::Data(data)) if data.len() >= 8 => {
                    let mut levels = data.to_vec();
                    levels[..4].copy_from_slice(&6400u32.to_le_bytes());
                    levels[4..8].copy_from_slice(&10000u32.to_le_bytes());
                    write_event(&mut body, id, &levels);
                    continue;
                }
                _ => {}
            }
        }
        if let Some(track) = insert {
            match (id, value) {
                (PLUGIN_INTERNAL | PLUGIN_NAME | PLUGIN_WRAPPER | PLUGIN_DATA, _) => continue,
                (INSERT_FLAGS, Value::Data(data)) if track <= channels.len() && data.len() >= 8 => {
                    let mut flags = data.to_vec();
                    flags[4..8].copy_from_slice(&0x0cu32.to_le_bytes());
                    write_event(&mut body, id, &flags);
                    continue;
                }
                (INSERT_ROUTING, Value::Data(data)) if track <= channels.len() => {
                    write_event(&mut body, id, &vec![0; data.len()]);
                    continue;
                }
                (INSERT_OUTPUT, _) if (1..=channels.len()).contains(&track) => {
                    body.push(id);
                    body.extend_from_slice(&(track as u32).to_le_bytes());
                    outputs += 1;
                    continue;
                }
                (MIXER_PARAMS, Value::Data(data)) => {
                    let mut params = data.to_vec();
                    for r in params.as_chunks_mut::<12>().0 {
                        let addr = le16(r, 6);
                        let gain = if addr == 0x4000 && r[4..6] == [0, 0] {
                            Some(12800i32)
                        } else if mixer_address(addr).is_some_and(|(i, _)| i <= channels.len()) {
                            match r[4] {
                                192 => Some(12800),
                                193 | 194 | 208..=210 => Some(0),
                                _ => None,
                            }
                        } else {
                            None
                        };
                        if let Some(gain) = gain {
                            r[8..12].copy_from_slice(&gain.to_le_bytes());
                        }
                    }
                    write_event(&mut body, id, &params);
                    continue;
                }
                _ => {}
            }
        }
        body.extend_from_slice(&bytes[range]);
    }
    if found != channels.len() || outputs != channels.len() {
        return Err("The source project does not have the channels or mixer outputs needed by the FL bridge".into());
    }
    let mut project = bytes[..data_start - 4].to_vec();
    let count = ordinal
        .checked_add(1)
        .ok_or("Too many channels for the FL bridge")?;
    project[10..12].copy_from_slice(&count.to_le_bytes());
    project.extend_from_slice(&(body.len() as u32).to_le_bytes());
    project.extend(body);
    Ok((project, midi))
}

fn write_hidden_wrapper(body: &mut Vec<u8>, data: &[u8]) {
    let mut wrapper = data.to_vec();
    let flags = le32(data, 16) & !0x205; // visible, detached, editor window state
    wrapper[16..20].copy_from_slice(&flags.to_le_bytes());
    write_event(body, PLUGIN_WRAPPER, &wrapper);
}

fn write_event(body: &mut Vec<u8>, id: u8, data: &[u8]) {
    body.push(id);
    let mut n = data.len();
    while n >= 128 {
        body.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    body.push(n as u8);
    body.extend_from_slice(data);
}
