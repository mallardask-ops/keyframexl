/// One event: id and value (a number, or data for ids 192 and up).
#[derive(Debug, Clone, Copy)]
pub(super) enum Value<'a> {
    Num(u32),
    Data(&'a [u8]),
}

pub(super) fn events(bytes: &[u8]) -> Result<(u16, Vec<(u8, Value<'_>)>), String> {
    let (ppq, evs, _) = events_at(bytes)?;
    Ok((ppq, evs.into_iter().map(|(id, v, _)| (id, v)).collect()))
}

/// `events`, with each event's byte span in the file and the data chunk's
/// start (where the first event begins).
pub(super) fn events_at(
    bytes: &[u8],
) -> Result<(u16, Vec<(u8, Value<'_>, std::ops::Range<usize>)>, usize), String> {
    let le32 = |at: usize| -> Option<u32> {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if bytes.get(..4) != Some(b"FLhd") {
        return Err("Not an FL Studio project (no FLhd header)".into());
    }
    let head = le32(4).ok_or("Truncated FLP header")? as usize;
    let ppq = bytes
        .get(12..14)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or("Truncated FLP header")?;
    let mut p = 8 + head;
    if bytes.get(p..p + 4) != Some(b"FLdt") {
        return Err("FLP data chunk missing".into());
    }
    let end = (p + 8 + le32(p + 4).ok_or("Truncated FLP")? as usize).min(bytes.len());
    p += 8;
    let data_start = p;
    let mut out = Vec::new();
    while p < end {
        let at = p;
        let id = bytes[p];
        p += 1;
        let v = match id {
            0..=63 => {
                let v = *bytes.get(p).ok_or("Truncated FLP event")? as u32;
                p += 1;
                Value::Num(v)
            }
            64..=127 => {
                let b = bytes.get(p..p + 2).ok_or("Truncated FLP event")?;
                p += 2;
                Value::Num(u16::from_le_bytes([b[0], b[1]]) as u32)
            }
            128..=191 => {
                let v = le32(p).ok_or("Truncated FLP event")?;
                p += 4;
                Value::Num(v)
            }
            _ => {
                let (mut n, mut shift) = (0usize, 0);
                loop {
                    let b = *bytes.get(p).ok_or("Truncated FLP event")?;
                    p += 1;
                    n |= ((b & 0x7f) as usize) << shift;
                    shift += 7;
                    if b < 0x80 || shift > 28 {
                        break;
                    }
                }
                let d = bytes.get(p..p + n).ok_or("Truncated FLP event data")?;
                p += n;
                Value::Data(d)
            }
        };
        out.push((id, v, at..p));
    }
    Ok((ppq.max(1), out, data_start))
}

/// FL keeps names as UTF-16 (FL 11.5 and later) or 8-bit text, NUL-ended.
pub(super) fn text(d: &[u8]) -> String {
    let utf16 = d.len() >= 2
        && d.len().is_multiple_of(2)
        && d.iter().skip(1).step_by(2).filter(|b| **b == 0).count() * 2 >= d.len() / 2;
    let s = if utf16 {
        String::from_utf16_lossy(
            &d.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(d).into_owned()
    };
    s.trim_end_matches('\0').trim().to_string()
}

/// Windows COLORREF (0x00BBGGRR) → 0xRRGGBB.
pub(super) fn rgb(c: u32) -> u32 {
    ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff)
}

pub(super) fn le16(d: &[u8], at: usize) -> u16 {
    d.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}
pub(super) fn le32(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

// Event ids (FL Studio 2025; names as in PyFLP).
pub(super) const CH_ENABLED: u8 = 0;
pub(super) const METER_NUM: u8 = 17;
pub(super) const METER_DEN: u8 = 18;
pub(super) const CH_TYPE: u8 = 21;
pub(super) const CH_NEW: u8 = 64;
pub(super) const PAT_NEW: u8 = 65;
pub(super) const ARR_NEW: u8 = 99;
pub(super) const CH_COLOR: u8 = 128;
pub(super) const PAT_COLOR: u8 = 150;
pub(super) const TEMPO: u8 = 156;
pub(super) const PAT_NAME: u8 = 193;
pub(super) const SAMPLE_PATH: u8 = 196;
pub(super) const FL_VERSION: u8 = 199;
pub(super) const PLUGIN_INTERNAL: u8 = 201;
pub(super) const PLUGIN_NAME: u8 = 203;
pub(super) const PLUGIN_WRAPPER: u8 = 212;
pub(super) const PLUGIN_DATA: u8 = 213;
pub(super) const CH_INSERT: u8 = 104;
pub(super) const SLOT_INDEX: u8 = 98;
pub(super) const INSERT_NAME: u8 = 204;
/// Ends an insert's events; its name and colour come after, before the next
/// insert's flags.
pub(super) const INSERT_OUTPUT: u8 = 147;
pub(super) const INITIALIZED_CONTROLS: u8 = 216;
pub(super) const MIXER_PARAMS: u8 = 225;
pub(super) const INSERT_ROUTING: u8 = 235;
pub(super) const INSERT_FLAGS: u8 = 236;
pub(super) const CH_LEVELS: u8 = 219;
pub(super) const PAT_NOTES: u8 = 224;
pub(super) const PLAYLIST: u8 = 233;
pub(super) const TRACK_DATA: u8 = 238;
pub(super) const TRACK_NAME: u8 = 239;
/// Playlist record layout flags (FL 2025+): bit 0x2 clear = 60-byte
/// records, else bit 0x8 clear = 80, else 88.
pub(super) const PLAYLIST_LAYOUT: u8 = 169;
/// A channel's sample parameters: stretch pitch/multiplier/mode at 100..112.
pub(super) const CH_PARAMS: u8 = 215;
/// A pattern's automation events (recorded knob moves): 12-byte records.
pub(super) const PAT_EVENTS: u8 = 223;
/// An automation channel's points.
pub(super) const AUTO_POINTS: u8 = 234;
/// What an automation channel drives (FL: internal remote control).
pub(super) const AUTO_LINK: u8 = 227;
/// Events that start the mixer: plugins named after them are effects.
pub(super) const MIXER_START: [u8; 4] = [98, 147, 225, 236];

pub(super) fn mixer_address(packed: u16) -> Option<(usize, u32)> {
    // Older projects start at 0x2000. In the FL 25 layout starting at
    // 0x7000, 0x8000 is insert 64 and 0xe000 is the Current strip.
    let address = match packed {
        0x0000..=0x1fff => packed,
        0x2000..=0x3fff => packed - 0x2000,
        0x7000..=0x8fff => packed - 0x7000,
        _ => return None,
    };
    Some(((address >> 6) as usize, (address & 0x3f) as u32))
}
