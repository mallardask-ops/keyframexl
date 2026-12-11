//! Shell frame: keyboard shortcuts, status bar, panel headers, stretch polling,
//! drop overlay and capture frames.

use super::*;

impl App {
    // ------------------------------------------------------------ keys

    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::E)) {
            let inst = self
                .song
                .instrument(self.instrument)
                .map_or_else(|| self.default_roll(), |i| i.id);
            self.open_roll(inst);
            self.open_riff(inst);
            return;
        }
        if self.settings.general.typing_keyboard {
            self.typing_piano(ctx);
        }
        let (ctrl, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        let pressed = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
        if pressed(egui::Key::Space) {
            // Space: play / stop with rewind. Ctrl+Space: pause in place.
            if self.is_playing() && !ctrl {
                self.stop();
            } else {
                self.play_pause();
            }
        }
        if ctrl && pressed(egui::Key::Z) {
            if shift {
                self.redo();
            } else {
                self.undo();
            }
        }
        if ctrl && pressed(egui::Key::Y) {
            self.redo();
        }
        if ctrl && pressed(egui::Key::S) {
            if shift {
                self.save_as();
            } else {
                self.save();
            }
        }
        if ctrl && shift && pressed(egui::Key::M) {
            self.export_midi();
        }
        if ctrl && pressed(egui::Key::R) {
            self.export();
        }
        if ctrl && pressed(egui::Key::H) {
            let tr = self.tr();
            self.stop();
            self.panic();
            self.say(Tone::Quiet, tr.status_all_sound_stopped);
        }
        if ctrl && !shift && !ctx.input(|i| i.modifiers.alt) && pressed(egui::Key::J) {
            self.toggle_multilink();
        }
        if ctrl && !shift && pressed(egui::Key::M) {
            self.toggle_metronome();
        }
        if ctrl && !shift && pressed(egui::Key::T) {
            self.toggle_typing_piano();
        }
        // FL: F10 opens the settings.
        if pressed(egui::Key::F10) {
            match self.settings_ui {
                Some(_) => self.settings_ui = None,
                None => self.open_settings(settings_ui::Page::Midi),
            }
        }
        if !ctrl && pressed(egui::Key::F1) {
            self.show_shortcuts = !self.show_shortcuts;
        }
        if !ctrl && pressed(egui::Key::F2) {
            self.start_rename();
        }
        if !ctrl && pressed(egui::Key::F4) {
            self.next_empty_pattern();
        }
        // Ctrl+Alt+← / →: the previous or next song marker.
        if ctrl && ctx.input(|i| i.modifiers.alt) {
            for (key, dir) in [(egui::Key::ArrowLeft, -1), (egui::Key::ArrowRight, 1)] {
                if pressed(key) {
                    self.jump_marker(dir);
                }
            }
        }
        if !ctrl && pressed(egui::Key::F11) {
            self.toggle_info(ctx);
        }
        if pressed(egui::Key::F12) {
            self.close_all_windows();
        }
        if ctrl && pressed(egui::Key::O) {
            self.request(Pending::Open(None));
        }
        // FL: Ctrl+N saves a new version (name_2, name_3 …); New is Ctrl+Shift+N.
        if ctrl && !shift && pressed(egui::Key::N) {
            self.save_new_version();
        }
        if ctrl && shift && pressed(egui::Key::N) {
            self.request(Pending::New);
        }
        // FL: F5/F6/F7 open a window, or close it when it already has focus.
        let roll = Tab::Roll {
            instrument: self.instrument,
        };
        for (tab, key) in [
            (Tab::Playlist, egui::Key::F5),
            (Tab::Rack, egui::Key::F6),
            (roll, egui::Key::F7),
            (Tab::Mixer, egui::Key::F9),
        ] {
            if pressed(key) {
                self.win(Cmd::Toggle(tab));
            }
        }
        let alt = ctx.input(|i| i.modifiers.alt);
        if alt && pressed(egui::Key::F8) {
            self.ws.browser = !self.ws.browser;
        }
        if pressed(egui::Key::F8) && !alt {
            Self::toggle_picker(ctx);
        }
        for (i, key) in [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3]
            .into_iter()
            .enumerate()
        {
            if alt && !ctrl && pressed(key) {
                self.win(Cmd::Preset(i));
            }
        }
        if !ctrl && !alt && pressed(egui::Key::R) {
            self.toggle_record();
        }
        if !ctrl && pressed(egui::Key::L) {
            self.set_song_mode(!self.song_mode);
        }
        if self.focus_kind() == Some(Kind::Roll) && !ctrl && !alt {
            let tr = self.tr();
            for tool in Tool::ALL {
                if pressed(tool.key()) {
                    self.tool = tool;
                    self.say(
                        Tone::Quiet,
                        crate::i18n::fill(
                            tr.status_tool_selected,
                            &[("label", tr.tool_label(tool)), ("hint", tr.tool_hint(tool))],
                        ),
                    );
                }
            }
        }
        // FL: Ctrl+1…0 mute the first ten channels, Ctrl+Shift+1…0 solo them.
        if ctrl {
            use egui::Key::*;
            for (n, key) in [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, Num0]
                .into_iter()
                .enumerate()
            {
                if pressed(key)
                    && let Some(id) = self.song.instruments.get(n).map(|i| i.id)
                {
                    if shift {
                        self.toggle_solo(id);
                    } else {
                        self.toggle_mute(id);
                    }
                }
            }
        }
        if ctrl && shift && pressed(egui::Key::Insert) {
            self.new_pattern();
        }
        if self.focus_kind() == Some(Kind::Playlist)
            && (pressed(egui::Key::Delete) || pressed(egui::Key::Backspace))
            && let Some(i) = self.clip
        {
            self.delete_clip(i);
        }
    }

    // ------------------------------------------------------------ shell

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        let rect = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(rect, 0.0, t::side());
        p.line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0_f32, t::edge()),
        );
        let y = rect.center().y;
        let mut x = rect.left() + PAGE;
        // Controller learn or Multilink arms the status: it beats any older message.
        let armed = self
            .midi_learn
            .map(|t| {
                crate::i18n::fill(
                    tr.status_midi_learn_prompt,
                    &[("target", &self.auto_label(t))],
                )
            })
            .or_else(|| self.multilink_status());
        let (tone, text): (Tone, &String) = match &armed {
            Some(line) => (Tone::Wait, line),
            None => (self.status.0, &self.status.1),
        };
        let ink = match tone {
            Tone::Quiet => t::muted(),
            Tone::Done => t::ok(),
            Tone::Wait => t::wait(),
            Tone::Bad => t::bad(),
        };
        if tone != Tone::Quiet {
            let pulse = if tone == Tone::Wait {
                let s = ui.input(|i| i.time) as f32;
                0.55 + 0.45 * (s * std::f32::consts::TAU / 1.4).cos().abs()
            } else {
                1.0
            };
            p.circle_filled(Pos2::new(x + 4.0, y), 4.0, ink.gamma_multiply(pulse));
            x += 16.0;
        }
        // Right-aligned alerts: no audio output, and a quiet update pill if available.
        let mut right_edge = match &self.audio {
            Some(_) => rect.right() - PAGE,
            None => {
                kit::caps(
                    p,
                    Pos2::new(rect.right() - PAGE, y),
                    Align2::RIGHT_CENTER,
                    tr.status_no_audio_pill,
                    12.0,
                    t::bad(),
                )
                .left()
                    - 14.0
            }
        };
        if let Some(info) = self
            .updater
            .available(self.settings.general.skipped_version.as_deref())
            .cloned()
        {
            let label = match &self.updater.install {
                crate::updater::InstallState::ReadyToRestart { version, .. } => {
                    crate::i18n::fill(tr.status_update_restart_pill, &[("ver", version)])
                }
                _ if self.updater.is_installing() => {
                    crate::i18n::fill(tr.status_update_installing_pill, &[("ver", &info.version)])
                }
                _ => crate::i18n::fill(tr.status_update_avail_pill, &[("ver", &info.version)]),
            };
            let galley = kit::caps_galley(p, &label, 11.0, t::wait());
            let pill_w = galley.size().x + 16.0;
            let pill_h = 18.0;
            let pill = egui::Rect::from_min_max(
                Pos2::new(right_edge - pill_w, y - pill_h * 0.5),
                Pos2::new(right_edge, y + pill_h * 0.5),
            );
            let resp = ui
                .interact(pill, ui.id().with("update_pill"), Sense::click())
                .on_hover_text(crate::i18n::fill(
                    tr.status_update_avail_tip,
                    &[("ver", &info.version)],
                ));
            let fill = if resp.hovered() {
                t::ctl_top()
            } else {
                t::wait_soft()
            };
            p.rect_filled(pill, 9.0, fill);
            p.rect_stroke(
                pill,
                9.0,
                Stroke::new(1.0_f32, t::wait()),
                egui::StrokeKind::Inside,
            );
            p.galley(
                Pos2::new(pill.left() + 8.0, y - galley.size().y * 0.5),
                galley,
                t::wait(),
            );
            if resp.clicked() {
                self.updater.dialog_open = true;
            }
            right_edge = pill.left() - 12.0;
        }
        // A long message stops short of it; hover shows all of it.
        let room = (right_edge - 24.0 - x).max(0.0);
        let shown = kit::elide(p, text, t::sans(13.0), room);
        let r = p.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            &shown,
            t::sans(13.0),
            ink,
        );
        if shown != *text {
            let text = text.clone();
            ui.interact(r, ui.id().with("status_full"), egui::Sense::hover())
                .on_hover_text(text);
        }
    }

    /// One line of how-to for the current view; shown when there is no news.
    pub(super) fn hint(&self) -> &'static str {
        let tr = self.tr();
        match self.focus_kind() {
            Some(Kind::Rack) => tr.hint_rack,
            Some(Kind::Roll) => tr.hint_roll,
            Some(Kind::Playlist) => tr.hint_playlist,
            Some(Kind::Mixer) => tr.hint_mixer,
            Some(Kind::Instrument) => tr.hint_instrument,
            Some(Kind::Riff) => tr.hint_riff,
            Some(Kind::Settings) => tr.hint_settings,
            None => tr.hint_empty,
        }
    }

    pub(crate) fn tab_ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        match tab {
            Tab::Rack => self.rack(ui),
            Tab::Roll { instrument } => self.roll(ui, instrument),
            Tab::Playlist => self.playlist(ui),
            Tab::Instrument { id } => self.instrument_window(ui, *id),
            Tab::Mixer => self.mixer(ui),
            Tab::Riff => self.riff_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        }
    }

    /// Window header strip (FL window header): the ▾ window menu, caps context,
    /// the window's tools on the right, an edge seam under it. The title lives
    /// on the tab. `f` is called with [`Slot::Menu`] inside the menu (only while
    /// it is open) and with [`Slot::Tools`] for the right-hand tools.
    pub(crate) fn panel_header(
        ui: &mut egui::Ui,
        sub: &str,
        mut f: impl FnMut(&mut egui::Ui, Slot),
    ) {
        let tr = crate::i18n::ctx_tr(ui.ctx());
        ui.horizontal(|ui| {
            ui.set_height(kit::CONTROL_H);
            ui.spacing_mut().button_padding = vec2(4.0, 2.0);
            let b = egui::Button::new("")
                .min_size(vec2(kit::TOOL_H, kit::TOOL_H))
                .corner_radius(kit::RADIUS - 2.0);
            let menu = egui::menu::menu_custom_button(ui, b, |ui| {
                ui.set_min_width(220.0);
                kit::menu_style(ui);
                f(ui, Slot::Menu);
            });
            let r = menu.response.on_hover_text(tr.win_header_menu_tip);
            let c = r.rect.center();
            let ink = if r.hovered() { t::text() } else { t::muted() };
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-5.0, -2.5),
                    c + vec2(5.0, -2.5),
                    c + vec2(0.0, 3.5),
                ],
                ink,
                Stroke::NONE,
            ));
            ui.add_space(6.0);
            let p = ui.painter().clone();
            // The tools (right) keep their room; the title shortens with an
            // ellipsis, or goes, so the two never overlap in a narrow window.
            let tools_id = ui.id().with("header-tools-w");
            let tools_w: f32 = ui.data(|d| d.get_temp(tools_id)).unwrap_or(0.0);
            let room = ui.available_width() - tools_w - 12.0;
            let mut text = sub.to_string();
            let mut g = kit::caps_galley(&p, &text, 11.0, t::muted());
            while g.size().x > room && !text.is_empty() {
                text.pop();
                let t = text.trim_end();
                g = kit::caps_galley(&p, &format!("{t}…"), 11.0, t::muted());
            }
            if room > 24.0 && !text.trim().is_empty() {
                let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                p.galley(r.min + vec2(0.0, 1.0), g, t::muted());
            }
            let tools = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let right = ui.max_rect().right();
                f(ui, Slot::Tools);
                right - ui.min_rect().left()
            });
            let w = tools.inner;
            if (w - tools_w).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(tools_id, w));
                ui.ctx().request_repaint();
            }
        });
        ui.add_space(4.0);
        let y = ui.cursor().top();
        let clip = ui.clip_rect();
        ui.painter().line_segment(
            [Pos2::new(clip.left(), y), Pos2::new(clip.right(), y)],
            Stroke::new(1.0_f32, t::edge()),
        );
        ui.add_space(8.0);
    }

    /// Items every window menu ends with: float or dock, close.
    pub(crate) fn window_menu_tail(&mut self, ui: &mut egui::Ui, tab: Tab) {
        let tr = self.tr();
        ui.separator();
        let floating = self
            .ws
            .dock()
            .iter_all_tabs()
            .any(|(at, t)| *t == tab && at.0 != egui_dock::SurfaceIndex::main());
        if floating {
            if ui.button(tr.win_dock).clicked() {
                self.win(Cmd::Dock(tab.clone()));
                ui.close_menu();
            }
        } else if ui.button(tr.win_detach_float).clicked() {
            self.win(Cmd::Float(tab.clone()));
            ui.close_menu();
        }
        if ui.button(tr.common_close).clicked() {
            self.win(Cmd::Close(tab));
            ui.close_menu();
        }
    }

    /// Every window closed: say so and offer the way back.
    pub(super) fn empty_workspace(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        let tr = self.tr();
        let c = area.center();
        let p = ui.painter();
        p.text(
            c - vec2(0.0, 30.0),
            Align2::CENTER_CENTER,
            tr.empty_all_closed,
            t::medium(15.0),
            t::text(),
        );
        p.text(
            c - vec2(0.0, 6.0),
            Align2::CENTER_CENTER,
            tr.empty_keys_hint,
            t::sans(14.0),
            t::muted(),
        );
        let bw = (kit::text_width(p, tr.empty_restore_layout, t::sans(14.0)) + 32.0).max(170.0);
        let b = egui::Rect::from_center_size(c + vec2(0.0, 34.0), vec2(bw, kit::CONTROL_H));
        let r = ui.interact(b, ui.id().with("restore-layout"), Sense::click());
        kit::paint_button(
            ui,
            b,
            &r,
            kit::Kind::Normal,
            true,
            tr.empty_restore_layout,
            |p, face, ink| {
                p.text(
                    face.center(),
                    Align2::CENTER_CENTER,
                    tr.empty_restore_layout,
                    t::sans(14.0),
                    ink,
                );
            },
        );
        if r.clicked() {
            self.win(Cmd::Reset);
        }
    }

    /// While files hover over the window, say what a drop will do.
    pub(super) fn drop_overlay(&self, ctx: &egui::Context) {
        let tr = self.tr();
        let names: Vec<String> = ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .filter_map(|f| {
                    f.path
                        .as_ref()
                        .and_then(|p| p.extension())
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                })
                .collect()
        });
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let text = match names.first().map(String::as_str) {
            Some("dwp") => {
                crate::i18n::fill(tr.drop_dwp_into, &[("target", &self.drop_target_name())])
            }
            Some("wav" | "flac" | "ogg" | "mp3" | "m4a" | "aac" | "aif" | "aiff") => {
                let hover_pos = ctx.input(|i| i.pointer.latest_pos());
                let on_playlist = hover_pos
                    .and_then(|pos| self.playlist_drop.map(|(r, ..)| r.contains(pos)))
                    .unwrap_or(false)
                    || matches!(self.focus, Some(Tab::Playlist))
                    || (self.playlist_drop.is_some()
                        && !matches!(
                            self.focus,
                            Some(Tab::Instrument { id }) | Some(Tab::Roll { instrument: id })
                                if self.is_sampler(id)
                        ));
                if on_playlist {
                    tr.drop_audio_clip_playlist.to_string()
                } else {
                    crate::i18n::fill(tr.drop_sample_into, &[("target", &self.drop_target_name())])
                }
            }
            Some("kfxl") => tr.drop_open_project.to_string(),
            Some("flp") => tr.drop_import_flp.to_string(),
            // Where it lands depends on the row under the pointer at the drop.
            Some("mid" | "midi") => tr.drop_midi_notes.to_string(),
            _ => tr.drop_any_file.to_string(),
        };
        let screen = ctx.screen_rect();
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drop"),
        ));
        p.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(140));
        let b = egui::Rect::from_center_size(
            screen.center(),
            vec2(kit::text_width(&p, &text, t::medium(15.0)) + 48.0, 56.0),
        );
        kit::control(&p, b, 10.0, 0.0, false);
        p.text(
            b.center() - vec2(0.0, 1.0),
            Align2::CENTER_CENTER,
            text,
            t::medium(15.0),
            t::text(),
        );
    }

    pub(super) fn capture_frame(&mut self, ctx: &egui::Context) {
        let Some((path, frame)) = &mut self.capture else {
            return;
        };
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = shot {
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            match image::save_buffer(
                &*path,
                &bytes,
                image.size[0] as u32,
                image.size[1] as u32,
                image::ColorType::Rgba8,
            ) {
                Ok(()) => eprintln!(
                    "Captured {}x{} to {}",
                    image.size[0],
                    image.size[1],
                    path.display()
                ),
                Err(e) => eprintln!("Capture failed: {e}"),
            }
            // The capture's own close is not a person leaving unsaved work.
            self.quit_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if *frame >= 20
            && *frame != u32::MAX
            && std::env::var("KFXL_CAPTURE_AFTER_MS")
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .is_none_or(|ms| ctx.input(|i| i.time) * 1000.0 >= ms)
        {
            *frame = u32::MAX - 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        *frame = frame.saturating_add(1);
    }

    /// Stretched sampler zones: start what is stale on a worker, install
    /// what is made (if the zone still asks for it).
    pub(super) fn poll_stretch(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        while let Ok((inst, zone, made)) = self.stretch_jobs.1.try_recv() {
            self.stretch_busy.remove(&made.key);
            changed |= keyframexl::sampler::install_stretch(&mut self.song, inst, zone, made);
        }
        if changed {
            self.publish();
        }
        let tempo = self.song.tempo;
        for (inst, zi) in keyframexl::sampler::stale_stretches(&self.song) {
            let Some(zone) = self.song.instrument(inst).and_then(|i| match &i.kind {
                keyframexl::sequence::InstrumentKind::Sampler { preset: Some(p) } => {
                    p.zones.get(zi).cloned()
                }
                _ => None,
            }) else {
                continue;
            };
            let Some(key) = zone.stretch_key(tempo) else {
                continue;
            };
            if !self.stretch_busy.insert(key) {
                continue;
            }
            let tx = self.stretch_jobs.0.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                if let Some(made) = zone.render_stretch(tempo) {
                    let _ = tx.send((inst, zi, made));
                    ctx.request_repaint();
                }
            });
        }
    }
}
