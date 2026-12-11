use super::parse::{le16, le32};
use super::samples::AudioSlice;

/// A playlist record of a pattern or audio clip.
pub(super) struct Item {
    pub(super) position: u32,
    pub(super) index: u16,
    pub(super) length: u32,
    pub(super) track: u32,
    pub(super) muted: bool,
    /// Pattern clips: ticks into the pattern (-1 = none).
    pub(super) start_offset: i32,
    /// Automation clips: the same field as a float, in beats. Audio clips:
    /// milliseconds into the sample (FL 21-25.1).
    pub(super) start_beats: f32,
    /// Audio clips: where the sample window ends (as `start_beats`/`start_offset`).
    pub(super) end_raw: u32,
    /// Audio clip fades in ms (records of 60 bytes and more).
    pub(super) fade_in_ms: f32,
    pub(super) fade_out_ms: f32,
    /// 88-byte records (FL 25.2+): the sample window as playlist ticks.
    pub(super) window_ticks: bool,
}

impl Item {
    fn window_secs(&self, raw: u32, seconds_per_tick: f64) -> f64 {
        let s = if self.window_ticks {
            raw as i32 as f64 * seconds_per_tick
        } else {
            let ms = f32::from_bits(raw);
            if ms.is_finite() {
                ms as f64 / 1000.0
            } else {
                0.0
            }
        };
        s.max(0.0)
    }

    /// An audio clip's start in its sample, in seconds.
    pub(super) fn audio_start(&self, seconds_per_tick: f64) -> f64 {
        self.window_secs(self.start_offset as u32, seconds_per_tick)
    }

    /// The part of its sample an audio clip plays.
    pub(super) fn audio_slice(&self, seconds_per_tick: f64) -> AudioSlice {
        let start = self.audio_start(seconds_per_tick);
        let end = self.window_secs(self.end_raw, seconds_per_tick);
        let ms = |v: f32| {
            if v.is_finite() {
                (v as f64 / 1000.0).max(0.0)
            } else {
                0.0
            }
        };
        let (fade_in, fade_out) = (ms(self.fade_in_ms), ms(self.fade_out_ms));
        AudioSlice {
            start,
            end: (fade_out > 0.0 && end > start).then_some(end),
            fade_in,
            fade_out,
        }
    }
}

/// Playlist record size: from the layout event when the file has one (FL
/// 2025+), else the first size whose records all carry FL's pattern base:
/// 88 (FL 25.2+), 80 (FL 24.2-25.1), 60 (FL 20.99-24.1), 32 (FL 12.3-20).
pub(super) fn playlist_items(d: &[u8], layout: Option<u32>) -> Vec<Item> {
    let fits = |s: usize| {
        s > 0 && d.len().is_multiple_of(s) && d.chunks_exact(s).all(|it| le16(it, 4) == 20480)
    };
    let declared = layout.map(|l| match l {
        l if l & 0x2 == 0 => 60,
        l if l & 0x8 == 0 => 80,
        _ => 88,
    });
    let Some(size) = declared
        .filter(|s| fits(*s))
        .or_else(|| [88usize, 80, 60, 32].into_iter().find(|s| fits(*s)))
    else {
        return vec![];
    };
    d.chunks_exact(size)
        .map(|it| Item {
            position: le32(it, 0),
            index: le16(it, 6),
            length: le32(it, 8),
            track: 499u32.saturating_sub(le16(it, 12) as u32),
            // 0x2000 is FL's mute (performance-mode clips carry it); 0x1000
            // rides along with it on some clips and is something else.
            muted: le16(it, 18) & 0x2000 != 0,
            start_offset: le32(it, 24) as i32,
            start_beats: f32::from_bits(le32(it, 24)),
            end_raw: le32(it, 28),
            fade_in_ms: if size >= 60 {
                f32::from_bits(le32(it, 36))
            } else {
                0.0
            },
            fade_out_ms: if size >= 60 {
                f32::from_bits(le32(it, 44))
            } else {
                0.0
            },
            window_ticks: size == 88,
        })
        .collect()
}
