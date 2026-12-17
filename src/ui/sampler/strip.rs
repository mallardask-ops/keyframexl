//! The editor's top deck: what the preset holds, the knobs that shape the
//! whole instrument (every zone moves together and keeps its own offset
//! from the others), and how loudness follows velocity.

use super::{App, P, db, kit, secs, smp_well};
use crate::i18n::{Strings, fill};
use crate::theme as t;
use eframe::egui::{self, Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use keyframexl::automation::SamplerParam;
use keyframexl::sampler::{FilterKind, FilterRouting, ModSource, ModTarget, SamplePreset, Zone};

/// A lowpass this high is no filter at all.
const OPEN: f64 = 20_000.0;
/// Points the velocity curve is drawn with, from velocity 1 to 127.
const CURVE_POINTS: usize = 32;

fn mean(preset: &SamplePreset, f: impl Fn(&Zone) -> f64) -> f64 {
    preset.zones.iter().map(f).sum::<f64>() / preset.zones.len().max(1) as f64
}

/// How loud zone `z` plays at velocity `v` (1..=127), before its own gain:
/// velocity tracking times the matrix's Velocity → Gain rows, as the
/// engine plays it.
pub(super) fn velocity_gain(z: &Zone, v: u8) -> f64 {
    let x = v as f64 / 127.0;
    let matrix: f64 = z
        .params
        .matrix
        .iter()
        .filter(|s| s.source == ModSource::Velocity && s.target == ModTarget::Gain)
        .map(|s| x * s.amount * ModTarget::Gain.full_scale())
        .sum();
    let tracking = (1.0 - z.velocity_tracking) + z.velocity_tracking * x;
    tracking * (1.0 + matrix).clamp(0.0, 2.0)
}

/// Hard notes (127) against soft ones (1), in dB, over every zone.
pub(super) fn velocity_range_db(preset: &SamplePreset) -> f64 {
    let at = |v: u8| mean(preset, |z| velocity_gain(z, v)).max(1e-6);
    20.0 * (at(127) / at(1)).log10()
}

/// The filter slot Tone moves in a zone: its first lowpass, else a free
/// slot (the second only in serial routing, where it follows the first).
/// `None` leaves the zone alone: both slots hold other filters.
pub(super) fn tone_slot(z: &Zone) -> Option<usize> {
    let p = &z.params;
    let usable = |i: usize| i == 0 || p.routing == FilterRouting::Serial;
    let find = |kind: FilterKind| (0..2).find(|&i| usable(i) && p.filters[i].kind == kind);
    find(FilterKind::Lowpass).or_else(|| find(FilterKind::Off))
}

/// A zone's Tone: the cutoff of its lowpass, [`OPEN`] without one.
pub(super) fn tone_of(z: &Zone) -> f64 {
    tone_slot(z)
        .map(|i| &z.params.filters[i])
        .filter(|f| f.kind == FilterKind::Lowpass)
        .map_or(OPEN, |f| f.cutoff)
}

/// The zones' Tone on average (a geometric mean, as the ear hears pitch);
/// `None` when no zone has a slot for it.
pub(super) fn mean_tone(preset: &SamplePreset) -> Option<f64> {
    let logs: Vec<f64> = preset
        .zones
        .iter()
        .filter(|z| tone_slot(z).is_some())
        .map(|z| tone_of(z).ln())
        .collect();
    (!logs.is_empty()).then(|| (logs.iter().sum::<f64>() / logs.len() as f64).exp())
}

/// Darken (`ratio` < 1) or brighten a zone. A free slot becomes a lowpass;
/// a plain lowpass opened all the way turns off again.
pub(super) fn scale_tone(z: &mut Zone, ratio: f64) {
    let Some(i) = tone_slot(z) else {
        return;
    };
    let f = &mut z.params.filters[i];
    let lowpass = f.kind == FilterKind::Lowpass;
    let from = if lowpass { f.cutoff } else { OPEN };
    let to = (from * ratio).clamp(20.0, OPEN);
    let resonant = lowpass && f.emphasis > 0.0;
    if to >= OPEN - 1.0 && !resonant {
        if lowpass {
            f.kind = FilterKind::Off;
            f.cutoff = OPEN;
        }
        return;
    }
    if !lowpass {
        f.kind = FilterKind::Lowpass;
        f.emphasis = 0.0;
    }
    f.cutoff = to;
}

/// A zone setting the Instrument knobs move by the same amount everywhere.
#[derive(Clone, Copy)]
pub(super) enum Shift {
    Velocity,
    Attack,
    Release,
}

impl Shift {
    fn get(self, z: &Zone) -> f64 {
        match self {
            Self::Velocity => z.velocity_tracking,
            Self::Attack => z.adsr.attack,
            Self::Release => z.adsr.release,
        }
    }

    /// Move zone `z` by `d`, within the setting's range.
    pub(super) fn apply(self, z: &mut Zone, d: f64) {
        match self {
            Self::Velocity => z.velocity_tracking = (z.velocity_tracking + d).clamp(0.0, 1.0),
            Self::Attack => z.adsr.attack = (z.adsr.attack + d).clamp(0.0, 10.0),
            Self::Release => z.adsr.release = (z.adsr.release + d).clamp(0.0, 20.0),
        }
    }
}

/// "43 zones · C1–C7 · 3 velocity layers".
fn summary(tr: &Strings, preset: &SamplePreset) -> String {
    let note = super::super::roll::note_name;
    let lo = preset.zones.iter().map(|z| z.low).min().unwrap_or(0);
    let hi = preset.zones.iter().map(|z| z.high).max().unwrap_or(127);
    let mut layers: Vec<(u8, u8)> = preset
        .zones
        .iter()
        .map(|z| (z.low_velocity, z.high_velocity))
        .collect();
    layers.sort_unstable();
    layers.dedup();
    let mut parts = vec![
        tr.smp_zones_count.fmt(tr.lang, preset.zones.len()),
        format!("{}–{}", note(lo), note(hi)),
    ];
    if layers.len() > 1 {
        parts.push(tr.smp_vel_layers.fmt(tr.lang, layers.len()));
    }
    parts.join(" · ")
}

fn velocity_readout(tr: &Strings, preset: &SamplePreset) -> String {
    let range = velocity_range_db(preset);
    if range.abs() < 0.5 {
        tr.smp_vel_flat.into()
    } else if range < 0.0 {
        tr.smp_vel_inverted.into()
    } else {
        fill(tr.smp_vel_range, &[("db", &format!("{range:.0}"))])
    }
}

impl App {
    /// The top deck: preset summary and audition, then the Instrument knobs
    /// and the velocity curve.
    pub(super) fn sampler_deck(&mut self, ui: &mut Ui, id: u64, preset: &SamplePreset, root: u8) {
        let tr = self.tr();
        super::smp_bay(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                let (mark, _) = ui.allocate_exact_size(vec2(26.0, 22.0), Sense::hover());
                super::paint_sampler_mark(ui.painter(), mark);
                ui.label(
                    egui::RichText::new("DWP")
                        .font(t::semibold(15.0))
                        .color(t::text()),
                );
                ui.label(
                    egui::RichText::new(summary(tr, preset))
                        .font(t::mono(12.0))
                        .color(t::SMP_SAND),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.audition_button(ui, id, root);
                    velocity_graph(ui, tr, preset);
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let font = t::mono(12.0);
                let w = kit::text_width(ui.painter(), &tr.smp_strip_tag.to_uppercase(), font) * 1.2;
                let (tag, _) = ui.allocate_exact_size(vec2(w + 6.0, 40.0), Sense::hover());
                kit::caps(
                    ui.painter(),
                    tag.left_center(),
                    Align2::LEFT_CENTER,
                    tr.smp_strip_tag,
                    12.0,
                    t::SMP_SAND,
                );
                self.instrument_knobs(ui, id, preset);
            });
        });
    }

    /// Hold to play the active zone's root key.
    fn audition_button(&mut self, ui: &mut Ui, id: u64, root: u8) {
        let tr = self.tr();
        let aud_id = ui.id().with(("smp-aud-btn", id));
        let (btn_rect, btn_resp) =
            ui.allocate_exact_size(vec2(88.0, 24.0), Sense::click_and_drag());
        let held_now = btn_resp.is_pointer_button_down_on();
        let was_held: bool = ui.data(|d| d.get_temp(aud_id)).unwrap_or(false);
        if held_now {
            self.hold_note(id, root, 104);
        } else if was_held {
            self.release_note();
        }
        ui.data_mut(|d| d.insert_temp(aud_id, held_now));
        let p = ui.painter();
        p.rect_filled(
            btn_rect,
            5.0,
            if held_now {
                t::SMP_GOLD
            } else if btn_resp.hovered() {
                t::SMP_DECK_HI
            } else {
                t::SMP_WELL
            },
        );
        p.rect_stroke(
            btn_rect,
            5.0,
            Stroke::new(1.0_f32, if held_now { t::SMP_GOLD } else { t::SMP_LINE }),
            egui::StrokeKind::Inside,
        );
        p.text(
            btn_rect.center(),
            Align2::CENTER_CENTER,
            format!("▶ {}", super::super::roll::note_name(root)),
            t::mono(12.0),
            if held_now { t::edge() } else { t::SMP_GOLD },
        );
        kit::tip(btn_resp, tr.smp_audition_tip);
    }

    /// A knob that moves every zone: no automation (it has no single value
    /// to automate). A gesture start is one undo step.
    fn macro_knob(&mut self, ui: &mut Ui, spec: &P, color: Color32, value: f64) -> Option<f64> {
        let mut v = value;
        let (_, started, changed) = kit::knob(
            ui,
            &kit::Knob {
                label: spec.label,
                color,
                min: spec.min,
                max: spec.max,
                default: spec.default,
                log: spec.log,
                fmt: spec.fmt,
                hint: spec.hint,
            },
            &mut v,
        );
        if started {
            self.checkpoint();
        }
        changed.then_some(v.clamp(spec.min, spec.max))
    }

    /// Volume, Velocity, Attack, Release, Tone and Transpose for the whole
    /// preset.
    fn instrument_knobs(&mut self, ui: &mut Ui, id: u64, preset: &SamplePreset) {
        let tr = self.tr();
        let pr = &preset.program;

        let volume = P {
            label: tr.smp_k_volume,
            min: -60.0,
            max: 12.0,
            default: 0.0,
            fmt: &db,
            hint: tr.smp_k_volume_hint,
            log: false,
        };
        let tgt = self.sampler_target(id, SamplerParam::ProgVolume);
        if let Some(v) = self.pknob(ui, &volume, t::SMP_GOLD, pr.volume_db, tgt) {
            self.edit_preset(id, false, |p| p.program.volume_db = v);
        }

        let pct = |v: f64| format!("{:.0}%", v * 100.0);
        let shifts = [
            (
                Shift::Velocity,
                P {
                    label: tr.smp_k_velocity,
                    min: 0.0,
                    max: 1.0,
                    default: 1.0,
                    fmt: &pct,
                    hint: tr.smp_k_velocity_hint,
                    log: false,
                },
                t::SMP_GOLD,
            ),
            (
                Shift::Attack,
                P {
                    label: tr.smp_k_attack,
                    min: 0.0,
                    max: 10.0,
                    default: 0.005,
                    fmt: &secs,
                    hint: tr.smp_k_all_attack_hint,
                    log: true,
                },
                t::SMP_LOOP,
            ),
            (
                Shift::Release,
                P {
                    label: tr.smp_k_release,
                    min: 0.0,
                    max: 20.0,
                    default: 0.015,
                    fmt: &secs,
                    hint: tr.smp_k_all_release_hint,
                    log: true,
                },
                t::SMP_LOOP,
            ),
        ];
        for (shift, spec, color) in &shifts {
            let shown = mean(preset, |z| shift.get(z));
            if let Some(v) = self.macro_knob(ui, spec, *color, shown) {
                let (shift, d) = (*shift, v - shown);
                self.edit_preset(id, false, |p| {
                    for z in &mut p.zones {
                        shift.apply(z, d);
                    }
                });
            }
        }

        if let Some(shown) = mean_tone(preset) {
            let open = tr.smp_tone_open;
            let fmt_tone = move |v: f64| {
                if v >= OPEN - 1.0 {
                    open.into()
                } else if v >= 1000.0 {
                    format!("{:.1} kHz", v / 1000.0)
                } else {
                    format!("{v:.0} Hz")
                }
            };
            let tone = P {
                label: tr.smp_k_tone,
                min: 20.0,
                max: OPEN,
                default: OPEN,
                fmt: &fmt_tone,
                hint: tr.smp_k_tone_hint,
                log: true,
            };
            if let Some(v) = self.macro_knob(ui, &tone, t::SMP_FILTER2, shown) {
                let ratio = v.max(20.0) / shown.max(20.0);
                self.edit_preset(id, false, |p| {
                    for z in &mut p.zones {
                        scale_tone(z, ratio);
                    }
                });
            }
        }

        let transpose = P {
            label: tr.smp_k_trans,
            min: -48.0,
            max: 48.0,
            default: 0.0,
            fmt: &|v| format!("{:+.0} st", v.round()),
            hint: tr.smp_k_trans_hint,
            log: false,
        };
        let tgt = self.sampler_target(id, SamplerParam::ProgTranspose);
        if let Some(v) = self.pknob(ui, &transpose, t::SMP_START, pr.transpose as f64, tgt) {
            self.edit_preset(id, false, |p| p.program.transpose = v.round() as i8);
        }
    }
}

/// Loudness by velocity over every zone: the band is their spread, the
/// line their average; label and readout beside it, as on a knob.
fn velocity_graph(ui: &mut Ui, tr: &Strings, preset: &SamplePreset) {
    let graph_w = 120.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(graph_w + 8.0 + 84.0, 40.0), Sense::hover());
    kit::tip(resp, tr.smp_vel_graph_tip);
    let p = ui.painter();
    let well = smp_well(
        p,
        Rect::from_min_size(rect.min, vec2(graph_w, rect.height())),
        5.0,
    )
    .shrink2(vec2(5.0, 5.0));
    let xs: Vec<u8> = (0..CURVE_POINTS)
        .map(|i| (1.0 + 126.0 * i as f64 / (CURVE_POINTS - 1) as f64).round() as u8)
        .collect();
    let curves: Vec<Vec<f64>> = preset
        .zones
        .iter()
        .map(|z| xs.iter().map(|&v| velocity_gain(z, v)).collect())
        .collect();
    let top = curves
        .iter()
        .flatten()
        .fold(0.0f64, |m, &g| m.max(g))
        .max(1e-6);
    let at = |i: usize, g: f64| {
        pos2(
            well.left() + well.width() * i as f32 / (CURVE_POINTS - 1) as f32,
            well.bottom() - well.height() * (g / top) as f32,
        )
    };
    let n = curves.len().max(1) as f64;
    let lo: Vec<f64> = (0..CURVE_POINTS)
        .map(|i| curves.iter().map(|c| c[i]).fold(f64::INFINITY, f64::min))
        .collect();
    let hi: Vec<f64> = (0..CURVE_POINTS)
        .map(|i| curves.iter().map(|c| c[i]).fold(0.0, f64::max))
        .collect();
    if curves.len() > 1 {
        let band = t::SMP_GOLD.gamma_multiply(0.22);
        let edge =
            |g: &[f64]| -> Vec<Pos2> { g.iter().enumerate().map(|(i, &v)| at(i, v)).collect() };
        let (top_edge, low_edge) = (edge(&hi), edge(&lo));
        for (h, l) in top_edge.windows(2).zip(low_edge.windows(2)) {
            p.add(Shape::convex_polygon(
                vec![h[0], h[1], l[1], l[0]],
                band,
                Stroke::NONE,
            ));
        }
    }
    let line: Vec<_> = (0..CURVE_POINTS)
        .map(|i| at(i, curves.iter().map(|c| c[i]).sum::<f64>() / n))
        .collect();
    p.add(Shape::line(line, Stroke::new(1.5_f32, t::SMP_GOLD)));

    let tx = rect.left() + graph_w + 10.0;
    kit::caps(
        p,
        pos2(tx, rect.center().y - 2.0),
        Align2::LEFT_BOTTOM,
        tr.smp_k_velocity,
        12.0,
        t::muted(),
    );
    p.text(
        pos2(tx, rect.center().y + 1.0),
        Align2::LEFT_TOP,
        velocity_readout(tr, preset),
        t::mono(13.0),
        t::text(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyframexl::sampler::ModSlot;

    fn zone() -> Zone {
        serde_json::from_value(serde_json::json!({
            "name": "z", "root": 60, "low": 0, "high": 127,
            "low_velocity": 0, "high_velocity": 127, "sample_rate": 48000,
            "frames": [[0.25, -0.5], [0.0, 1.0]], "offset": 0, "end": 2,
            "loop_mode": "none", "loop_start": 0, "loop_end": 2,
            "adsr": keyframexl::sampler::Adsr::default(), "gain": 1.0, "pan": 0.0,
            "tune_cents": 0.0, "velocity_tracking": 1.0
        }))
        .expect("a zone")
    }

    fn preset(zones: Vec<Zone>) -> SamplePreset {
        SamplePreset {
            name: String::new(),
            program: keyframexl::sampler::Program::default(),
            zones,
            original_dwp: std::sync::Arc::new(Vec::new()),
            report: String::new(),
        }
    }

    #[test]
    fn velocity_curve_follows_tracking_and_the_matrix() {
        let mut z = zone();
        assert!((velocity_gain(&z, 127) - 1.0).abs() < 1e-9);
        assert!(velocity_gain(&z, 1) < 0.01);
        z.velocity_tracking = 0.0;
        assert_eq!(velocity_gain(&z, 1), velocity_gain(&z, 127));
        assert!(
            velocity_range_db(&preset(vec![z.clone()])).abs() < 0.5,
            "flat"
        );
        // An inverted Velocity → Gain row (saved before the import fix).
        z.params.matrix[0] = ModSlot {
            source: ModSource::Velocity,
            target: ModTarget::Gain,
            amount: -1.0,
        };
        assert!(velocity_gain(&z, 127) < 1e-9, "hard notes silent");
        assert!(velocity_range_db(&preset(vec![z])) < 0.0, "inverted");
        assert!(velocity_range_db(&preset(vec![zone()])) > 40.0);
    }

    #[test]
    fn tone_darkens_through_a_free_slot_and_opens_back_to_off() {
        let mut z = zone();
        assert_eq!(tone_slot(&z), Some(0));
        assert_eq!(tone_of(&z), OPEN);
        scale_tone(&mut z, 0.25);
        assert_eq!(z.params.filters[0].kind, FilterKind::Lowpass);
        assert!((z.params.filters[0].cutoff - 5000.0).abs() < 1e-6);
        scale_tone(&mut z, 4.0);
        assert_eq!(z.params.filters[0].kind, FilterKind::Off, "open again");

        // A highpass in slot 1: Tone uses slot 2 in serial routing only.
        let mut hp = zone();
        hp.params.filters[0].kind = FilterKind::Highpass;
        assert_eq!(tone_slot(&hp), Some(1));
        hp.params.routing = FilterRouting::Parallel;
        assert_eq!(tone_slot(&hp), None);
        scale_tone(&mut hp, 0.5);
        assert_eq!(hp.params.filters[1].kind, FilterKind::Off, "left alone");
        assert_eq!(mean_tone(&preset(vec![hp])), None);
    }

    #[test]
    fn shifts_keep_each_zone_offset_within_range() {
        let mut a = zone();
        let mut b = zone();
        a.velocity_tracking = 0.2;
        b.velocity_tracking = 0.6;
        for z in [&mut a, &mut b] {
            Shift::Velocity.apply(z, 0.3);
        }
        assert!((a.velocity_tracking - 0.5).abs() < 1e-9);
        assert!((b.velocity_tracking - 0.9).abs() < 1e-9);
        Shift::Velocity.apply(&mut b, 0.5);
        assert_eq!(b.velocity_tracking, 1.0, "clamped");
        Shift::Release.apply(&mut a, -1.0);
        assert_eq!(a.adsr.release, 0.0);
    }

    #[test]
    fn summary_counts_velocity_layers() {
        let tr = &crate::i18n::EN;
        let mut soft = zone();
        soft.high_velocity = 63;
        let mut hard = zone();
        hard.low_velocity = 64;
        let s = summary(tr, &preset(vec![soft, hard]));
        assert!(
            s.contains("2 zones") && s.contains("2 velocity layers"),
            "{s}"
        );
        assert!(!summary(tr, &preset(vec![zone()])).contains("layer"));
    }
}
