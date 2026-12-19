//! App creation: startup state, capture/demo setup, `tr` and `with_song`.

use super::*;

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        t::setup(&cc.egui_ctx);
        let args: Vec<_> = std::env::args().collect();
        let kind = args.get(1).map(String::as_str);
        let capture = kind.is_some_and(|k| k.starts_with("--capture-"));
        if capture {
            // KFXL_CAPTURE_PPP=N: physical pixels per point (default 1,
            // clamped to 0.5..=4). shots.sh --2x pairs a doubled
            // KFXL_CAPTURE_SIZE with PPP=2, so the logical layout stays
            // the 1x one and only the pixel density doubles (egui derives
            // pixels_per_point = zoom_factor * native_pixels_per_point).
            // KFXL_CAPTURE_UI_SCALE, when set, additionally zooms the UI.
            let ppp = std::env::var("KFXL_CAPTURE_PPP")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .map_or(1.0, |v| v.clamp(0.5, 4.0));
            let ui_scale = std::env::var("KFXL_CAPTURE_UI_SCALE")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .map_or(1.0, |v| {
                    v.clamp(crate::settings::UI_SCALE_MIN, crate::settings::UI_SCALE_MAX)
                });
            // Write the zoom into the options directly instead of
            // set_pixels_per_point/set_zoom_factor: those apply at the next
            // pass, and a first pass at zoom 1 (doubled logical size) would
            // seed dock window rects, the roll view and modal areas that
            // are never recomputed. App::new runs before the first pass,
            // so this makes frame 1 already use the capture density. The
            // native scale is not known yet (no input yet) and is assumed
            // 1, as set_pixels_per_point does; the virtual output is
            // scale 1.
            let native = cc.egui_ctx.native_pixels_per_point().unwrap_or(1.0);
            let zoom = ppp * ui_scale / native;
            cc.egui_ctx.options_mut(|o| o.zoom_factor = zoom);
            // Debug builds paint orange "Unaligned" boxes; captures must not.
            #[cfg(debug_assertions)]
            cc.egui_ctx
                .all_styles_mut(|s| s.debug.show_unaligned = false);
            // Capture runs record takes too: keep them out of the user's music folder.
            let _ = record::CAPTURE_RECORDINGS
                .set(std::env::temp_dir().join("keyframexl-capture-recordings"));
        }
        let mut song = if capture || args.iter().any(|a| a == "--demo") {
            Song::demo()
        } else {
            Song::default()
        };
        // KFXL_CAPTURE_DEMO=1: the showcase song (its voice written to a temp folder),
        // kept as it is by every capture mode.
        let demo = capture && std::env::var_os("KFXL_CAPTURE_DEMO").is_some();
        if demo {
            let voice = std::env::temp_dir().join("keyframexl-capture-voice");
            let _ = keyframexl::demo::write_voice(&voice);
            song = keyframexl::demo::build(Some(&voice));
        }
        // Captures can show a real project: KFXL_CAPTURE_PROJECT=path.kfxl
        if capture
            && let Ok(path) = std::env::var("KFXL_CAPTURE_PROJECT")
            && let Ok(opened) = keyframexl::project_io::open(std::path::Path::new(&path))
        {
            song = opened;
        }
        if kind == Some("--capture-playlist") && !demo {
            song.clips.push(keyframexl::sequence::Clip::new(1, 0, 0));
            song.clips.push(keyframexl::sequence::Clip::new(
                1,
                keyframexl::sequence::BAR,
                0,
            ));
            let mut c = keyframexl::sequence::Clip::new(1, 2 * keyframexl::sequence::BAR, 1);
            c.muted = true;
            song.clips.push(c);
            song.clips.push(keyframexl::sequence::Clip::new(
                1,
                4 * keyframexl::sequence::BAR,
                2,
            ));
            // Off the grid, and stretched over three passes of its pattern.
            song.clips.push(keyframexl::sequence::Clip::new(
                1,
                5 * keyframexl::sequence::BAR + 3 * keyframexl::sequence::STEP + 37,
                3,
            ));
            let mut long = keyframexl::sequence::Clip::new(1, 0, 4);
            long.length = Some(3 * keyframexl::sequence::BAR);
            song.clips.push(long);
            // KFXL_CAPTURE_LOOP=1: a time selection over bars 2-4.
            if std::env::var("KFXL_CAPTURE_LOOP").is_ok() {
                song.loop_range = Some((keyframexl::sequence::BAR, 4 * keyframexl::sequence::BAR));
                let bar = keyframexl::sequence::BAR;
                for (tick, name) in [
                    (0, "Intro"),
                    (bar, "Verse"),
                    (4 * bar, "Drop"),
                    (5 * bar + bar / 2, "Fill"),
                ] {
                    let i = song.add_marker(tick);
                    song.markers[i].name = name.into();
                }
            }
            // KFXL_CAPTURE_TEMPO=1: a tempo map with a jump and a ramp.
            if std::env::var("KFXL_CAPTURE_TEMPO").is_ok() {
                use keyframexl::tempo::{TempoPoint, TempoShape::*};
                let bar = keyframexl::sequence::BAR;
                song.tempo_map.points = vec![
                    TempoPoint {
                        tick: 0,
                        bpm: song.tempo,
                        shape: Step,
                    },
                    TempoPoint {
                        tick: 2 * bar,
                        bpm: 90.0,
                        shape: Linear,
                    },
                    TempoPoint {
                        tick: 5 * bar,
                        bpm: 170.0,
                        shape: Step,
                    },
                ];
                use keyframexl::tempo::Meter;
                song.meters = vec![
                    Meter {
                        bar: 0,
                        num: 4,
                        den: 4,
                    },
                    Meter {
                        bar: 3,
                        num: 3,
                        den: 4,
                    },
                    Meter {
                        bar: 5,
                        num: 7,
                        den: 8,
                    },
                ];
            }
        }
        // Captures (screenshots, live checks) run on defaults, never the user's settings.
        let mut settings = if capture {
            crate::settings::Settings::default()
        } else {
            crate::settings::Settings::load()
        };
        if let Some(lang) = crate::i18n::Language::from_env_override() {
            settings.general.language = lang;
        }
        // Captures can pick the Wine build for plugins: KFXL_CAPTURE_WINE=<bin folder>.
        if capture && let Some(w) = std::env::var_os("KFXL_CAPTURE_WINE") {
            settings.plugins.wine = Some(w.into());
        }
        crate::plugins::set_dxvk(settings.plugins.dxvk);
        crate::plugins::set_wine(settings.plugins.wine.clone());
        let tr = crate::i18n::strings(settings.general.language);
        let (audio, status) = match Audio::open(song.clone(), &settings.audio) {
            Ok(a) => (Some(a), (Tone::Quiet, String::new())),
            Err(e) => (
                None,
                (
                    Tone::Bad,
                    crate::i18n::fill(tr.status_no_audio_init, &[("err", &e.to_string())]),
                ),
            ),
        };
        if capture && let Some(a) = &audio {
            a.playing.store(true, Ordering::Relaxed);
        }
        let mut app = Self::with_song(song, audio);
        app.status = status;
        if !capture && let Some((_, exe)) = crate::plugins::foreign_wineserver() {
            app.status = (
                Tone::Bad,
                crate::i18n::fill(
                    tr.status_wine_conflict,
                    &[("name", &exe.display().to_string())],
                ),
            );
        }
        if let Some(a) = &app.audio {
            a.metronome
                .store(settings.general.metronome, Ordering::Relaxed);
        }
        app.settings = settings;
        if capture {
            app.ws.active = match kind {
                Some("--capture-roll") => 1,
                Some("--capture-edit") => 2,
                _ => 0,
            };
            // Live checks (recorded from PipeWire by scripts):
            // KFXL_CAPTURE_PREVIEW=file previews a browser file with the transport stopped;
            // KFXL_CAPTURE_EQ=freq,gain puts Parametric EQ 2 on Master with band 4 there;
            // KFXL_CAPTURE_RECORD=1 arms Master with Record on (the take is written on exit).
            // KFXL_CAPTURE_LIBRARIES=1 runs the library search and default kit as a normal start does.
            if std::env::var("KFXL_CAPTURE_LIBRARIES").is_ok() {
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let home = dirs::home_dir().unwrap_or_default();
                    let _ = tx.send(library::find(&home, &library::default_mounts(&home)));
                });
                app.libraries_rx = Some(rx);
            }
            // KFXL_CAPTURE_MIDI=file.mid imports it once the libraries are known.
            if let Ok(p) = std::env::var("KFXL_CAPTURE_MIDI") {
                app.capture_midi = Some(std::path::PathBuf::from(p));
            }
            if std::env::var("KFXL_CAPTURE_STOPPED").is_ok()
                && let Some(a) = &app.audio
            {
                a.playing.store(false, Ordering::Relaxed);
            }
            if let Ok(file) = std::env::var("KFXL_CAPTURE_PREVIEW") {
                if let Some(a) = &app.audio {
                    a.playing.store(false, Ordering::Relaxed);
                }
                app.toggle_preview(std::path::PathBuf::from(file));
            }
            if let Some((f, g)) = std::env::var("KFXL_CAPTURE_EQ").ok().and_then(|v| {
                let (f, g) = v.split_once(',')?;
                Some((f.parse::<f32>().ok()?, g.parse::<f32>().ok()?))
            }) {
                let mut slot = keyframexl::fx::FxSlot::new(keyframexl::fx::FxKind::ParamEq);
                slot.params[9] = f;
                slot.params[10] = g;
                slot.params[11] = 0.7;
                app.song.mixer[0].fx.push(slot);
                app.publish();
                app.fx_windows.push((0, app.song.mixer[0].fx.len() - 1));
            }
            if let Ok(spec) = std::env::var("KFXL_CAPTURE_FX") {
                use keyframexl::fx::FxKind;
                let (name, values) = spec.split_once(':').unwrap_or((&spec, ""));
                let kind = match name {
                    "time" => Some(FxKind::Time),
                    "transient" => Some(FxKind::Transient),
                    "midside" => Some(FxKind::MidSide),
                    "vocoder" => Some(FxKind::Vocoder),
                    "multiband" => Some(FxKind::Multiband),
                    "convolution" => Some(FxKind::Convolution),
                    "balance" => Some(FxKind::Balance),
                    "stereoshaper" => Some(FxKind::StereoShaper),
                    "squeeze" => Some(FxKind::Squeeze),
                    "hyperchorus" => Some(FxKind::HyperChorus),
                    "filter" => Some(FxKind::Filter),
                    "drive" => Some(FxKind::Drive),
                    "chorus" => Some(FxKind::Chorus),
                    "stereo" => Some(FxKind::Stereo),
                    "phaser" => Some(FxKind::Phaser),
                    "eq" => Some(FxKind::Eq),
                    "autopan" => Some(FxKind::AutoPan),
                    "tremolo" => Some(FxKind::Tremolo),
                    "bitcrusher" => Some(FxKind::Bitcrusher),
                    "noisegate" => Some(FxKind::NoiseGate),
                    "ringmod" => Some(FxKind::RingMod),
                    "tilteq" => Some(FxKind::TiltEq),
                    "wavefolder" => Some(FxKind::Wavefolder),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let mut slot = keyframexl::fx::FxSlot::new(kind);
                    for (i, v) in values.split(',').enumerate().take(slot.params.len()) {
                        slot.params[i] = v.trim().parse().unwrap_or(slot.params[i]);
                    }
                    if kind == FxKind::Convolution
                        && let Ok(path) = std::env::var("KFXL_CAPTURE_IR")
                    {
                        slot.ir = Some(path.into());
                    }
                    app.song.mixer[0].fx.push(slot);
                    app.publish();
                    app.fx_windows.push((0, app.song.mixer[0].fx.len() - 1));
                }
            }
            if let Ok(path) = std::env::var("KFXL_CAPTURE_SCRIPT") {
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| script::Script::parse(&t))
                {
                    Ok(s) => app.script = Some(s),
                    Err(e) => eprintln!("Script not loaded: {e}"),
                }
            }
            // KFXL_CAPTURE_RECENT=a.kfxl:b.kfxl fills FILE → Open recent.
            if let Ok(list) = std::env::var("KFXL_CAPTURE_RECENT") {
                app.recent = std::env::split_paths(&list).collect();
            }
            // KFXL_CAPTURE_SEARCH=text types it into the browser's search.
            if let Ok(q) = std::env::var("KFXL_CAPTURE_SEARCH") {
                cc.egui_ctx
                    .data_mut(|d| d.insert_temp(egui::Id::new("kfxl-browser-search"), q));
            }
            // KFXL_CAPTURE_TAP=1 opens the tap tempo window with a steady run.
            if std::env::var("KFXL_CAPTURE_TAP").is_ok() {
                app.tap_win = Some(tap::TapWindow::demo());
            }
            // KFXL_CAPTURE_INFO=1 fills in Project info and opens its window.
            if std::env::var("KFXL_CAPTURE_INFO").is_ok() {
                app.song.info = keyframexl::sequence::ProjectInfo {
                    title: "Нічне місто".into(),
                    author: "Demo Artist".into(),
                    album: "Night Sessions".into(),
                    genre: "Deep House".into(),
                    year: "2026".into(),
                    copyright: "CC BY 4.0".into(),
                    url: "https://example.com/night-city".into(),
                    comments: "Kick from Kit 3, pad resampled from take 2.".into(),
                    show_on_open: false,
                    scale: Some(keyframexl::scale::Scale {
                        root: 9,
                        kind: keyframexl::scale::Kind::Minor,
                    }),
                };
                app.roll_scale = app.song.info.scale;
                app.toggle_info(&cc.egui_ctx);
            }
            // KFXL_CAPTURE_UPDATE=notes.md[:stage] opens the update window on a
            // made-up v9.9.9 with those notes; stage: idle|download|ready|failed.
            if let Ok(spec) = std::env::var("KFXL_CAPTURE_UPDATE") {
                use crate::updater::{CheckState, InstallState, ReleaseInfo};
                let (file, stage) = spec.rsplit_once(':').unwrap_or((spec.as_str(), "idle"));
                app.updater.state = CheckState::Available(ReleaseInfo {
                    version: "9.9.9".into(),
                    tag: "v9.9.9".into(),
                    title: "KeyFrameXL v9.9.9".into(),
                    notes: std::fs::read_to_string(file).unwrap_or_default(),
                    html_url: crate::updater::RELEASES_URL.into(),
                    asset_url: Some("https://example.com/keyframexl-linux-x86_64.tar.gz".into()),
                    sha256_url: None,
                    published_at: Some("2026-11-19".into()),
                });
                app.updater.install = match stage {
                    "download" => InstallState::Downloading {
                        downloaded: 7_340_032,
                        total: Some(18_874_368),
                    },
                    "ready" => InstallState::ReadyToRestart {
                        version: "9.9.9".into(),
                        exe_path: std::path::PathBuf::from("/opt/keyframexl/keyframexl"),
                    },
                    "failed" => InstallState::Failed("SHA-256 checksum mismatch.".into()),
                    _ => InstallState::Idle,
                };
                app.updater.dialog_open = true;
            }
            // KFXL_CAPTURE_EXPORT=path.wav opens the export dialog on that file.
            if let Ok(path) = std::env::var("KFXL_CAPTURE_EXPORT") {
                let song_mode = !app.song.clips.is_empty();
                app.open_export(std::path::PathBuf::from(path), song_mode);
            }
            if std::env::var("KFXL_CAPTURE_RECORD").is_ok() {
                app.toggle_arm(0);
                app.rec.on = true;
            }
            // KFXL_CAPTURE_SONG=1: Song mode; KFXL_CAPTURE_POS=bar puts the playhead there.
            if std::env::var_os("KFXL_CAPTURE_SONG").is_some() {
                app.set_song_mode(true);
            }
            if let Some(bar) = std::env::var("KFXL_CAPTURE_POS")
                .ok()
                .and_then(|v| v.parse::<i64>().ok())
            {
                app.seek_tick(bar * keyframexl::sequence::BAR);
            }
            // KFXL_CAPTURE_INSTRUMENT=name: the channel the Roll and Instrument captures show.
            let named = std::env::var("KFXL_CAPTURE_INSTRUMENT").ok().and_then(|n| {
                app.song
                    .instruments
                    .iter()
                    .find(|i| i.name == n)
                    .map(|i| i.id)
            });
            if let Some(id) = named {
                app.roll_inst = id;
                app.instrument = id;
                for slot in &mut app.ws.slots {
                    for (_, tab) in slot.iter_all_tabs_mut() {
                        if let Tab::Roll { instrument } = tab {
                            *instrument = id;
                        }
                    }
                }
                if let Some(p) = app
                    .song
                    .patterns
                    .iter()
                    .find(|p| p.notes.iter().any(|n| n.instrument == id))
                {
                    app.selected = p.id;
                }
            }
            if kind == Some("--capture-roll") && !demo {
                // Show colour groups and a muted note.
                let bass = app.default_roll();
                let notes: Vec<usize> = app
                    .pattern()
                    .notes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.instrument == bass)
                    .map(|(i, _)| i)
                    .collect();
                for (k, i) in notes.into_iter().enumerate() {
                    let n = &mut app.pattern_mut().notes[i];
                    n.color = (k % 3) as u8;
                    n.muted = k == 3;
                }
                let pid = app.selected;
                for c in 1..6u8 {
                    let note = keyframexl::sequence::Note {
                        color: c,
                        porta: c == 3,
                        ..keyframexl::sequence::Note::new(
                            bass,
                            c as i64 * 2 * keyframexl::sequence::STEP,
                            2 * keyframexl::sequence::STEP,
                            45 + c,
                            100,
                        )
                    };
                    app.song.add_note(pid, note);
                }
                app.tool = Tool::Paint;
            }
            if kind == Some("--capture-instrument") {
                let id = named.unwrap_or_else(|| app.default_roll());
                if std::env::var_os("KFXL_CAPTURE_SYNTH").is_some()
                    && let Some(inst) = app.song.instruments.iter_mut().find(|i| i.id == id)
                {
                    // KFXL_CAPTURE_SYNTH=N shows factory preset N.
                    let preset = std::env::var("KFXL_CAPTURE_SYNTH")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    let mut patch = keyframexl::synth::SynthPatch::factory(preset);
                    // KFXL_CAPTURE_CURVES=1: bent envelope segments.
                    if std::env::var_os("KFXL_CAPTURE_CURVES").is_some() {
                        patch.amp_env = keyframexl::sampler::Adsr {
                            attack: 0.3,
                            decay: 0.6,
                            sustain: 0.4,
                            release: 0.8,
                            attack_curve: 0.7,
                            decay_curve: 0.8,
                            release_curve: 0.6,
                            ..Default::default()
                        };
                        patch.filter_env = keyframexl::sampler::Adsr {
                            attack: 0.5,
                            decay: 0.4,
                            sustain: 0.6,
                            release: 0.5,
                            attack_curve: -0.7,
                            release_curve: -0.6,
                            ..Default::default()
                        };
                    }
                    inst.kind = keyframexl::sequence::InstrumentKind::Synth { patch };
                    inst.name = "KeyFrame Tide".into();
                }
                // KFXL_CAPTURE_FORGE=N shows a Forge channel on recipe N.
                if let Some(n) = std::env::var("KFXL_CAPTURE_FORGE")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    && let Some(inst) = app.song.instruments.iter_mut().find(|i| i.id == id)
                {
                    use keyframexl::forge::recipes::Recipe;
                    let r = Recipe::ALL[n.min(Recipe::ALL.len() - 1)];
                    inst.kind = keyframexl::sequence::InstrumentKind::Forge {
                        sound: keyframexl::forge::ForgeSound::new(r.patch()),
                    };
                    inst.name = r.label().to_string();
                }
                app.win(Cmd::Show(Tab::Instrument { id }));
                if let Some(page) = std::env::var("KFXL_CAPTURE_PAGE")
                    .ok()
                    .and_then(|p| p.parse().ok())
                {
                    app.sampler_view.insert(
                        id,
                        sampler::SamplerUi {
                            page,
                            zone: Some(0),
                        },
                    );
                }
            }
            // KFXL_CAPTURE_UNSAVED=1 shows the "Save changes?" dialog.
            if std::env::var("KFXL_CAPTURE_UNSAVED").is_ok() {
                app.checkpoint();
                app.pending = Some(Pending::Quit);
            }
            // KFXL_CAPTURE_FILES=dir shows the browser's Files tab on that folder.
            if let Ok(dir) = std::env::var("KFXL_CAPTURE_FILES") {
                app.browser_tab = 1;
                app.files.roots = vec![std::path::PathBuf::from(&dir)];
                app.files.open.insert(std::path::PathBuf::from(&dir));
            }
            if kind == Some("--capture-mixer") && demo {
                app.mix_sel = 1;
                app.win(Cmd::Show(Tab::Mixer));
            }
            if kind == Some("--capture-mixer") && !demo {
                // A small mix to look at: drums through insert 1 with an EQ, a reverb send.
                app.song.instruments[0].mixer = 1;
                app.song.instruments[1].mixer = 1;
                app.song.mixer[1].name = "Drums".into();
                app.song.mixer[1]
                    .fx
                    .push(keyframexl::fx::FxSlot::new(keyframexl::fx::FxKind::ParamEq));
                app.song.mixer[1].fx.push(keyframexl::fx::FxSlot::new(
                    keyframexl::fx::FxKind::Compressor,
                ));
                app.song.mixer[1]
                    .sends
                    .push(keyframexl::sequence::Send { to: 2, level: 0.4 });
                app.song.mixer[2].name = "Reverb".into();
                app.song.mixer[2]
                    .fx
                    .push(keyframexl::fx::FxSlot::new(keyframexl::fx::FxKind::Reverb));
                app.song.mixer[1].eq = [3.0, -2.5, 4.0];
                app.solo_insert(1);
                app.song.mixer[2].sep = 0.5;
                app.toggle_arm(2);
                app.rec.on = true;
                app.mix_sel = 1;
                // KFXL_CAPTURE_GR: a hard-working compressor, its window open (GR meter).
                if std::env::var("KFXL_CAPTURE_GR").is_ok() {
                    app.song.mixer[1].fx[1].params[0] = -40.0;
                    app.song.mixer[1].fx[1].params[1] = 8.0;
                    app.open_fx_window(1, 1);
                }
                // KFXL_CAPTURE_SC: the hat on insert 4 ducks under the kick on insert 3.
                if std::env::var("KFXL_CAPTURE_SC").is_ok() {
                    use keyframexl::fx::{FxKind, FxSlot};
                    app.song.instruments[0].mixer = 3;
                    app.song.instruments[2].mixer = 4;
                    app.song.mixer[3].name = "Kick".into();
                    app.song.mixer[4].name = "Hat".into();
                    let mut comp = FxSlot::new(FxKind::Compressor);
                    comp.params[0] = -36.0;
                    comp.params[1] = 12.0;
                    comp.sidechain = Some(3);
                    app.song.mixer[4].fx.push(comp);
                    for m in &mut app.song.mixer {
                        m.muted = false;
                    }
                    app.mix_sel = 4;
                    app.open_fx_window(4, 0);
                }
                app.publish();
                app.win(Cmd::Show(Tab::Mixer));
                // KFXL_CAPTURE_FLOAT_MIXER=1: the mixer as a floating window.
                if std::env::var("KFXL_CAPTURE_FLOAT_MIXER").is_ok() {
                    app.win(Cmd::Float(Tab::Mixer));
                }
            }
            if kind == Some("--capture-float") {
                app.win(Cmd::Float(Tab::Roll {
                    instrument: app.default_roll(),
                }));
            }
        } else {
            app.ws = workspace::Workspace::load(app.default_roll());
            cc.egui_ctx.set_zoom_factor(
                app.settings
                    .general
                    .ui_scale
                    .clamp(crate::settings::UI_SCALE_MIN, crate::settings::UI_SCALE_MAX),
            );
            app.files = files::Files::new(true);
            app.layout_text = app.ws.to_text();
            app.persist = true;
            app.startup_maximized = app.settings.general.window_maximized;
            cc.egui_ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("decorations-applied"),
                    app.settings.general.system_title_bar,
                );
            });
            app.recent = project::load_recent();
            app.midi_in = Some(crate::midi_in::MidiIn::new(app.settings.midi.clone()));
            app.midi_out = Some(crate::midi_out::MidiOut::new());
            app.route_midi(Some(&cc.egui_ctx));
            app.start_plugins(Some(&cc.egui_ctx));
            // Look for FL Studio packs and preset folders without blocking the window.
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let home = dirs::home_dir().unwrap_or_default();
                let _ = tx.send(library::find(&home, &library::default_mounts(&home)));
            });
            app.libraries_rx = Some(rx);
        }
        // A project file on the command line (double-click / Open With in the
        // file manager): open it instead of the default empty project.
        let mut opened_cli = false;
        if !capture
            && let Some(arg) = args.iter().skip(1).find(|a| !a.starts_with('-'))
            && (arg.to_ascii_lowercase().ends_with(".kfxl")
                || arg.to_ascii_lowercase().ends_with(".flp"))
        {
            let p = std::path::PathBuf::from(arg);
            if p.is_file() {
                app.open_path(&p);
                opened_cli = true;
            }
        }
        app.welcome_open = (!capture && !opened_cli && app.settings.general.show_welcome)
            || (capture && std::env::var_os("KFXL_CAPTURE_WELCOME").is_some());
        // KFXL_CAPTURE_WELCOME=genres opens it on the Genres tab.
        // KFXL_CAPTURE_LANE=pitch: the roll's lane shows pitch curves.
        if capture && std::env::var("KFXL_CAPTURE_LANE").as_deref() == Ok("pitch") {
            app.lane_target = roll::LaneTarget::Pitch;
        }
        if capture && std::env::var("KFXL_CAPTURE_WELCOME").as_deref() == Ok("genres") {
            app.welcome.tab = welcome::WelcomeTab::Genres;
        }
        // KFXL_CAPTURE_MANUAL=N opens the manual on chapter N; KFXL_CAPTURE_SHORTCUTS=1 the F1 list.
        if capture && let Ok(n) = std::env::var("KFXL_CAPTURE_MANUAL") {
            app.show_manual = true;
            let n: usize = n.parse().unwrap_or(0);
            cc.egui_ctx
                .data_mut(|d| d.insert_temp(egui::Id::new("manual-page"), n));
        }
        if capture && std::env::var_os("KFXL_CAPTURE_SHORTCUTS").is_some() {
            app.show_shortcuts = true;
        }
        // Live checks: KFXL_CAPTURE_MIDI_IN=1 listens to MIDI keyboards,
        // KFXL_CAPTURE_PLUGINS=1 starts the plugin host and scan.
        if capture && std::env::var_os("KFXL_CAPTURE_MIDI_IN").is_some() {
            app.midi_in = Some(crate::midi_in::MidiIn::new(app.settings.midi.clone()));
            app.route_midi(Some(&cc.egui_ctx));
        }
        if capture && std::env::var_os("KFXL_CAPTURE_PLUGINS").is_some() {
            app.start_plugins(Some(&cc.egui_ctx));
        }
        // A capture of an imported FL project goes through the same import
        // as File → Open (samples, plugins and all; with
        // KFXL_CAPTURE_PLUGINS=1 the plugins load too).
        if capture
            && let Ok(path) = std::env::var("KFXL_CAPTURE_PROJECT")
            && path.to_ascii_lowercase().ends_with(".flp")
        {
            app.open_path(std::path::Path::new(&path));
        }
        // KFXL_CAPTURE_PLUGIN=bundle.vst3 adds it as a channel playing a chord
        // pattern while the demo's own channels are muted (live plugin check);
        // KFXL_CAPTURE_PLUGIN_FX=bundle.vst3 puts an effect plugin on Master.
        if capture && let Ok(path) = std::env::var("KFXL_CAPTURE_PLUGIN") {
            if app.plugins.host.is_none() {
                app.start_plugins(Some(&cc.egui_ctx));
            }
            for i in &mut app.song.instruments {
                i.muted = true;
            }
            let name = std::path::Path::new(&path)
                .file_stem()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let pid = app.song.next_plugin_id();
            let plugin = keyframexl::sequence::PluginRef {
                id: pid,
                format: crate::plugins::format_of(std::path::Path::new(&path)).into(),
                path,
                name: name.clone(),
                vendor: String::new(),
                state: String::new(),
                outs: vec![],
            };
            let id = app.song.add_channel(
                &name,
                keyframexl::sequence::InstrumentKind::Plugin { plugin },
            );
            let pat = app.selected;
            use keyframexl::sequence::{Note, STEP};
            for (k, pitch) in [60u8, 64, 67, 72].into_iter().enumerate() {
                app.song.add_note(
                    pat,
                    Note::new(id, k as i64 * 4 * STEP, 3 * STEP, pitch, 100),
                );
            }
            app.rack_sel = vec![id];
            // The plugin is the channel the Instrument capture shows.
            app.instrument = id;
            app.roll_inst = id;
            for cmd in &mut app.win_cmds {
                if let Cmd::Show(Tab::Instrument { id: shown }) = cmd {
                    *shown = id;
                }
            }
            if std::env::var_os("KFXL_CAPTURE_PLUGIN_EDITOR").is_some() {
                app.plugins_frame();
                if let Some(l) = app.plugins.live.get_mut(&pid) {
                    l.show_when_loaded = true;
                }
            }
            if std::env::var_os("KFXL_CAPTURE_PLUGIN_PARAMS").is_some() {
                app.plugins
                    .page
                    .insert(pid, plugins_ui::WrapPage::Parameters);
            }
            if std::env::var_os("KFXL_CAPTURE_PLUGIN_SETTINGS").is_some() {
                app.plugins.page.insert(pid, plugins_ui::WrapPage::Settings);
            }
            app.publish();
        }
        if capture && let Ok(path) = std::env::var("KFXL_CAPTURE_PLUGIN_FX") {
            if app.plugins.host.is_none() {
                app.start_plugins(Some(&cc.egui_ctx));
            }
            let name = std::path::Path::new(&path)
                .file_stem()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let pid = app.song.next_plugin_id();
            let plugin = keyframexl::sequence::PluginRef {
                id: pid,
                format: crate::plugins::format_of(std::path::Path::new(&path)).into(),
                path,
                name,
                vendor: String::new(),
                state: String::new(),
                outs: vec![],
            };
            app.song.mixer[0]
                .fx
                .push(keyframexl::fx::FxSlot::plugin(plugin));
            app.mix_sel = 0;
            app.mix_slot = app.song.mixer[0].fx.len() - 1;
            app.publish();
        }
        // KFXL_CAPTURE_METRONOME=1 clicks with the demo's channels muted;
        // KFXL_CAPTURE_INPUT=1 records the audio input (take written on exit).
        if capture && std::env::var_os("KFXL_CAPTURE_METRONOME").is_some() {
            for i in &mut app.song.instruments {
                i.muted = true;
            }
            app.publish();
            app.toggle_metronome();
        }
        // KFXL_CAPTURE_AUTOMATION: an Insert 1 pan clip with a sweep, editor open.
        if capture && std::env::var_os("KFXL_CAPTURE_AUTOMATION").is_some() {
            app.create_automation(keyframexl::automation::Target::MixerPan { track: 1 });
            if let Some(p) = app.song.patterns.last_mut().map(std::sync::Arc::make_mut)
                && let Some(e) = &mut p.automation
            {
                use keyframexl::automation::Point;
                let bar = keyframexl::sequence::BAR;
                e.points = vec![
                    Point {
                        tick: 0,
                        value: -1.0,
                        tension: 0.0,
                    },
                    Point {
                        tick: bar,
                        value: 1.0,
                        tension: 0.5,
                    },
                    Point {
                        tick: 2 * bar,
                        value: -0.4,
                        tension: -0.5,
                    },
                    Point {
                        tick: 4 * bar,
                        value: 0.6,
                        tension: 0.0,
                    },
                ];
            }
            // `closed`: only the clip in the playlist.
            if std::env::var("KFXL_CAPTURE_AUTOMATION").is_ok_and(|v| v == "closed") {
                app.auto_open = None;
            }
        }
        // KFXL_CAPTURE_SCALE=root,kind (indices into scale::ROOTS / Kind::ALL).
        if capture
            && let Ok(v) = std::env::var("KFXL_CAPTURE_SCALE")
            && let Some((r, k)) = v.split_once(',')
            && let (Ok(r), Ok(k)) = (r.parse::<u8>(), k.parse::<usize>())
        {
            let kind = keyframexl::scale::Kind::ALL[k.min(keyframexl::scale::Kind::ALL.len() - 1)];
            app.roll_scale = Some(keyframexl::scale::Scale { root: r % 12, kind });
        }
        if capture && std::env::var_os("KFXL_CAPTURE_INPUT").is_some() {
            app.rec.input = true;
            app.rec.on = true;
        }
        // KFXL_CAPTURE_SETTINGS=audio|midi|plugins|general opens that page;
        // KFXL_CAPTURE_FX_WINDOW=track,slot (slot may be `last`) opens an effect's window.
        if capture && let Ok(page) = std::env::var("KFXL_CAPTURE_SETTINGS") {
            let page = match page.as_str() {
                "midi" => settings_ui::Page::Midi,
                "plugins" => settings_ui::Page::Plugins,
                "general" => settings_ui::Page::General,
                _ => settings_ui::Page::Audio,
            };
            app.open_settings(page);
        }
        if capture
            && let Ok(v) = std::env::var("KFXL_CAPTURE_FX_WINDOW")
            && let Some((t, k)) = v.split_once(',')
            && let Ok(t) = t.parse::<usize>()
            && let Some(k) = if k == "last" {
                app.song
                    .mixer
                    .get(t)
                    .and_then(|m| m.fx.len().checked_sub(1))
            } else {
                k.parse().ok()
            }
        {
            app.open_fx_window(t, k);
        }
        if capture {
            app.capture = Some((
                args.get(2)
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| "capture.png".into()),
                0,
            ));
        }
        let show_view = match std::env::var("KFXL_SHOW_VIEW").as_deref() {
            Ok("notes") | Ok("fall") => show::ShowView::Notes,
            _ => show::ShowView::Arrange,
        };
        if kind == Some("--capture-show") {
            app.enter_show(show_view, Some(&cc.egui_ctx));
            if let Some(st) = &mut app.show {
                st.hud = std::env::var_os("KFXL_SHOW_HUD").is_some();
            }
            let tick_override = std::env::var("KFXL_SHOW_TICK")
                .ok()
                .and_then(|v| v.parse::<i64>().ok())
                .or_else(|| {
                    std::env::var("KFXL_CAPTURE_POS")
                        .ok()
                        .and_then(|v| v.parse::<i64>().ok())
                        .map(|bar| bar * keyframexl::sequence::BAR)
                });
            if let Some(tk) = tick_override {
                let f = app.tick_frame_at(tk.max(0));
                if let Some(st) = &mut app.show {
                    st.clock = show::ShowClock::Fixed(f);
                }
            }
        } else if !capture && args.iter().skip(1).any(|a| a == "--show") {
            if !opened_cli {
                app.open_demo_song();
            }
            app.enter_show(show_view, Some(&cc.egui_ctx));
        }
        app
    }

    pub(crate) fn tr(&self) -> &'static crate::i18n::Strings {
        crate::i18n::strings(self.settings.general.language)
    }

    pub(crate) fn with_song(song: Song, audio: Option<Audio>) -> Self {
        let selected = song.patterns.first().map(|p| p.id).unwrap_or(1);
        let roll_scale = song.info.scale;
        Self {
            song,
            history: Vec::new(),
            future: Vec::new(),
            ws: workspace::Workspace::new(BASS),
            win_cmds: Vec::new(),
            focus: None,
            persist: false,
            startup_maximized: false,
            startup_maximize_nudge_done: false,
            startup_maximize_frames: 0,
            layout_text: String::new(),
            layout_saved_at: 0.0,
            selected,
            instrument: BASS,
            roll_inst: BASS,
            roll_view: Default::default(),
            roll_sel: Vec::new(),
            roll_slide_sel: Vec::new(),
            roll_index: Default::default(),
            riff: None,
            midi_zones: Vec::new(),
            playlist_drop: None,
            drop_pointer: None,
            last_len: None,
            last_clip: None,
            note_props: None,
            lane_target: roll::LaneTarget::Velocity,
            note_clip: Vec::new(),
            slide_clip: Vec::new(),
            pending_clip_sync: false,
            clip_sync_sig: 0,
            ghosts: true,
            erasing: false,
            rack_sel: Vec::new(),
            rack_graph: false,
            mix_sel: 0,
            mix_slot: 0,
            route_drag: None,
            mix_strip_rects: Vec::new(),
            mix_solo: None,
            note_color: 0,
            porta_new: false,
            roll_scale,
            join_preset: None,
            auto_open: None,
            auto_sent: std::collections::HashMap::new(),
            last_tweaked: None,
            auto_clipboard: None,
            multilink: None,
            auto_take: Default::default(),
            scale_snap: false,
            rec: Default::default(),
            libraries: Default::default(),
            libraries_rx: None,
            held: None,
            forge_jobs: Default::default(),
            live_id: 0,
            capture_midi: None,
            key_down: None,
            export: None,
            export_prefs: Default::default(),
            meters: Vec::new(),
            meter_at: std::time::Instant::now(),
            browser_tab: 0,
            files: files::Files::new(false),
            previewing: None,
            preview_rx: None,
            sampler_view: Default::default(),
            clip: None,
            tool: Tool::Draw,
            snap: Snap::Step,
            velocity: 100,
            song_mode: false,
            follow: true,
            status: (Tone::Quiet, String::new()),
            roll_gesture: None,
            tap_win: None,
            audio,
            capture: None,
            script: None,
            path: None,
            edits: 0,
            saved_edits: 0,
            renaming: None,
            show_shortcuts: false,
            stretch_jobs: std::sync::mpsc::channel(),
            stretch_busy: Default::default(),
            show_manual: false,
            pending: None,
            quit_ok: false,
            relaunch: None,
            recent: Vec::new(),
            title: String::new(),
            autosaved: (0, 0.0),
            cjk_font: false,
            vocal_job: None,
            lyric_edit: None,
            lyrics_dialog: None,
            importing: Vec::new(),
            importing_clips: Vec::new(),
            load_queue: Default::default(),
            flp_slices: Default::default(),
            flp_freeze: None,
            flp_freeze_for: Vec::new(),
            settings: Default::default(),
            settings_ui: None,
            midi_in: None,
            midi_out: None,
            midi_keys: [false; 128],
            midi_rec: Default::default(),
            midi_take: false,
            midi_learn: None,
            midi_cc_last: None,
            updater: Default::default(),
            welcome: Default::default(),
            welcome_open: false,
            import_dialog: None,
            plugins: Default::default(),
            fx_windows: Vec::new(),
            waiting_input: false,
            show: None,
            open_info_next: false,
            #[cfg(test)]
            probe: Probe::default(),
        }
    }
}
