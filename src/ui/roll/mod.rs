//! Piano roll (FL canon): keyboard, ruler with playhead, note grid, event lane.
//!
//! Draw tool: pressing on an empty cell places a note of the last used length
//! and the drag moves it; drag a note to move it (the whole selection when it
//! is selected), its edges to resize; Shift+drag duplicates; Ctrl+drag selects
//! with a box; right-click (and right-drag) erases. Alt skips snap. Wheel
//! scrolls pitch, Shift+wheel scrolls time, Ctrl+wheel zooms time at the
//! pointer, Alt+wheel changes the row height. The pattern grows when notes
//! go past its end.

mod body;
mod dialogs;
mod header;
mod input;
mod keyboard;
mod lanes;
mod ops;
mod render;

use super::kit;
use crate::theme as t;
use eframe::egui::{self, Pos2, Rect, pos2};
use keyframexl::sequence::{BAR, Glide, MAX_BARS, Note, STEP, Tick, steps};

const KEYS_W: f32 = 48.0;
const RULER_H: f32 = 24.0;
const LANE_H: f32 = 88.0;
/// The shortest open event lane, and the splitter above it.
const LANE_MIN: f32 = 36.0;
const SPLIT_H: f32 = 10.0;
/// Full pitch range of the roll, C1..C7. The window shows a scrolled slice of it.
const LOWEST: u8 = 24;
const HIGHEST: u8 = 96;
pub const ROW_MIN: f32 = 8.0;
pub const ROW_MAX: f32 = 30.0;
/// Pixels per step, zoom range.
const CELL_MIN: f32 = 4.0;
const CELL_MAX: f32 = 160.0;
const EDGE_GRAB: f32 = 7.0;

/// Number of note colour groups (FL: note colour). The colour is data on the note.
const NOTE_COLOR_COUNT: usize = 16;

/// Text written to the OS clipboard whenever notes are copied or cut: on this
/// host a non-empty text clipboard is what makes the next Ctrl+V reach egui
/// as a Paste event at all (an empty or image clipboard is swallowed whole).
pub(crate) const NOTE_CLIP_MARKER: &str = "keyframexl-notes";

/// Top, fill and edge of a note in colour group `c`.
pub(crate) fn note_colors(c: u8) -> (egui::Color32, egui::Color32, egui::Color32) {
    let base = match c as usize % NOTE_COLOR_COUNT {
        0 => return (t::brand_top(), t::brand_fill(), t::brand_edge()),
        1 => t::enc_blue(),
        2 => t::enc_green(),
        3 => t::wait(),
        4 => t::enc_orange(),
        5 => t::enc_white(),
        6 => t::HUE_PINK,
        7 => t::HUE_PURPLE,
        8 => t::HUE_CYAN,
        9 => t::HUE_LIME,
        10 => t::HUE_GOLD,
        11 => t::HUE_BROWN,
        12 => t::HUE_ROSE,
        13 => t::HUE_TEAL,
        14 => t::HUE_INDIGO,
        _ => t::HUE_GREY,
    };
    (
        base,
        kit::mix(base, egui::Color32::BLACK, 0.12),
        kit::mix(base, egui::Color32::BLACK, 0.6),
    )
}

pub fn note_name(pitch: u8) -> String {
    const N: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!("{}{}", N[(pitch % 12) as usize], pitch as i16 / 12 - 1)
}

/// FL-style position: bar.beat.step (1-based), with leftover ticks.
pub fn bar_pos(t: Tick) -> String {
    let step = t / STEP;
    let rest = t % STEP;
    let base = format!("{}.{}.{}", step / 16 + 1, step % 16 / 4 + 1, step % 4 + 1);
    if rest == 0 {
        base
    } else {
        format!("{base} +{rest}")
    }
}

pub(super) fn is_black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

/// Scroll and zoom of one piano roll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RollView {
    /// Highest visible pitch (fractional while scrolling).
    pub top: f32,
    /// Row height in pixels.
    pub row: f32,
    /// First visible tick.
    pub x0: f32,
    /// Pixels per step; 0 = fit the pattern on first draw.
    pub cell: f32,
}

/// What the event lane under the grid shows and edits (FL: Target control).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) enum LaneTarget {
    #[default]
    Velocity,
    Pan,
    Release,
    Fine,
    ModX,
    ModY,
    /// Vocal notes' drawn pitch curves (not a note value: `Pattern::pitch`).
    Pitch,
}

impl LaneTarget {
    pub const ALL: [LaneTarget; 7] = [
        Self::Velocity,
        Self::Pan,
        Self::Release,
        Self::Fine,
        Self::ModX,
        Self::ModY,
        Self::Pitch,
    ];
    /// Centred targets draw stems from the middle.
    pub(super) fn centred(self) -> bool {
        matches!(self, Self::Pan | Self::Fine)
    }
    /// Value as 0..1.
    pub fn get(self, n: &Note) -> f32 {
        match self {
            Self::Velocity => n.velocity as f32 / 127.0,
            Self::Pan => (n.pan + 1.0) / 2.0,
            Self::Release => n.release,
            Self::Fine => (n.fine + 100.0) / 200.0,
            Self::ModX => n.mod_x,
            Self::ModY => n.mod_y,
            Self::Pitch => 0.5,
        }
    }
    pub fn set(self, n: &mut Note, v: f32) {
        let v = v.clamp(0.0, 1.0);
        match self {
            Self::Velocity => n.velocity = ((v * 127.0).round() as u8).max(1),
            Self::Pan => n.pan = v * 2.0 - 1.0,
            Self::Release => n.release = v,
            Self::Fine => n.fine = v * 200.0 - 100.0,
            Self::ModX => n.mod_x = v,
            Self::ModY => n.mod_y = v,
            Self::Pitch => {}
        }
    }
    pub(super) fn default_value(self) -> f32 {
        match self {
            Self::Velocity => 100.0 / 127.0,
            _ => 0.5,
        }
    }
    pub(super) fn text(self, n: &Note) -> String {
        match self {
            Self::Velocity => format!("{}", n.velocity),
            Self::Pan if n.pan.abs() < 0.01 => "C".into(),
            Self::Pan => format!(
                "{}{:.0}",
                if n.pan < 0.0 { "L" } else { "R" },
                n.pan.abs() * 100.0
            ),
            Self::Release => format!("{:.0}%", n.release * 100.0),
            Self::Fine => format!("{:+.0} ct", n.fine),
            Self::ModX => format!("{:.0}%", n.mod_x * 100.0),
            Self::ModY => format!("{:.0}%", n.mod_y * 100.0),
            Self::Pitch => String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum MoveMode {
    Move,
    ResizeRight,
    ResizeLeft,
}

/// Open double-click Note Properties dialog (FL: Note properties).
#[derive(Clone, Copy, Debug)]
pub(crate) struct NotePropsDialog {
    pub pattern: u64,
    pub note_id: u64,
    pub orig: Note,
}

/// A pointer gesture in the grid, from press to release.
#[derive(Clone, Debug)]
pub(crate) enum Gesture {
    /// Move / resize notes; `orig` holds them as they were at the press.
    Edit {
        mode: MoveMode,
        anchor: u64,
        at: Tick,
        pitch: u8,
        orig: Vec<Note>,
        duplicate: bool,
    },
    /// Time-stretch selected notes proportionally along the timeline.
    Stretch {
        origin: Tick,
        orig_span: Tick,
        orig: Vec<Note>,
    },
    /// Box selection (Ctrl+drag or Select tool), anchored in musical coordinates
    /// so scrolling while selecting never loses off-screen notes.
    Select {
        from_tick: Tick,
        from_pitch: f32,
        add: bool,
        base: Vec<u64>,
        base_slides: Vec<usize>,
    },
    /// Right button held: erase what the pointer touches.
    Erase,
    /// Slide tool: drag stretches a new slide.
    Slide { at: Tick, pitch: u8 },
    /// Move or resize an existing slide (Draw or Slide tool on a slide).
    SlideEdit {
        index: usize,
        mode: MoveMode,
        at: Tick,
        pitch: u8,
        orig: Glide,
    },
    /// Paint (Brush) tool: paints notes along the pointer in any direction.
    Paint {
        len: Tick,
        anchor: Tick,
        last_step: i64,
        last_pitch: u8,
        lock_pitch: bool,
    },
    /// Mute tool: notes the pointer touches become `to`.
    Mute { to: bool },
    /// Slice tool: a cut line from the press point.
    Slice { from: Pos2 },
    /// Zoom tool: a span to zoom to.
    Zoom { from: Pos2 },
}

/// Grid geometry, shared by painting, hit-testing and tests.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Geom {
    pub grid: Rect,
    /// Pixels per step.
    pub cell: f32,
    pub row: f32,
    pub lane: Rect,
    /// Highest and lowest visible pitch.
    pub top: u8,
    pub bottom: u8,
    /// Pattern length in ticks.
    pub len: Tick,
    /// First visible tick.
    pub x0: Tick,
}
impl Geom {
    pub fn x(&self, t: Tick) -> f32 {
        self.grid.left() + steps(t - self.x0) as f32 * self.cell
    }
    pub fn y(&self, pitch: u8) -> f32 {
        self.grid.top() + (self.top as f32 - pitch as f32) * self.row
    }
    /// Screen y for a continuous pitch coordinate (where `pitch` occupies `[pitch, pitch+1]`).
    pub fn y_f32(&self, pitch_f: f32) -> f32 {
        self.grid.top() + (self.top as f32 + 1.0 - pitch_f) * self.row
    }
    /// Continuous pitch coordinate under screen y.
    pub fn pitch_f32(&self, y: f32) -> f32 {
        (self.top as f32 + 1.0 - (y - self.grid.top()) / self.row)
            .clamp(LOWEST as f32, HIGHEST as f32 + 1.0)
    }
    /// Unsnapped tick under screen x, clamped to valid song ticks.
    pub fn tick_f(&self, x: f32) -> Tick {
        (self.x0 + ((x - self.grid.left()) / self.cell * STEP as f32).round() as Tick)
            .clamp(0, MAX_BARS * BAR)
    }
    /// A point at `step` (fractional) and the middle of `pitch`'s row.
    #[allow(dead_code)]
    pub fn point(&self, step: f32, pitch: u8) -> Pos2 {
        pos2(
            self.x((step * STEP as f32) as Tick),
            self.y(pitch) + self.row / 2.0,
        )
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn visible(&self, pitch: u8) -> bool {
        (self.bottom..=self.top).contains(&pitch)
    }
    /// Last tick on screen.
    pub fn end(&self) -> Tick {
        self.x0 + (self.grid.width() / self.cell * STEP as f32) as Tick
    }
    pub fn note_rect(&self, start: Tick, len: Tick, pitch: u8) -> Rect {
        let (a, b) = (self.x(start), self.x(start + len));
        Rect::from_min_max(
            pos2(a + 1.0, self.y(pitch) + 1.0),
            pos2((b - 1.0).max(a + 3.0), self.y(pitch) + self.row - 1.0),
        )
    }
    /// Tick and pitch under a point inside the grid (tick not snapped).
    pub fn locate(&self, p: Pos2) -> Option<(Tick, u8)> {
        if !self.grid.contains(p) || p.x >= self.grid.right() || p.y >= self.grid.bottom() {
            return None;
        }
        Some(self.locate_clamped(p))
    }
    /// Tick and pitch for any point, clamped to the grid (drags may leave it).
    pub fn locate_clamped(&self, p: Pos2) -> (Tick, u8) {
        let t = self.x0 + ((p.x - self.grid.left()) / self.cell * STEP as f32).floor() as Tick;
        let row = ((p.y - self.grid.top()) / self.row)
            .floor()
            .clamp(0.0, (self.top - self.bottom) as f32) as u8;
        (t.clamp(0, MAX_BARS * BAR - 1), self.top - row)
    }
}

/// Snap down to the grid (FL "cell": the grid cell under the pointer).
pub(crate) fn snap_floor(t: Tick, grid: Tick, alt: bool) -> Tick {
    if alt || grid <= 1 {
        t
    } else {
        t.div_euclid(grid) * grid
    }
}

/// Snap to the nearest grid line (moves and resize edges).
/// Song tick `t` as a tick of pattern `pid`, through the first unmuted clip
/// of it that plays at `t` (offset cut, repeats past the pattern's end).
pub(crate) fn song_to_pattern_tick(
    song: &keyframexl::sequence::Song,
    pid: u64,
    t: Tick,
) -> Option<Tick> {
    let plen = song.pattern(pid)?.length.max(1);
    song.clips
        .iter()
        .filter(|c| {
            c.pattern == pid
                && !c.muted
                && !song.track_muted(c.track)
                && t >= c.start
                && t < c.start + song.clip_len(c)
        })
        .map(|c| (t - c.start + c.offset).rem_euclid(plen))
        .next()
}

pub(crate) fn snap_round(t: Tick, grid: Tick, alt: bool) -> Tick {
    if alt || grid <= 1 {
        t
    } else {
        (t + grid / 2).div_euclid(grid) * grid
    }
}

/// Target of a move or resize of one note (the reference the gestures follow; tests).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn move_target(
    mode: MoveMode,
    start: Tick,
    len: Tick,
    pitch: u8,
    grab: Tick,
    at: Tick,
    at_pitch: u8,
    grid: Tick,
    alt: bool,
    pattern_len: Tick,
) -> (Tick, Tick, u8) {
    let min = if alt { 1 } else { grid.max(1) };
    match mode {
        MoveMode::Move => {
            let s = snap_round(at - grab, grid, alt).clamp(0, (pattern_len - len).max(0));
            (s, len, at_pitch)
        }
        MoveMode::ResizeRight => {
            let end = snap_round(at, grid, alt).max(start + min);
            (start, (end - start).min(pattern_len - start).max(1), pitch)
        }
        MoveMode::ResizeLeft => {
            let end = start + len;
            let s = snap_round(at, grid, alt).clamp(0, (end - min).max(0));
            (s, end - s, pitch)
        }
    }
}
