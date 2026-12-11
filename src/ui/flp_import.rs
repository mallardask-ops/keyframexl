//! FL Studio project import: plugins, samples, freeze renders, preset landing.

use super::*;

impl App {
    /// An FL Studio project becomes a new, unsaved project (saving writes a
    /// .kfxl; the .flp is never changed). The full report goes to the
    /// project's comments (Project info), a summary to the status line.
    pub(super) fn import_flp(&mut self, path: &std::path::Path) {
        let tr = self.tr();
        let bytes = std::fs::read(path).unwrap_or_default();
        match keyframexl::flp::read_flp(&bytes) {
            Ok((mut s, report)) => {
                let file = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let lines = report.lines();
                s.info.title = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let native = Self::flp_native_plugins(&mut s, &report, &bytes);
                let (mut plugins, mut missing) = self.flp_plugins(&mut s, &report, &bytes);
                match native {
                    Ok(n) => plugins += n,
                    Err(e) => missing.push(e),
                }
                let samples = self.flp_samples(&report);
                self.flp_slices = report.audio_slices.iter().cloned().collect();
                self.start_flp_freeze(&s, &report, &bytes, &file);
                let mut notes = lines.clone();
                notes.extend(missing.iter().cloned());
                let notes_s = notes.join("\n");
                s.info.comments = crate::i18n::fill(
                    tr.flp_import_comments_header,
                    &[("file", &file), ("notes", &notes_s)],
                );
                self.close_riff();
                self.unload_all_plugins();
                self.checkpoint();
                self.selected = s.patterns[0].id;
                self.song = s;
                self.clip = None;
                self.path = None;
                self.publish();
                let mut loaded = 0;
                for (id, sample) in samples {
                    self.load_preset(id, sample);
                    loaded += 1;
                }
                let gaps = if missing.is_empty() {
                    String::new()
                } else {
                    tr.flp_missing_plugins.fmt(tr.lang, missing.len())
                };
                let plugins_s = tr.flp_plugins_count.fmt(tr.lang, plugins);
                let samples_s = tr.flp_samples_restored.fmt(tr.lang, loaded);
                self.say(
                    Tone::Done,
                    crate::i18n::fill(
                        tr.status_flp_imported,
                        &[
                            ("file", &file),
                            ("summary", &lines[0]),
                            ("plugins", &plugins_s),
                            ("samples", &samples_s),
                            ("gaps", &gaps),
                        ],
                    ),
                );
            }
            Err(e) => self.say(
                Tone::Bad,
                crate::i18n::fill(
                    tr.status_cannot_import,
                    &[
                        ("path", &path.display().to_string()),
                        ("err", &e.to_string()),
                    ],
                ),
            ),
        }
    }

    fn flp_native_plugins(
        song: &mut Song,
        report: &keyframexl::flp::FlpReport,
        bytes: &[u8],
    ) -> Result<usize, String> {
        use keyframexl::sequence::{InstrumentKind, NativeFlProject, PluginRef};
        let mut instruments: Vec<_> = report
            .channels
            .iter()
            .filter(|c| c.in_native_bridge())
            .filter_map(|c| c.instrument.map(|id| (c, id)))
            .collect();
        instruments.sort_by_key(|(c, _)| !c.plugin.eq_ignore_ascii_case("FLEX"));
        let flex_count = instruments
            .iter()
            .take_while(|(c, _)| c.plugin.eq_ignore_ascii_case("FLEX"))
            .count();
        if flex_count <= 16 {
            instruments.truncate(16);
        }
        if instruments.is_empty() {
            return Ok(0);
        }
        let channels = instruments.iter().map(|(c, _)| c.index).collect::<Vec<_>>();
        let (data, midi_channels) = keyframexl::flp::native_host_flp(bytes, &channels)?;
        let next = song
            .plugin_refs()
            .iter()
            .map(|p| p.id)
            .filter(|id| id & keyframexl::flp::PLUGIN_KEY == 0)
            .max()
            .unwrap_or(0)
            + 1;
        for (slot, &(channel, id)) in instruments.iter().enumerate() {
            if let Some(i) = song.instruments.iter_mut().find(|i| i.id == id) {
                i.kind = InstrumentKind::Plugin {
                    plugin: PluginRef {
                        id: next + slot as u64,
                        path: crate::fl_native::path(slot),
                        format: "fl-native".into(),
                        vendor: "Image-Line".into(),
                        name: channel.plugin.clone(),
                        state: String::new(),
                        outs: Vec::new(),
                    },
                };
            }
        }
        song.native_fl = Some(std::sync::Arc::new(NativeFlProject::new(
            &data,
            midi_channels,
        )));
        Ok(instruments.len())
    }

    /// VST channels of an imported FL project become plugin channels of the
    /// same plugin (found by name and format among the scanned ones) with the
    /// state FL saved. Returns how many, and a report line per plugin missing.
    fn flp_plugins(
        &self,
        song: &mut Song,
        report: &keyframexl::flp::FlpReport,
        flp: &[u8],
    ) -> (usize, Vec<String>) {
        use keyframexl::sequence::{InstrumentKind, PluginRef};
        let tr = self.tr();
        let (mut done, mut missing) = (0, Vec::new());
        // The import's placeholder plugin ids (for automation) → real ids.
        let key = keyframexl::flp::PLUGIN_KEY;
        let fresh = |song: &Song| {
            song.plugin_refs()
                .iter()
                .map(|p| p.id)
                .filter(|i| i & key == 0)
                .max()
                .unwrap_or(0)
                + 1
        };
        let mut ids = std::collections::BTreeMap::new();
        let set = |song: &mut Song, id: u64, plugin: PluginRef| {
            if let Some(inst) = song.instruments.iter_mut().find(|i| i.id == id) {
                inst.kind = InstrumentKind::Plugin { plugin };
            }
        };
        // Compatible generators open with their saved channel state in FL Studio VSTi.
        let vsti = self.plugins.list.iter().find(|p| {
            p.usable() && p.name == "FL Studio VSTi" && crate::plugins::format_of(&p.path) == "vst2"
        });
        for c in &report.channels {
            let Some(id) = c.instrument else { continue };
            if !c.in_fl_vsti() || song.instrument(id).and_then(|i| i.plugin()).is_some() {
                continue;
            }
            let Some(v) = vsti else {
                // A Tide stand-in plays it meanwhile (see the import report).
                if !song
                    .instrument(id)
                    .is_some_and(|i| matches!(i.kind, InstrumentKind::Synth { .. }))
                {
                    missing.push(crate::i18n::fill(
                        tr.flp_note_needs_vsti,
                        &[("ch", &c.name), ("plugin", &c.plugin)],
                    ));
                }
                continue;
            };
            match keyframexl::flp::fl_vsti_state(flp, c.index) {
                Ok(state) => {
                    let mut plugin = PluginRef {
                        id: fresh(song),
                        format: "vst2".into(),
                        path: v.path.display().to_string(),
                        name: format!("FL Studio VSTi ({})", c.plugin),
                        vendor: "Image-Line".into(),
                        state: String::new(),
                        outs: vec![],
                    };
                    plugin.set_state(&state);
                    set(song, id, plugin);
                    done += 1;
                }
                Err(e) => missing.push(crate::i18n::fill(
                    tr.flp_note_not_moved,
                    &[
                        ("ch", &c.name),
                        ("plugin", &c.plugin),
                        ("err", &e.to_string()),
                    ],
                )),
            }
        }
        // VST effects in the mixer: the import left FL's Windows path; find
        // the plugin here or take the slot out.
        for t in 0..song.mixer.len() {
            let mut k = 0;
            while k < song.mixer[t].fx.len() {
                let Some(p) = song.mixer[t].fx[k]
                    .plugin
                    .clone()
                    .filter(|p| !p.path.starts_with('/'))
                else {
                    k += 1;
                    continue;
                };
                let found = self.plugins.list.iter().find(|s| {
                    s.usable()
                        && s.name.eq_ignore_ascii_case(&p.name)
                        && crate::plugins::format_of(&s.path) == p.format
                });
                match found {
                    Some(s) => {
                        let id = fresh(song);
                        let slot = song.mixer[t].fx[k].plugin.as_mut().expect("plugin slot");
                        ids.insert(slot.id, id);
                        slot.id = id;
                        slot.path = s.path.display().to_string();
                        slot.name = s.name.clone();
                        done += 1;
                        k += 1;
                    }
                    None => {
                        let fmt_u = p.format.to_uppercase();
                        missing.push(crate::i18n::fill(
                            tr.flp_note_fx_missing,
                            &[
                                ("track", &song.mixer[t].name),
                                ("fmt", &fmt_u),
                                ("plugin", &p.name),
                            ],
                        ));
                        song.mixer[t].fx.remove(k);
                        // Automation of later effects on this insert follows them.
                        for pat in song
                            .patterns
                            .iter_mut()
                            .filter(|p| p.automation.is_some())
                            .map(std::sync::Arc::make_mut)
                        {
                            use keyframexl::automation::Target::{FxMix, FxParam};
                            match pat.automation.as_mut().map(|env| &mut env.target) {
                                Some(FxParam { track, slot, .. } | FxMix { track, slot })
                                    if *track as usize == t && *slot as usize > k =>
                                {
                                    *slot -= 1;
                                }
                                Some(FxParam { track, slot, .. } | FxMix { track, slot })
                                    if *track as usize == t && *slot as usize == k =>
                                {
                                    pat.automation = None;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        for c in &report.channels {
            let (Some(vst), Some(id)) = (&c.vst, c.instrument) else {
                continue;
            };
            let format = if vst.vst3 { "vst3" } else { "vst2" };
            let found = self.plugins.list.iter().find(|p| {
                p.usable()
                    && p.name.eq_ignore_ascii_case(&vst.name)
                    && crate::plugins::format_of(&p.path) == format
            });
            let Some(p) = found else {
                let fmt_u = format.to_uppercase();
                missing.push(crate::i18n::fill(
                    tr.flp_note_inst_missing,
                    &[("ch", &c.name), ("fmt", &fmt_u), ("plugin", &vst.name)],
                ));
                continue;
            };
            let mut plugin = keyframexl::sequence::PluginRef {
                id: fresh(song),
                format: format.into(),
                path: p.path.display().to_string(),
                name: p.name.clone(),
                vendor: p.vendor.clone(),
                state: String::new(),
                outs: vec![],
            };
            plugin.set_state(&vst.state);
            ids.insert(keyframexl::flp::channel_key(c.index), plugin.id);
            if let Some(inst) = song.instruments.iter_mut().find(|i| i.id == id) {
                inst.kind = keyframexl::sequence::InstrumentKind::Plugin { plugin };
                done += 1;
            }
        }
        for name in keyframexl::flp::resolve_plugin_keys(song, &ids) {
            missing.push(crate::i18n::fill(
                tr.flp_note_auto_missing,
                &[("name", &name)],
            ));
        }
        (done, missing)
    }

    /// Sampler channels of an imported FL project and the sample each had,
    /// found on this computer (natively on Windows, or inside the Wine prefix on Linux).
    fn flp_samples(&self, report: &keyframexl::flp::FlpReport) -> Vec<(u64, std::path::PathBuf)> {
        let prefix = std::env::var_os("WINEPREFIX")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".wine"));
        let install = crate::platform::fl_install_dir();
        let user_docs = crate::platform::fl_user_data_dir();
        let packs = install.as_ref().map(|d| d.join("Data").join("Patches"));
        report
            .channels
            .iter()
            .filter_map(|c| {
                let id = c.instrument?;
                match (&c.sample, &c.dwp) {
                    (Some(s), _) => Some((
                        id,
                        keyframexl::flp::resolve_path(s, &prefix, install.as_deref())?,
                    )),
                    // DirectWave programs: FL's own packs, then the user's Image-Line folder.
                    (None, Some(d)) => Some((
                        id,
                        packs
                            .as_deref()
                            .and_then(|p| keyframexl::flp::find_file(p, d))
                            .or_else(|| {
                                user_docs
                                    .as_deref()
                                    .and_then(|docs| keyframexl::flp::find_file(docs, d))
                            })?,
                    )),
                    _ => None,
                }
            })
            .collect()
    }

    /// FL renders native generators dry, with their original note expression and slides.
    fn start_flp_freeze(
        &mut self,
        song: &Song,
        report: &keyframexl::flp::FlpReport,
        bytes: &[u8],
        file: &str,
    ) {
        self.flp_freeze = None;
        self.flp_freeze_for.clear();
        if crate::fl_link::find_fl().is_none() {
            return;
        }
        for c in report
            .channels
            .iter()
            .filter(|c| c.enabled && c.in_fl_vsti())
        {
            let Some(id) = c.instrument else { continue };
            if song
                .instrument(id)
                .and_then(|i| i.plugin())
                .is_some_and(|p| p.format == "fl-native")
            {
                continue;
            }
            if !song.clips.iter().filter(|clip| !clip.muted).any(|clip| {
                song.patterns
                    .iter()
                    .any(|p| p.id == clip.pattern && p.notes.iter().any(|n| n.instrument == id))
            }) {
                continue;
            }
            let insert = song.instrument(id).map_or(0, |i| i.mixer);
            self.flp_freeze_for
                .push((c.index, c.name.clone(), id, insert));
        }
        if self.flp_freeze_for.is_empty() {
            return;
        }
        let list: Vec<(u32, String)> = self
            .flp_freeze_for
            .iter()
            .map(|(c, n, _, _)| (*c, n.clone()))
            .collect();
        let bytes = bytes.to_vec();
        let name = file.trim_end_matches(".flp").to_string();
        let (tx, rx) = mpsc::channel();
        self.flp_freeze = Some(rx);
        std::thread::spawn(move || {
            let say = |s: String| {
                let _ = tx.send(FreezeMsg::Progress(s));
            };
            let r = crate::flp_freeze::freeze(&bytes, &name, &list, &say).map(|wavs| {
                wavs.into_iter()
                    .filter_map(|(ch, wav)| match crate::import::sample_preset(&wav) {
                        Ok(preset) => Some((ch, preset)),
                        Err(e) => {
                            eprintln!("Cannot load FL render for channel {ch}: {e}");
                            None
                        }
                    })
                    .collect()
            });
            let _ = tx.send(FreezeMsg::Done(r));
        });
    }

    /// Play each completed FL render from the song start via its source insert.
    pub(super) fn poll_flp_freeze(&mut self) {
        let Some(rx) = &self.flp_freeze else { return };
        let mut done = None;
        while let Ok(m) = rx.try_recv() {
            match m {
                FreezeMsg::Progress(s) => self.status = (Tone::Wait, s),
                FreezeMsg::Done(r) => done = Some(r),
            }
        }
        let Some(r) = done else { return };
        self.flp_freeze = None;
        let tr = self.tr();
        let wavs = match r {
            Ok(w) => w,
            Err(e) => {
                self.say(
                    Tone::Bad,
                    crate::i18n::fill(tr.status_fl_render_err, &[("err", &e.to_string())]),
                );
                return;
            }
        };
        use keyframexl::sequence::{
            BAR, Clip, InstrumentKind, MAX_BARS, Note, Pattern, STEP, Tick,
        };
        let clock =
            keyframexl::tempo::TempoTable::build(&self.song.tempo_map, self.song.tempo, 48_000);
        let track = self
            .song
            .clips
            .iter()
            .map(|c| c.track)
            .max()
            .map_or(0, |t| t + 1);
        let mut loaded = 0;
        for (ch, preset) in wavs {
            let Some((_, name, inst, insert)) = self.flp_freeze_for.iter().find(|f| f.0 == ch)
            else {
                continue;
            };
            let Some(original) = self.song.instrument(*inst) else {
                continue;
            };
            if original.name != *name {
                continue;
            }
            let muted = original.muted;
            let Some(zone) = preset.zones.first() else {
                continue;
            };
            if !zone
                .frames
                .iter()
                .any(|frame| frame[0] != 0.0 || frame[1] != 0.0)
            {
                eprintln!("FL render for {name} contains no audio");
                continue;
            }
            let frames =
                zone.end.saturating_sub(zone.offset) as f64 * 48_000.0 / zone.sample_rate as f64;
            let length = (clock.tick_at(frames).ceil() as Tick).clamp(1, MAX_BARS * BAR);
            let label = format!("{name} (FL render)");
            let id = self.song.add_channel(
                &label,
                InstrumentKind::Sampler {
                    preset: Some(std::sync::Arc::new(preset)),
                },
            );
            if let Some(i) = self.song.instruments.iter_mut().find(|i| i.id == id) {
                i.mixer = *insert;
                i.muted = muted;
            }
            if let Some(i) = self.song.instruments.iter_mut().find(|i| i.id == *inst) {
                i.muted = true;
            }
            let pid = self.song.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
            let mut pattern = Pattern::new(pid, &label);
            pattern.notes.push(Note::new(id, 0, length, 60, 127));
            pattern.length = (length + STEP - 1) / STEP * STEP;
            self.song.patterns.push(pattern.into());
            self.song.clips.push(Clip {
                pattern: pid,
                start: 0,
                track: track + loaded,
                offset: 0,
                length: Some(length),
                muted: false,
            });
            loaded += 1;
        }
        while self.song.tracks.len() < (track + loaded) as usize {
            self.song.tracks.push(Default::default());
        }
        self.song.ensure_note_ids();
        self.publish();
        let total = self.flp_freeze_for.len();
        self.say(
            if loaded as usize == total {
                Tone::Done
            } else {
                Tone::Bad
            },
            crate::i18n::fill(
                tr.status_fl_rendered,
                &[
                    ("loaded", &loaded.to_string()),
                    ("total", &total.to_string()),
                ],
            ),
        );
    }

    pub(crate) fn poll_import(&mut self) {
        let mut done = Vec::new();
        self.importing
            .retain(|(id, rx, quiet)| match rx.try_recv() {
                Ok(r) => {
                    done.push((*id, r, *quiet));
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
        for (target, result, quiet) in done {
            self.land_preset(target, result, quiet);
        }
        let mut done_clips = Vec::new();
        self.importing_clips
            .retain(|(start, track, rx)| match rx.try_recv() {
                Ok(r) => {
                    done_clips.push((*start, *track, r));
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
        for (start, track, result) in done_clips {
            match result {
                Ok(preset) => {
                    self.checkpoint();
                    let name = preset.name.clone();
                    match self.song.add_audio_clip(&name, preset, start, track) {
                        Ok((_inst, pat_id, clip_idx)) => {
                            self.select_pattern(pat_id);
                            self.clip = Some(clip_idx);
                            self.set_song_mode(true);
                            self.publish();
                            let pos = playlist::song_bar_pos(&self.song.meters, start);
                            let tr = self.tr();
                            let msg = crate::i18n::fill(
                                tr.status_audio_clip_added,
                                &[
                                    ("name", &self.pattern().name),
                                    ("pos", &pos),
                                    ("track", &(track + 1).to_string()),
                                ],
                            );
                            self.say(Tone::Done, msg);
                        }
                        Err(e) => {
                            self.history.pop();
                            self.say(Tone::Bad, e);
                        }
                    }
                }
                Err(e) => self.say(Tone::Bad, e),
            }
        }
        while self.importing.len() < 3
            && let Some((id, path, quiet)) = self.load_queue.pop_front()
        {
            self.load_preset_with(id, path, quiet);
        }
    }

    fn land_preset(
        &mut self,
        target: u64,
        result: Result<keyframexl::sequence::SamplePreset, String>,
        quiet: bool,
    ) {
        let tr = self.tr();
        match result {
            Ok(preset) => {
                let preset = match self.flp_slices.remove(&target) {
                    Some(slices) => keyframexl::flp::slice_preset(preset, &slices),
                    None => preset,
                };
                if !quiet {
                    if self.join_preset == Some(target) {
                        self.join_preset = None;
                    } else {
                        self.checkpoint();
                    }
                }
                let name = preset.name.clone();
                let report = preset.report.clone();
                // A drum voice that receives a sample becomes a sampler (FL: drop on a channel).
                let was_drum = self
                    .song
                    .instrument(target)
                    .is_some_and(|i| !i.is_sampler());
                if was_drum
                    && let Some(i) = self.song.instruments.iter_mut().find(|i| i.id == target)
                {
                    i.kind = keyframexl::sequence::InstrumentKind::Sampler { preset: None };
                }
                // A channel still called "Sampler N" takes the preset's name.
                let rename =
                    !quiet && (was_drum || self.instrument_name(target).starts_with("Sampler "));
                match self.song.set_sampler_preset(target, preset) {
                    Ok(()) => {
                        if rename
                            && let Some(i) =
                                self.song.instruments.iter_mut().find(|i| i.id == target)
                        {
                            i.name = name.clone();
                        }
                        self.publish();
                        if !quiet {
                            let target_name = self.instrument_name(target);
                            self.say(
                                Tone::Done,
                                crate::i18n::fill(
                                    tr.status_preset_loaded,
                                    &[
                                        ("name", &name),
                                        ("target", &target_name),
                                        ("report", &report),
                                    ],
                                ),
                            );
                        }
                    }
                    Err(e) => {
                        if !quiet {
                            self.history.pop();
                        }
                        self.say(
                            Tone::Bad,
                            crate::i18n::fill(tr.status_not_loaded, &[("err", e)]),
                        );
                    }
                }
            }
            Err(e) => self.say(
                Tone::Bad,
                crate::i18n::fill(tr.status_preset_not_loaded, &[("err", &e)]),
            ),
        }
    }
}
