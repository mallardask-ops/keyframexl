//! Piano roll header: toolbar, channel row, scrollbars and wheel zoom/scroll.

use super::*;
use crate::theme as t;
use crate::ui::{App, Slot, Snap, Tab, Tone, Tool, kit};
use eframe::egui::{self, Align2, CursorIcon, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use keyframexl::sequence::{BAR, STEP, Tick};

impl App {
    /// The bar between the grid and the event lane: drag to size the lane,
    /// down to nothing; double-click folds or opens it.
    pub(super) fn lane_splitter(
        ui: &Ui,
        p: &egui::Painter,
        split: Rect,
        bottom: f32,
        lane_h: f32,
        key: egui::Id,
        target: &str,
    ) {
        let tr = crate::i18n::ctx_tr(ui.ctx());
        let r = ui
            .interact(split, key.with("split"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeVertical);
        let hot = r.hovered() || r.dragged();
        let c = split.center();
        p.line_segment(
            [c - vec2(16.0, 0.0), c + vec2(16.0, 0.0)],
            Stroke::new(2.0_f32, if hot { t::text() } else { t::strong() }),
        );
        if lane_h <= 0.0 {
            kit::caps(
                p,
                pos2(split.left() + 8.0, c.y),
                Align2::LEFT_CENTER,
                &format!("{target}  ▴"),
                10.0,
                if hot { t::text() } else { t::faint() },
            );
        }
        let r = r.on_hover_text(if lane_h > 0.0 {
            tr.roll_lane_fold_tip
        } else {
            tr.roll_lane_open_tip
        });
        if r.double_clicked() {
            let open = if lane_h > 0.0 { 0.0 } else { LANE_H };
            ui.data_mut(|d| d.insert_temp(key, open));
        } else if r.dragged()
            && let Some(q) = r.interact_pointer_pos()
        {
            let h = bottom - q.y - SPLIT_H / 2.0;
            // Below the smallest lane it folds away.
            let h = if h < LANE_MIN * 0.6 {
                0.0
            } else {
                h.max(LANE_MIN)
            };
            ui.data_mut(|d| d.insert_temp(key, h));
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn roll_header(
        &mut self,
        ui: &mut Ui,
        sub: &str,
        channels: &[(u64, String)],
        iname: &str,
    ) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum BatchNoteDialog {
            Strum,
            Arpeggiate,
            Randomize,
            Flip,
            Limit,
        }
        impl BatchNoteDialog {
            fn from_capture(name: &str) -> Option<Self> {
                match name {
                    "Strum" => Some(Self::Strum),
                    "Arpeggiate" => Some(Self::Arpeggiate),
                    "Randomize" => Some(Self::Randomize),
                    "Flip" => Some(Self::Flip),
                    "Limit" => Some(Self::Limit),
                    _ => None,
                }
            }
            fn title(self, tr: &crate::i18n::Strings) -> &'static str {
                match self {
                    Self::Strum => tr.roll_tool_strum,
                    Self::Arpeggiate => tr.roll_tool_arpeggiate,
                    Self::Randomize => tr.roll_tool_randomize,
                    Self::Flip => tr.roll_tool_flip,
                    Self::Limit => tr.roll_tool_limit,
                }
            }
        }
        #[derive(Clone, Copy)]
        enum RollAction {
            SelectAll,
            Deselect,
            Copy,
            Cut,
            Paste,
            Duplicate,
            Delete,
            QuickQuantize,
            Quantize,
            QuickLegato,
            Chop,
            Glue,
            Batch(BatchNoteDialog),
            RiffMachine,
            MuteUnmute,
            PortaToggle,
            OctaveUp,
            OctaveDown,
            Lyrics,
        }

        let tr = self.tr();
        let tab = Tab::Roll {
            instrument: self.roll_inst,
        };
        let has_sel = self.has_roll_selection();
        let has_clip = self.has_note_or_slide_clip();
        let mut action: Option<RollAction> = None;
        App::panel_header(ui, sub, |ui, slot| {
            if slot == Slot::Menu {
                ui.menu_button(tr.menu_edit, |ui| {
                    kit::menu_style(ui);
                    for (act, label, key, needs) in [
                        (
                            RollAction::SelectAll,
                            tr.roll_edit_select_all,
                            "Ctrl+A",
                            false,
                        ),
                        (RollAction::Deselect, tr.roll_edit_deselect, "Ctrl+D", true),
                        (RollAction::Copy, tr.roll_edit_copy, "Ctrl+C", true),
                        (RollAction::Cut, tr.roll_edit_cut, "Ctrl+X", true),
                        (RollAction::Paste, tr.roll_edit_paste, "Ctrl+V", false),
                        (
                            RollAction::Duplicate,
                            tr.roll_edit_duplicate,
                            "Ctrl+B",
                            true,
                        ),
                        (RollAction::Delete, tr.pl_delete, "Del", true),
                    ] {
                        let enabled = match act {
                            RollAction::Paste => has_clip,
                            _ => !needs || has_sel,
                        };
                        if ui
                            .add_enabled(enabled, egui::Button::new(label).shortcut_text(key))
                            .clicked()
                        {
                            action = Some(act);
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button(tr.menu_tools, |ui| {
                    kit::menu_style(ui);
                    for (act, label, key) in [
                        (
                            RollAction::QuickQuantize,
                            tr.roll_tool_quick_quantize,
                            "Ctrl+Q",
                        ),
                        (RollAction::Quantize, tr.roll_tool_quantize, "Alt+Q"),
                        (RollAction::QuickLegato, tr.roll_tool_quick_legato, "Ctrl+L"),
                        (RollAction::Chop, tr.roll_tool_chop, "Ctrl+U"),
                        (RollAction::Glue, tr.roll_tool_glue, "Ctrl+G"),
                        (
                            RollAction::Batch(BatchNoteDialog::Strum),
                            tr.roll_tool_strum,
                            "",
                        ),
                        (
                            RollAction::Batch(BatchNoteDialog::Arpeggiate),
                            tr.roll_tool_arpeggiate,
                            "",
                        ),
                        (RollAction::RiffMachine, tr.tools_riff_machine, "Alt+E"),
                        (
                            RollAction::Batch(BatchNoteDialog::Randomize),
                            tr.roll_tool_randomize,
                            "",
                        ),
                        (
                            RollAction::Batch(BatchNoteDialog::Flip),
                            tr.roll_tool_flip,
                            "",
                        ),
                        (
                            RollAction::Batch(BatchNoteDialog::Limit),
                            tr.roll_tool_limit,
                            "",
                        ),
                        (RollAction::MuteUnmute, tr.roll_tool_mute_unmute, ""),
                        (RollAction::PortaToggle, tr.roll_tool_porta_toggle, ""),
                        (RollAction::OctaveUp, tr.roll_tool_octave_up, "Ctrl+↑"),
                        (RollAction::OctaveDown, tr.roll_tool_octave_down, "Ctrl+↓"),
                    ] {
                        if ui
                            .add(egui::Button::new(label).shortcut_text(key))
                            .clicked()
                        {
                            action = Some(act);
                            ui.close_menu();
                        }
                    }
                    if self.is_vocal(self.roll_inst) {
                        ui.separator();
                        if ui
                            .add(egui::Button::new(tr.roll_tool_lyrics).shortcut_text(""))
                            .on_hover_text(tr.roll_tool_lyrics_tip)
                            .clicked()
                        {
                            action = Some(RollAction::Lyrics);
                            ui.close_menu();
                        }
                    }
                    ui.separator();
                    let r = ui.add(egui::Button::new(tr.roll_porta_new).selected(self.porta_new));
                    if r.on_hover_text(tr.roll_porta_new_tip).clicked() {
                        self.porta_new = !self.porta_new;
                        ui.close_menu();
                    }
                });
                ui.menu_button(tr.roll_menu_scale, |ui| {
                    kit::menu_style(ui);
                    use keyframexl::scale::{Kind, ROOTS, Scale};
                    if ui
                        .selectable_label(self.roll_scale.is_none(), tr.roll_scale_off)
                        .clicked()
                    {
                        self.roll_scale = None;
                        ui.close_menu();
                    }
                    ui.separator();
                    let cur = self.roll_scale.unwrap_or(Scale {
                        root: 0,
                        kind: Kind::Major,
                    });
                    kit::menu_header(
                        ui,
                        egui::RichText::new(tr.roll_scale_root)
                            .font(t::sans(11.0))
                            .color(t::faint()),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.set_max_width(220.0);
                        for (i, r) in ROOTS.iter().enumerate() {
                            if ui
                                .selectable_label(
                                    self.roll_scale.is_some() && cur.root == i as u8,
                                    *r,
                                )
                                .clicked()
                            {
                                self.roll_scale = Some(Scale {
                                    root: i as u8,
                                    ..cur
                                });
                            }
                        }
                    });
                    ui.separator();
                    for k in Kind::ALL {
                        if ui
                            .selectable_label(
                                self.roll_scale.is_some_and(|s| s.kind == k),
                                tr.scale_kind_label(k),
                            )
                            .clicked()
                        {
                            self.roll_scale = Some(Scale { kind: k, ..cur });
                            ui.close_menu();
                        }
                    }
                    ui.separator();
                    let r = ui.add_enabled(
                        self.roll_scale.is_some(),
                        egui::Button::new(tr.roll_scale_snap).selected(self.scale_snap),
                    );
                    if r.on_hover_text(tr.roll_scale_snap_tip).clicked() {
                        self.scale_snap = !self.scale_snap;
                        ui.close_menu();
                    }
                });
                ui.menu_button(tr.roll_menu_snap, |ui| {
                    kit::menu_style(ui);
                    for s in Snap::ALL {
                        if ui
                            .selectable_label(self.snap == s, tr.snap_label(s))
                            .clicked()
                        {
                            self.snap = s;
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button(tr.roll_menu_tool, |ui| {
                    kit::menu_style(ui);
                    for tl in Tool::ALL {
                        let r = ui.add(
                            egui::Button::new(tr.tool_label(tl))
                                .selected(self.tool == tl)
                                .shortcut_text(format!("{:?}", tl.key())),
                        );
                        if r.on_hover_text(tr.tool_hint(tl)).clicked() {
                            self.tool = tl;
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button(tr.roll_menu_note_color, |ui| {
                    kit::menu_style(ui);
                    for c in 0u8..(NOTE_COLOR_COUNT as u8) {
                        let name = tr.note_color_name(c);
                        let (r, resp) = ui.allocate_exact_size(vec2(160.0, 22.0), Sense::click());
                        let (top, _, _) = note_colors(c);
                        ui.painter().rect_filled(
                            Rect::from_center_size(
                                pos2(r.left() + 12.0, r.center().y),
                                vec2(14.0, 10.0),
                            ),
                            3.0,
                            top,
                        );
                        let ink = if self.note_color == c {
                            t::text()
                        } else {
                            t::muted()
                        };
                        ui.painter().text(
                            pos2(r.left() + kit::MENU_PAD.x, r.center().y),
                            Align2::LEFT_CENTER,
                            name,
                            t::sans(13.0),
                            ink,
                        );
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 3.0, t::hi());
                        }
                        if resp.clicked() {
                            self.set_note_color(c);
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button(tr.roll_menu_target_ch, |ui| {
                    kit::menu_style(ui);
                    for (id, name) in channels {
                        if ui.selectable_label(self.roll_inst == *id, name).clicked() {
                            self.roll_inst = *id;
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button(tr.roll_menu_target_ctrl, |ui| {
                    kit::menu_style(ui);
                    for lt in LaneTarget::ALL {
                        if ui
                            .selectable_label(self.lane_target == lt, tr.lane_target_label(lt))
                            .clicked()
                        {
                            self.lane_target = lt;
                            ui.close_menu();
                        }
                    }
                });
                if kit::menu_check(ui, self.ghosts, tr.roll_ghost_notes, "Alt+V")
                    .on_hover_text(tr.roll_ghost_notes_tip)
                    .clicked()
                {
                    self.ghosts = !self.ghosts;
                    ui.close_menu();
                }
                if ui.button(tr.roll_fit_pattern).clicked() {
                    if let Some(v) = self.roll_view.get_mut(&self.roll_inst) {
                        v.cell = 0.0;
                        v.x0 = 0.0;
                    }
                    ui.close_menu();
                }
                self.window_menu_tail(ui, tab.clone());
                return;
            }
            let mut vel = self.velocity as f64;
            let (_, _, changed) = kit::knob(
                ui,
                &kit::Knob {
                    label: tr.roll_vel_label,
                    color: t::enc_white(),
                    min: 1.0,
                    max: 127.0,
                    default: 100.0,
                    log: false,
                    fmt: &|v| format!("{v:.0}"),
                    hint: tr.roll_vel_hint,
                },
                &mut vel,
            );
            if changed {
                self.velocity = vel.round() as u8;
            }
            ui.add_space(4.0);
            // FL: the tool icons sit in the toolbar, one click each.
            ui.spacing_mut().item_spacing.x = 2.0;
            // The toolbar fills right to left: reversed, they read Draw … Slide.
            for tl in Tool::ALL.into_iter().rev() {
                let on = self.tool == tl;
                let kind = if on {
                    kit::Kind::Normal
                } else {
                    kit::Kind::Ghost
                };
                let tl_label = tr.tool_label(tl);
                let r = kit::button_sized(
                    ui,
                    vec2(28.0, kit::TOOL_H),
                    kind,
                    true,
                    tl_label,
                    |p, face, ink| {
                        tool_icon(p, face.center(), tl, if on { t::text() } else { ink });
                        if on {
                            p.line_segment(
                                [
                                    pos2(face.left() + 7.0, face.bottom() - 2.0),
                                    pos2(face.right() - 7.0, face.bottom() - 2.0),
                                ],
                                Stroke::new(1.5_f32, t::text()),
                            );
                        }
                    },
                );
                if kit::tip(
                    r,
                    format!("{tl_label}  {:?}\n{}", tl.key(), tr.tool_hint(tl)),
                )
                .clicked()
                {
                    self.tool = tl;
                }
            }
            ui.spacing_mut().item_spacing.x = 8.0;
            if channels.len() > 1 {
                ui.add_space(4.0);
                let mut pick = None;
                kit::dropdown(ui, "roll-channel", iname, 150.0, |ui| {
                    for (id, name) in channels {
                        if ui.selectable_label(self.roll_inst == *id, name).clicked() {
                            pick = Some(*id);
                        }
                    }
                })
                .on_hover_text(tr.roll_channel_tip);
                if let Some(id) = pick {
                    self.roll_inst = id;
                }
            }
        });
        match action {
            Some(RollAction::SelectAll) => self.select_all_notes(),
            Some(RollAction::Deselect) => self.clear_roll_sel(),
            Some(RollAction::Copy) => self.copy_notes(false),
            Some(RollAction::Cut) => self.copy_notes(true),
            Some(RollAction::Paste) => self.paste_notes(),
            Some(RollAction::Duplicate) => self.duplicate_notes(),
            Some(RollAction::Lyrics) => self.lyrics_dialog = Some(String::new()),
            Some(RollAction::Delete) => self.delete_selected_notes(),
            Some(RollAction::QuickQuantize) => self.quantize_notes(),
            Some(RollAction::Quantize) => self.open_quantize(ui.ctx()),
            Some(RollAction::RiffMachine) => self.open_riff(self.roll_inst),
            Some(RollAction::QuickLegato) => self.legato_notes(),
            Some(RollAction::Chop) => self.chop_notes(),
            Some(RollAction::Glue) => self.glue_notes(),
            Some(RollAction::Batch(dlg)) => {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("batch-note-dialog"), dlg));
            }
            Some(RollAction::MuteUnmute) => self.mute_notes(),
            Some(RollAction::PortaToggle) => self.porta_notes(),
            Some(RollAction::OctaveUp) => self.nudge_notes(0, 12, 0),
            Some(RollAction::OctaveDown) => self.nudge_notes(0, -12, 0),
            None => {}
        }
        self.flush_clip_sync(ui.ctx());
        let dialog_id = egui::Id::new("batch-note-dialog");
        // Captures: KFXL_CAPTURE_NOTE_DIALOG=Strum (etc.) opens that dialog once.
        static CAPTURE_DIALOG: std::sync::Once = std::sync::Once::new();
        if let Ok(name) = std::env::var("KFXL_CAPTURE_NOTE_DIALOG")
            && let Some(dlg) = BatchNoteDialog::from_capture(&name)
        {
            CAPTURE_DIALOG.call_once(|| {
                ui.ctx().data_mut(|d| d.insert_temp(dialog_id, dlg));
            });
        }
        let dialog: Option<BatchNoteDialog> = ui.ctx().data(|d| d.get_temp(dialog_id));
        if let Some(dialog) = dialog {
            let params_id = egui::Id::new("batch-note-params");
            let mut params: (i64, i64, i64, i64, i32, u64) =
                ui.ctx().data(|d| d.get_temp(params_id)).unwrap_or_else(|| {
                    if dialog == BatchNoteDialog::Limit {
                        (1, 127, 0, 127, 0, 1)
                    } else {
                        (30, 10, 1, 127, 0, 1)
                    }
                });
            let mut apply = false;
            let mut open = true;
            let mut cancel = false;
            let steps_unit = tr.roll_steps_unit;
            egui::Window::new(dialog.title(tr))
                .id(egui::Id::new("batch-note-window"))
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .anchor(Align2::CENTER_TOP, vec2(0.0, 140.0))
                .show(ui.ctx(), |ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
                    let note = match dialog {
                        BatchNoteDialog::Strum => tr.roll_batch_strum_desc,
                        BatchNoteDialog::Arpeggiate => tr.roll_batch_arp_desc,
                        BatchNoteDialog::Randomize => tr.roll_batch_rand_desc,
                        BatchNoteDialog::Flip => tr.roll_batch_flip_desc,
                        BatchNoteDialog::Limit => tr.roll_batch_limit_desc,
                    };
                    ui.label(
                        egui::RichText::new(note)
                            .font(t::sans(12.0))
                            .color(t::faint()),
                    );
                    // 480 ticks = one beat (PPQ 480), 120 = one step.
                    let ticks = |ui: &mut Ui, v: &mut i64, max: i64| {
                        kit::drag_value(
                            ui,
                            egui::DragValue::new(v)
                                .range(0..=max)
                                .speed(5.0)
                                .custom_formatter(|x, _| {
                                    format!("{:.2} {steps_unit}", x / STEP as f64)
                                })
                                .custom_parser(|s| {
                                    s.trim()
                                        .trim_end_matches(steps_unit)
                                        .trim_end_matches("steps")
                                        .trim()
                                        .parse::<f64>()
                                        .ok()
                                        .map(|x| x * STEP as f64)
                                }),
                        );
                    };
                    egui::Grid::new("batch-note-grid")
                        .num_columns(2)
                        .spacing(vec2(14.0, 8.0))
                        .show(ui, |ui| {
                            let label = |ui: &mut Ui, s: &str| {
                                ui.label(
                                    egui::RichText::new(s).font(t::sans(13.0)).color(t::text()),
                                );
                            };
                            match dialog {
                                BatchNoteDialog::Strum | BatchNoteDialog::Arpeggiate => {
                                    label(
                                        ui,
                                        if dialog == BatchNoteDialog::Strum {
                                            tr.roll_delay_per_note
                                        } else {
                                            tr.roll_note_length
                                        },
                                    );
                                    ticks(ui, &mut params.0, 3840);
                                    ui.end_row();
                                    label(ui, tr.roll_direction);
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(&mut params.4, 0, tr.roll_dir_up);
                                        ui.selectable_value(&mut params.4, 1, tr.roll_dir_down);
                                        if dialog == BatchNoteDialog::Arpeggiate {
                                            ui.selectable_value(
                                                &mut params.4,
                                                2,
                                                tr.roll_dir_up_down,
                                            );
                                        }
                                    });
                                    ui.end_row();
                                }
                                BatchNoteDialog::Randomize => {
                                    label(ui, tr.roll_start_pm);
                                    ticks(ui, &mut params.0, 3840);
                                    ui.end_row();
                                    label(ui, tr.roll_vel_pm);
                                    kit::drag_value(
                                        ui,
                                        egui::DragValue::new(&mut params.1).range(0..=127),
                                    );
                                    ui.end_row();
                                    label(ui, tr.rack_humanize_seed);
                                    kit::drag_value(ui, egui::DragValue::new(&mut params.5));
                                    ui.end_row();
                                }
                                BatchNoteDialog::Flip => {
                                    label(ui, tr.roll_flip_axis);
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(
                                            &mut params.4,
                                            0,
                                            tr.roll_flip_vertical,
                                        );
                                        ui.selectable_value(
                                            &mut params.4,
                                            1,
                                            tr.roll_flip_horizontal,
                                        );
                                    });
                                    ui.end_row();
                                }
                                BatchNoteDialog::Limit => {
                                    label(ui, tr.roll_vel_label);
                                    ui.horizontal(|ui| {
                                        kit::drag_value(
                                            ui,
                                            egui::DragValue::new(&mut params.0).range(1..=127),
                                        );
                                        ui.label(tr.roll_range_to);
                                        kit::drag_value(
                                            ui,
                                            egui::DragValue::new(&mut params.1).range(1..=127),
                                        );
                                    });
                                    ui.end_row();
                                    label(ui, tr.roll_pitch);
                                    ui.horizontal(|ui| {
                                        kit::drag_value(
                                            ui,
                                            egui::DragValue::new(&mut params.2)
                                                .range(0..=127)
                                                .custom_formatter(|x, _| note_name(x as u8)),
                                        );
                                        ui.label(tr.roll_range_to);
                                        kit::drag_value(
                                            ui,
                                            egui::DragValue::new(&mut params.3)
                                                .range(0..=127)
                                                .custom_formatter(|x, _| note_name(x as u8)),
                                        );
                                    });
                                    ui.end_row();
                                }
                            }
                        });
                    let applies = if self.roll_sel.is_empty() {
                        tr.roll_batch_applies_all
                    } else {
                        tr.roll_batch_applies_sel
                    };
                    ui.label(
                        egui::RichText::new(applies)
                            .font(t::sans(12.0))
                            .color(t::faint()),
                    );
                    ui.horizontal(|ui| {
                        if kit::button(ui, tr.common_apply, kit::Kind::Primary, true).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            apply = true;
                        }
                        if kit::button(ui, tr.common_cancel, kit::Kind::Normal, true).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            cancel = true;
                        }
                    });
                });
            if cancel {
                open = false;
            }
            ui.ctx().data_mut(|d| d.insert_temp(params_id, params));
            if apply {
                use keyframexl::note_ops::{self, ArpDirection};
                let mut notes = self.target_notes();
                if !notes.is_empty() {
                    self.checkpoint();
                    match dialog {
                        BatchNoteDialog::Strum => {
                            note_ops::strum(&mut notes, params.0, params.4 == 1)
                        }
                        BatchNoteDialog::Randomize => {
                            note_ops::randomize(&mut notes, params.1 as u8, params.0, params.5)
                        }
                        BatchNoteDialog::Flip => note_ops::flip(&mut notes, params.4 == 0),
                        BatchNoteDialog::Limit => note_ops::limit(
                            &mut notes,
                            (params.0 as u8, params.1 as u8),
                            (params.2 as u8, params.3 as u8),
                        ),
                        BatchNoteDialog::Arpeggiate => {
                            let direction = match params.4 {
                                1 => ArpDirection::Down,
                                2 => ArpDirection::UpDown,
                                _ => ArpDirection::Up,
                            };
                            let result = note_ops::arpeggiate(&notes, params.0, direction);
                            let ids: Vec<_> = notes.iter().map(|n| n.id).collect();
                            self.pattern_mut().notes.retain(|n| !ids.contains(&n.id));
                            let selected = !self.roll_sel.is_empty();
                            let pid = self.selected;
                            let new_ids: Vec<_> = result
                                .into_iter()
                                .map(|n| self.song.add_note(pid, n))
                                .collect();
                            if selected {
                                self.roll_sel = new_ids;
                            }
                            notes.clear();
                        }
                    }
                    self.put_notes(&notes);
                    self.fit_pattern();
                    self.publish();
                    let msg = crate::i18n::fill(
                        tr.roll_batch_applied,
                        &[("name", dialog.title(tr).trim_end_matches('…'))],
                    );
                    self.say(Tone::Quiet, msg);
                } else {
                    self.say(Tone::Quiet, tr.roll_batch_no_notes);
                }
                open = false;
            }
            if !open {
                ui.ctx().data_mut(|d| {
                    d.remove::<BatchNoteDialog>(dialog_id);
                    d.remove::<(i64, i64, i64, i64, i32, u64)>(params_id);
                });
            }
        }
    }

    /// Wheel: pitch, Shift = time, Ctrl = time zoom at the pointer, Alt = row height.
    /// Real scrollbars (FL): pitch on the right edge of the grid, time along
    /// the bottom. Drag the thumb; click the track to page.
    pub(super) fn roll_scrollbars(
        &mut self,
        ui: &mut Ui,
        p: &egui::Painter,
        g: &Geom,
        plen: Tick,
    ) -> bool {
        let me = self.roll_inst;
        let Some(mut v) = self.roll_view.get(&me).copied() else {
            return false;
        };
        let mut busy = false;
        let bar = |ui: &mut Ui, track: Rect, thumb: Rect, id: &str| -> (egui::Response, f32) {
            let r = ui.interact(track, ui.id().with(id), Sense::click_and_drag());
            let lit = r.hovered() || r.dragged();
            p.rect_filled(
                track,
                3.0,
                t::sunken().gamma_multiply(if lit { 1.0 } else { 0.6 }),
            );
            p.rect_filled(
                thumb,
                3.0,
                if lit {
                    t::strong()
                } else {
                    t::strong().gamma_multiply(0.55)
                },
            );
            let page = r
                .clicked()
                .then(|| r.interact_pointer_pos())
                .flatten()
                .map(|q| {
                    if thumb.contains(q) {
                        0.0
                    } else if q.y < thumb.top() || q.x < thumb.left() {
                        -1.0
                    } else {
                        1.0
                    }
                })
                .unwrap_or(0.0);
            (r, page)
        };
        // Pitch.
        let total = (HIGHEST - LOWEST + 1) as f32;
        let shown = (g.top - g.bottom + 1) as f32;
        if shown < total {
            let track = Rect::from_min_max(
                pos2(g.grid.right() - 9.0, g.grid.top() + 2.0),
                pos2(g.grid.right() - 2.0, g.grid.bottom() - 11.0),
            );
            let t0 = (HIGHEST as f32 - v.top) / total;
            let thumb = Rect::from_min_max(
                pos2(track.left(), track.top() + t0 * track.height()),
                pos2(
                    track.right(),
                    track.top() + ((t0 + shown / total) * track.height()).min(track.height()),
                ),
            );
            let (r, page) = bar(ui, track, thumb, "roll-vscroll");
            if r.hovered() || r.dragged() || r.clicked() {
                busy = true;
            }
            if r.dragged() {
                v.top -= r.drag_delta().y / track.height() * total;
            }
            v.top -= page * shown;
            v.top = v.top.clamp(LOWEST as f32 + shown - 1.0, HIGHEST as f32);
        }
        // Time.
        let span = (plen + 2 * BAR) as f32;
        let view = g.grid.width() / v.cell * STEP as f32;
        if view < span {
            let track = Rect::from_min_max(
                pos2(g.grid.left() + 2.0, g.grid.bottom() - 9.0),
                pos2(g.grid.right() - 11.0, g.grid.bottom() - 2.0),
            );
            let t0 = v.x0 / span;
            let thumb = Rect::from_min_max(
                pos2(track.left() + t0 * track.width(), track.top()),
                pos2(
                    (track.left() + (t0 + view / span) * track.width()).min(track.right()),
                    track.bottom(),
                ),
            );
            let (r, page) = bar(ui, track, thumb, "roll-hscroll");
            if r.hovered() || r.dragged() || r.clicked() {
                busy = true;
            }
            if r.dragged() {
                v.x0 += r.drag_delta().x / track.width() * span;
            }
            v.x0 += page * view;
            v.x0 = v.x0.clamp(0.0, (span - view).max(0.0));
        }
        self.roll_view.insert(me, v);
        busy
    }

    pub(super) fn roll_wheel(
        &mut self,
        ui: &mut Ui,
        v: &mut RollView,
        pre_g: &Geom,
        grid_left: f32,
        grid_top: f32,
    ) {
        let (d, m, at, zoom) = ui.input_mut(|i| {
            let raw = i.raw_scroll_delta;
            let smooth = i.smooth_scroll_delta;
            let pick = |r: f32, s: f32| if r != 0.0 { r } else { s };
            let d = egui::Vec2::new(pick(raw.x, smooth.x), pick(raw.y, smooth.y));
            i.smooth_scroll_delta = egui::Vec2::ZERO;
            i.raw_scroll_delta = egui::Vec2::ZERO;
            (d, i.modifiers, i.pointer.hover_pos(), i.zoom_delta())
        });
        if d == egui::Vec2::ZERO && zoom == 1.0 {
            return;
        }
        // Hovering a note + plain mouse wheel adjusts its velocity instead of scrolling.
        if !m.command
            && !m.shift
            && !m.alt
            && zoom == 1.0
            && d.y != 0.0
            && let Some(q) = at
            && let Some(hit) = self.note_at(pre_g, q)
        {
            let delta = if d.y > 0.0 {
                (d.y / 10.0).ceil().clamp(1.0, 12.0) as i16
            } else {
                (d.y / 10.0).floor().clamp(-12.0, -1.0) as i16
            };
            let wheel_key = ui.id().with("roll-vel-wheel");
            let now = ui.input(|i| i.time);
            let prev: Option<(u64, f64)> = ui.data(|d| d.get_temp(wheel_key));
            if prev.is_none_or(|(id, t)| id != hit.id || now - t > 0.6) {
                self.checkpoint();
            }
            ui.data_mut(|d| d.insert_temp(wheel_key, (hit.id, now)));
            let targets: Vec<u64> = if self.roll_sel.len() > 1 && self.roll_sel.contains(&hit.id) {
                self.roll_sel.clone()
            } else {
                vec![hit.id]
            };
            let mut shown_vel = hit.velocity;
            for id in targets {
                if let Some(n) = self.note_mut(id) {
                    n.velocity = (n.velocity as i16 + delta).clamp(1, 127) as u8;
                    if id == hit.id {
                        shown_vel = n.velocity;
                    }
                }
            }
            self.velocity = shown_vel;
            self.publish();
            let tr = self.tr();
            let msg = crate::i18n::fill(
                tr.roll_lane_set_status,
                &[
                    ("note", &note_name(hit.pitch)),
                    ("pos", &bar_pos(hit.start)),
                    ("label", tr.lane_target_label(LaneTarget::Velocity)),
                    ("val", &shown_vel.to_string()),
                ],
            );
            self.say(Tone::Quiet, msg);
            ui.ctx().request_repaint();
            return;
        }
        if m.command || zoom != 1.0 {
            let f = if zoom != 1.0 {
                zoom
            } else {
                (1.0 + d.y * 0.004).clamp(0.5, 2.0)
            };
            let px = at.map(|p| p.x - grid_left).unwrap_or(0.0).max(0.0);
            let t_at = v.x0 + px / v.cell * STEP as f32;
            v.cell = (v.cell * f).clamp(CELL_MIN, CELL_MAX);
            v.x0 = (t_at - px / v.cell * STEP as f32).max(0.0);
            ui.ctx().request_repaint();
        } else if m.alt {
            // Taller or shorter rows; the pitch under the pointer stays under it.
            let dy = d.y + d.x;
            if dy != 0.0 {
                let old = v.row;
                v.row = (v.row * (1.0 + dy * 0.003).clamp(0.8, 1.25)).clamp(ROW_MIN, ROW_MAX);
                if let Some(py) = at.map(|p| p.y - grid_top) {
                    v.top += py / v.row - py / old;
                }
                ui.ctx().request_repaint();
            }
        } else {
            let (dy, dx) = if m.shift {
                (0.0, d.y + d.x)
            } else {
                (d.y, d.x)
            };
            v.top += dy / v.row;
            v.x0 -= dx / v.cell * STEP as f32;
        }
    }
}

/// Toolbar icon for a piano roll tool, drawn at `c` (about 14 px).
fn tool_icon(p: &egui::Painter, c: Pos2, tool: Tool, col: egui::Color32) {
    let st = Stroke::new(1.5_f32, col);
    match tool {
        Tool::Draw => {
            // Pencil.
            p.line_segment(
                [c + vec2(-5.0, 5.0), c + vec2(4.0, -4.0)],
                Stroke::new(3.0_f32, col),
            );
            p.line_segment([c + vec2(-6.0, 6.0), c + vec2(-4.5, 4.5)], st);
        }
        Tool::Paint => {
            // Paintbrush: angled handle, ferrule, and tapered bristle tip.
            p.line_segment(
                [c + vec2(0.0, 0.0), c + vec2(5.5, -5.5)],
                Stroke::new(2.2_f32, col),
            );
            p.add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-1.5, -0.5),
                    c + vec2(0.5, 1.5),
                    c + vec2(-2.5, 5.0),
                    c + vec2(-5.5, 5.5),
                    c + vec2(-5.0, 2.5),
                ],
                col,
                Stroke::NONE,
            ));
        }
        Tool::Delete => {
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], st);
            p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], st);
        }
        Tool::Mute => {
            p.circle_stroke(c, 5.5, st);
            p.line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], st);
        }
        Tool::Slice => {
            // Knife edge through a note.
            p.rect_stroke(
                Rect::from_center_size(c, vec2(12.0, 6.0)),
                1.5,
                st,
                egui::StrokeKind::Inside,
            );
            p.line_segment([c + vec2(1.0, -7.0), c + vec2(-1.0, 7.0)], st);
        }
        Tool::Select => {
            let r = Rect::from_center_size(c, vec2(12.0, 10.0));
            for (a, b) in [
                (r.left_top(), r.right_top()),
                (r.right_top(), r.right_bottom()),
                (r.right_bottom(), r.left_bottom()),
                (r.left_bottom(), r.left_top()),
            ] {
                p.add(egui::Shape::dashed_line(&[a, b], st, 2.0, 2.0));
            }
        }
        Tool::Zoom => {
            p.circle_stroke(c + vec2(-1.5, -1.5), 4.0, st);
            p.line_segment(
                [c + vec2(1.5, 1.5), c + vec2(5.5, 5.5)],
                Stroke::new(2.0_f32, col),
            );
        }
        Tool::Slide => {
            // A note with a rising arrow (glide).
            p.line_segment([c + vec2(-5.0, 4.0), c + vec2(4.0, -4.0)], st);
            p.add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(5.5, -5.5),
                    c + vec2(0.5, -4.5),
                    c + vec2(4.5, -0.5),
                ],
                col,
                Stroke::NONE,
            ));
        }
    }
}
