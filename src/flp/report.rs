use super::channels::{ChannelKind, FlpChannel};
use super::mixer::FlpInsert;
use super::samples::AudioSlices;

/// What the import made and what it left behind.
#[derive(Debug, Default)]
pub struct FlpReport {
    pub fl_version: String,
    pub tempo: f64,
    pub channels: Vec<FlpChannel>,
    pub patterns: usize,
    pub notes: usize,
    /// FL slide notes that became glides, and slides with no note under them.
    pub slides: usize,
    pub slides_dropped: usize,
    pub clips: usize,
    pub audio_clips: usize,
    /// Audio clips placed (as one-note patterns of their sampler channel).
    pub audio_imported: usize,
    /// Sampler instrument → where its clips start in the sample and its
    /// pitch. The program applies it with `slice_preset` once the sample is
    /// loaded.
    pub audio_slices: Vec<(u64, AudioSlices)>,
    /// Audio clips whose stretch mode keeps time (a sampler cannot): their
    /// pitch is kept, their length follows the pitch.
    pub audio_stretched: usize,
    /// Audio clips with fades (each becomes its own slice).
    pub audio_faded: usize,
    pub automation_clips: usize,
    pub arrangements: usize,
    pub meter: (u32, u32),
    /// Notes of channels that did not become instruments (automation, layers).
    pub dropped_notes: usize,
    pub inserts: Vec<FlpInsert>,
    /// FL effects with no built-in counterpart, by name.
    pub skipped_effects: Vec<String>,
    /// FL effects that became built-ins with their settings carried over.
    pub converted_effects: usize,
    /// Pattern automation events whose control has no known scale here.
    pub pattern_events_skipped: usize,
    /// Points of the song tempo track made from FL's tempo automation.
    pub tempo_points: usize,
    /// Inserts whose own EQ became a built-in EQ slot.
    pub insert_eqs: usize,
    /// FL effects that became built-ins at our defaults (added switched off).
    pub stand_in_effects: usize,
    /// Their FL names.
    pub stand_in_names: Vec<String>,
    /// What did not carry over in converted effects.
    pub effect_notes: Vec<String>,
    /// Automation clips made (one per controlled target).
    pub automations: usize,
    /// Automation that could not be moved, with why.
    pub automation_notes: Vec<String>,
    /// FL generators played by a Tide stand-in (until FL Studio VSTi takes
    /// over), one line each.
    pub generator_stand_ins: Vec<String>,
}

impl FlpReport {
    /// Lines for the import report popup.
    pub fn lines(&self) -> Vec<String> {
        let mut v = vec![format!(
            "FL Studio {} · {:.3} BPM · {}/{} · {} channels · {} patterns · {} notes · {} playlist clips",
            self.fl_version,
            self.tempo,
            self.meter.0,
            self.meter.1,
            self.channels.len(),
            self.patterns,
            self.notes,
            self.clips
        )];
        if self.slides > 0 || self.slides_dropped > 0 {
            v.push(format!(
                "{} slide(s) became pitch glides{}",
                self.slides,
                if self.slides_dropped > 0 {
                    format!(
                        ", {} left out: no note sounding under their start",
                        self.slides_dropped
                    )
                } else {
                    String::new()
                }
            ));
        }
        for c in &self.channels {
            let what = match c.kind {
                ChannelKind::Sampler => match &c.sample {
                    Some(s) => format!("sampler, sample {s}"),
                    None => "sampler without a sample".into(),
                },
                ChannelKind::Generator => match (&c.vst, &c.dwp) {
                    (Some(v), _) => format!("VST{} {}", if v.vst3 { "3" } else { "2" }, v.name),
                    (None, Some(d)) => format!("DirectWave {d} — in the KeyFrameXL sampler"),
                    (None, None) if c.in_native_bridge() => {
                        format!("{} — standalone FL Studio bridge", c.plugin)
                    }
                    (None, None) => format!("{} — in FL Studio VSTi", c.plugin),
                },
                ChannelKind::Layer => "layer channel — skipped".into(),
                ChannelKind::Automation => "automation clip".into(),
                ChannelKind::Other(t) => format!("channel type {t} — skipped"),
            };
            let pitch = if c.pitch != 0 && c.instrument.is_some() {
                if c.in_native_bridge() {
                    format!(" · pitch {:+} cents (kept by FL Studio)", c.pitch)
                } else if c.in_fl_vsti() {
                    format!(" · pitch {:+} cents (kept by FL Studio VSTi)", c.pitch)
                } else if c.vst.is_some() && c.pitch % 100 != 0 {
                    format!(
                        " · pitch {:+} cents: whole semitones moved the notes, the {:+} cent rest is not sent to plugins",
                        c.pitch,
                        c.pitch % 100
                    )
                } else {
                    format!(" · pitch {:+} cents moved into the notes", c.pitch)
                }
            } else {
                String::new()
            };
            v.push(format!("{}: {what}{pitch}", c.name));
        }
        v.extend(self.generator_stand_ins.iter().cloned());
        if self.automations > 0 {
            v.push(format!("{} automation clip(s) imported", self.automations));
        }
        v.extend(
            self.automation_notes
                .iter()
                .map(|n| format!("Automation not imported: {n}")),
        );
        if self.automation_clips > 0 {
            v.push(format!(
                "{} automation clip(s) in the playlist not imported",
                self.automation_clips
            ));
        }
        if self.audio_imported > 0 {
            v.push(format!("{} audio clip(s) imported (one note of their sample channel each; fades kept, FL's clip volume is not read)", self.audio_imported));
        }
        if self.audio_stretched > 0 {
            v.push(format!("{} audio clip(s) use a time-keeping stretch mode: their pitch is kept, their timing follows it", self.audio_stretched));
        }
        if self.audio_clips > 0 {
            v.push(format!(
                "{} audio clip(s) in the playlist not imported",
                self.audio_clips
            ));
        }
        if self.arrangements > 1 {
            v.push(format!(
                "{} arrangements: only the first one imported",
                self.arrangements
            ));
        }
        if self.dropped_notes > 0 {
            v.push(format!(
                "{} note(s) of skipped channels left out",
                self.dropped_notes
            ));
        }
        if self.converted_effects > 0 {
            v.push(format!("{} FL effect(s) became the nearest built-in effect with their settings carried over (close, not identical: the algorithms differ)", self.converted_effects));
        }
        v.extend(self.effect_notes.iter().cloned());
        if self.stand_in_effects > 0 {
            let mut names = self.stand_in_names.clone();
            names.sort();
            names.dedup();
            v.push(format!("{} FL effect(s) became the nearest built-in effect, switched off and at default settings (their settings are not read yet): {} — switch them on to compare", self.stand_in_effects, names.join(", ")));
        }
        if !self.skipped_effects.is_empty() {
            v.push(format!(
                "Effects with no counterpart here, left out: {}",
                self.skipped_effects.join(", ")
            ));
        }
        if self.insert_eqs > 0 {
            v.push(format!(
                "{} insert EQ(s) carried over (the strip EQ, or an EQ slot when its bands were moved)",
                self.insert_eqs
            ));
        }
        if self.tempo_points > 0 {
            v.push(format!(
                "Tempo automation became the song's tempo track ({} points)",
                self.tempo_points
            ));
        }
        v.push(
            "Not imported yet: FL audio clip volume, fade curves (tension) and time stretching."
                .into(),
        );
        v
    }
}
