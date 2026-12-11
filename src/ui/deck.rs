//! Deck: the instrument's top plate under the main menu. Row 1: transport
//! keys, Pattern/Song, the LCD (position, tempo with ▲▼), Tap, meters.
//! Row 2: window buttons, snap, pattern selector, hint bar. One red control
//! on screen: Play.

use super::{App, Cmd, Kind, PAGE, Snap, Tab, Tone, kit};
use crate::settings::DeckBlock;
use crate::theme as t;
use eframe::egui::{self, Align, Align2, Layout, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

pub const ROW1_H: f32 = crate::settings::DECK_ROW1_H;
pub const ROW2_H: f32 = crate::settings::DECK_ROW2_H;

impl App {
    /// The rows under the main menu (FL: transport panel, then the window /
    /// snap / pattern / hint row), drawn from `DeckSettings`: each row holds
    /// its visible blocks in the user's order. Hiding every block of row 2
    /// frees its 34 px (the panel height follows in `mod.rs`).
    pub(super) fn deck(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        p.rect_filled(rect, 0.0, t::side());
        p.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0_f32, t::edge()),
        );
        // Right-click on the empty plate: presets, block toggles and the
        // way to Settings. Drawn first, so widgets below keep their clicks
        // (the same trick as the title bar in `menu.rs`).
        let bg = ui.interact(rect, ui.id().with("deck-plate"), Sense::click());
        bg.context_menu(|ui| self.deck_context_menu(ui));

        let deck = self.settings.general.deck.clone();
        let visible: Vec<DeckBlock> = deck.visible().collect();
        let mut monitor_drawn = false;
        let mut y = rect.top();
        let mut first = true;
        for (source, height, tall) in [(&deck.row1, ROW1_H, true), (&deck.row2, ROW2_H, false)] {
            let blocks: Vec<DeckBlock> = source
                .iter()
                .copied()
                .filter(|b| visible.contains(b))
                .collect();
            if blocks.is_empty() {
                continue;
            }
            if !first {
                p.line_segment(
                    [pos2(rect.left() + PAGE, y), pos2(rect.right() - PAGE, y)],
                    Stroke::new(1.0_f32, t::line()),
                );
            }
            first = false;
            let row = Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), y + height));
            monitor_drawn |= self.deck_row(ui, row, &blocks, tall);
            y += height;
        }
        // A hidden or clipped monitor stops tracking the master bus.
        if !monitor_drawn && let Some(a) = &self.audio {
            a.master_scope
                .track
                .store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// One deck row: left-to-right blocks, with Meters / Monitor kept at
    /// the right end. Returns whether the monitor was drawn.
    fn deck_row(&mut self, ui: &mut Ui, rect: Rect, blocks: &[DeckBlock], tall: bool) -> bool {
        let inner = Rect::from_min_max(
            pos2(rect.left() + PAGE, rect.top()),
            pos2(rect.right() - PAGE, rect.bottom()),
        );
        let shown = clipped_blocks(blocks, inner.width());
        let right: Vec<DeckBlock> = shown
            .iter()
            .copied()
            .filter(|b| matches!(b, DeckBlock::Meters | DeckBlock::Monitor))
            .collect();
        let right_w: f32 = right.iter().map(|b| block_min_width(*b)).sum::<f32>()
            + if right.is_empty() {
                0.0
            } else {
                6.0 * (right.len() as f32)
            };
        let mut monitor_drawn = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let _ = tall;
                ui.spacing_mut().item_spacing.x = 6.0;
                for (i, block) in shown.iter().enumerate() {
                    match block {
                        DeckBlock::Transport => self.transport_keys(ui),
                        DeckBlock::Mode => self.mode_selector(ui),
                        DeckBlock::Lcd => self.lcd(ui),
                        DeckBlock::Tap => {
                            let tr = self.tr();
                            let r = kit::button(ui, tr.deck_tap, kit::Kind::Normal, true);
                            if kit::bar_hint(r, tr.deck_tap_hint).clicked() {
                                self.tap();
                            }
                        }
                        DeckBlock::Toggles => self.transport_toggles(ui),
                        DeckBlock::MidiTools => self.midi_tools(ui),
                        DeckBlock::Scrub => {
                            // Bounded flex: what is left after the fixed
                            // blocks that follow it and the right-hand
                            // group, capped so ultrawide windows do not
                            // stretch the well.
                            let later: f32 = shown
                                .iter()
                                .skip(i + 1)
                                .filter(|b| {
                                    !matches!(
                                        b,
                                        DeckBlock::Meters
                                            | DeckBlock::Monitor
                                            | DeckBlock::Hint
                                            | DeckBlock::Scrub
                                    )
                                })
                                .map(|b| block_min_width(*b) + 6.0)
                                .sum();
                            let w = (ui.available_width() - right_w - later).clamp(90.0, 240.0);
                            self.scrub_block(ui, w);
                        }
                        DeckBlock::History => self.history_block(ui),
                        DeckBlock::Master => self.master_block(ui),
                        DeckBlock::Windows => self.window_buttons(ui),
                        DeckBlock::Snap => self.snap_selector(ui),
                        DeckBlock::Pattern => self.pattern_selector(ui),
                        DeckBlock::Workspaces => self.workspaces(ui),
                        // The hint bar is a flex filler: drawn after the
                        // fixed blocks so it takes what is left, wherever
                        // it sits in the user's order.
                        DeckBlock::Hint | DeckBlock::Meters | DeckBlock::Monitor => {}
                    }
                }
                if shown.contains(&DeckBlock::Hint) {
                    self.hint_bar(ui, right_w);
                }
                if !right.is_empty() {
                    let mut monitor = false;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Reversed: the first right-hand block in the list
                        // ends up leftmost of the group, as listed.
                        for block in right.iter().rev() {
                            match block {
                                DeckBlock::Meters => self.meters(ui),
                                DeckBlock::Monitor => {
                                    monitor = true;
                                    self.deck_monitor(ui);
                                }
                                _ => {}
                            }
                        }
                    });
                    monitor_drawn = monitor;
                }
            },
        );
        monitor_drawn
    }

    fn mode_selector(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let (pick, _) = kit::chips(
            ui,
            "mode",
            &[tr.deck_pattern, tr.deck_song],
            self.song_mode as usize,
            None,
        );
        if let Some(i) = pick {
            self.set_song_mode(i == 1);
        }
    }

    /// Hint bar (FL): what the control under the pointer does; with nothing
    /// hovered, how to use the focused window. The fallback stays short
    /// (cut at the second " · "); the full text lives in the hover tooltip.
    fn hint_bar(&mut self, ui: &mut Ui, reserve_right: f32) {
        let width = (ui.available_width() - reserve_right).max(0.0);
        if width <= 0.0 {
            return;
        }
        let (rect, resp) = ui.allocate_exact_size(vec2(width, kit::TOOL_H), Sense::hover());
        let (full, display, color) = match kit::hovered_hint(ui.ctx()) {
            Some(h) => (h.clone(), h, t::muted()),
            None => {
                let full = self.hint().to_string();
                let mut seen = 0;
                let mut cut = full.len();
                for (i, _) in full.match_indices(" · ") {
                    seen += 1;
                    if seen == 2 {
                        cut = i;
                        break;
                    }
                }
                let short = if seen >= 2 {
                    full[..cut].to_string()
                } else {
                    full.clone()
                };
                (full, short, t::faint())
            }
        };
        let shown = kit::elide(ui.painter(), &display, t::sans(12.0), rect.width());
        ui.painter().text(
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            &shown,
            t::sans(12.0),
            color,
        );
        if shown != display || display != full {
            resp.on_hover_text(full);
        }
    }

    /// Applies a deck layout from the deck / VIEW menus and saves it.
    pub(crate) fn set_deck(&mut self, mut deck: crate::settings::DeckSettings) {
        deck.normalise();
        self.settings.general.deck = deck;
        self.save_settings();
    }

    fn apply_deck_preset(&mut self, deck: crate::settings::DeckSettings, name: &'static str) {
        self.set_deck(deck);
        let tr = self.tr();
        self.say(
            Tone::Quiet,
            crate::i18n::fill(tr.deck_preset_applied, &[("name", name)]),
        );
    }

    /// Preset rows shared by the deck context menu and VIEW → Deck.
    pub(crate) fn deck_presets_menu(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let current = self.settings.general.deck.clone();
        if ui
            .selectable_label(
                current == crate::settings::DeckSettings::full(),
                tr.deck_preset_full,
            )
            .clicked()
        {
            self.apply_deck_preset(crate::settings::DeckSettings::full(), tr.deck_preset_full);
            ui.close_menu();
            return;
        }
        if ui
            .selectable_label(
                current == crate::settings::DeckSettings::compact(),
                tr.deck_preset_compact,
            )
            .clicked()
        {
            self.apply_deck_preset(
                crate::settings::DeckSettings::compact(),
                tr.deck_preset_compact,
            );
            ui.close_menu();
            return;
        }
        if ui.button(tr.deck_preset_reset).clicked() {
            self.apply_deck_preset(
                crate::settings::DeckSettings::default(),
                tr.deck_preset_reset,
            );
            ui.close_menu();
        }
    }

    /// One check row per hideable block (shared by the deck context menu
    /// and VIEW → Deck).
    pub(crate) fn deck_toggles_menu(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let deck = self.settings.general.deck.clone();
        for block in DeckBlock::ALL {
            if block.is_pinned() {
                continue;
            }
            let on = deck.is_visible(block);
            if kit::menu_check(ui, on, tr.deck_block_label(block), "").clicked() {
                let mut next = deck.clone();
                next.set_visible(block, !on);
                self.set_deck(next);
                ui.close_menu();
                return;
            }
        }
    }

    /// Right-click on the empty deck plate.
    fn deck_context_menu(&mut self, ui: &mut Ui) {
        kit::menu_style(ui);
        let tr = self.tr();
        self.deck_presets_menu(ui);
        ui.separator();
        self.deck_toggles_menu(ui);
        ui.separator();
        if ui.button(tr.deck_customize).clicked() {
            self.open_settings(super::settings_ui::Page::General);
            ui.close_menu();
        }
    }

    /// FL: one button per window with an open lamp. Click opens or focuses,
    /// the F-key toggles.
    fn window_buttons(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let roll = Tab::Roll {
            instrument: self.instrument,
        };
        let focus = self.focus_kind();
        let font = t::sans(13.0);
        let button =
            |ui: &mut Ui,
             label: &str,
             lit: bool,
             current: bool,
             icon: &dyn Fn(&egui::Painter, egui::Pos2, egui::Color32)| {
                // FL: lamp, icon, name.
                let w = 8.0
                    + 4.0
                    + 6.0
                    + 14.0
                    + 6.0
                    + kit::text_width(ui.painter(), label, font.clone())
                    + 10.0;
                kit::button_sized(
                    ui,
                    vec2(w, kit::TOOL_H),
                    kit::Kind::Normal,
                    true,
                    label,
                    |p, face, ink| {
                        let ic = if current {
                            t::text()
                        } else if lit {
                            ink
                        } else {
                            t::faint()
                        };
                        kit::led(
                            p,
                            pos2(face.left() + 10.0, face.center().y),
                            2.0,
                            lit.then_some(t::text()),
                        );
                        icon(p, pos2(face.left() + 18.0 + 7.0, face.center().y - 1.0), ic);
                        p.text(
                            pos2(face.left() + 18.0 + 14.0 + 6.0, face.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            font.clone(),
                            if lit { ink } else { t::muted() },
                        );
                        if current {
                            p.line_segment(
                                [
                                    pos2(face.left() + 8.0, face.bottom() - 2.0),
                                    pos2(face.right() - 8.0, face.bottom() - 2.0),
                                ],
                                Stroke::new(1.5_f32, t::text()),
                            );
                        }
                    },
                )
            };
        for (kind, key) in super::menu::WINDOW_KEYS {
            let tab = match kind {
                Kind::Playlist => Tab::Playlist,
                Kind::Rack => Tab::Rack,
                Kind::Mixer => Tab::Mixer,
                _ => roll.clone(),
            };
            let open = self
                .ws
                .dock()
                .iter_all_tabs()
                .any(|(_, t)| t.kind() == kind);
            let current = focus == Some(kind);
            let label = match kind {
                Kind::Playlist => tr.deck_playlist,
                Kind::Rack => tr.deck_rack,
                Kind::Mixer => tr.deck_mixer,
                _ => tr.deck_roll,
            };
            let r = button(ui, label, open, current, &|p, c, col| match kind {
                Kind::Playlist => kit::icon_playlist(p, c, col),
                Kind::Rack => kit::icon_rack(p, c, col),
                Kind::Mixer => kit::icon_mixer(p, c, col),
                _ => kit::icon_roll(p, c, col),
            });
            let r = kit::bar_hint(
                r,
                format!(
                    "{}  {key}{}",
                    tr.kind_title(kind),
                    if open { tr.deck_win_open_suffix } else { "" }
                ),
            );
            if r.clicked() {
                self.win(Cmd::Toggle(tab));
            }
        }
        let on = self.ws.browser;
        let r = button(ui, tr.deck_browser, on, false, &|p, c, col| {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(14.0, 11.0)),
                1.5,
                Stroke::new(1.5_f32, col),
                egui::StrokeKind::Inside,
            );
            p.line_segment(
                [c + vec2(-2.0, -5.5), c + vec2(-2.0, 5.5)],
                Stroke::new(1.5_f32, col),
            );
        });
        if kit::bar_hint(r, tr.deck_browser_hint).clicked() {
            self.ws.browser = !self.ws.browser;
        }
    }

    /// Global snap (FL: main snap). The piano roll follows it.
    fn snap_selector(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let label = format!("{}  {}", tr.deck_snap_label, tr.snap_label(self.snap));
        let w = (kit::text_width(ui.painter(), &label, t::sans(13.0)) + 34.0).max(110.0);
        let mut pick = None;
        let r = kit::dropdown(ui, "snap", &label, w, |ui| {
            for s in Snap::ALL {
                if ui
                    .selectable_label(
                        s == self.snap,
                        egui::RichText::new(tr.snap_label(s)).font(t::sans(13.0)),
                    )
                    .clicked()
                {
                    pick = Some(s);
                }
            }
        });
        kit::bar_hint(r, tr.deck_snap_hint);
        if let Some(s) = pick {
            self.snap = s;
        }
    }

    /// FL pattern selector: − previous, the list, + next (a new one after the last).
    fn pattern_selector(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let idx = self.pattern_index(self.selected);
        let prev = prev_note_pattern(&self.song.patterns, idx);
        let next = next_note_pattern(&self.song.patterns, idx);
        let r = kit::button_sized(
            ui,
            vec2(kit::TOOL_H, kit::TOOL_H),
            kit::Kind::Normal,
            prev.is_some(),
            "−",
            |p, face, ink| {
                p.text(
                    face.center(),
                    Align2::CENTER_CENTER,
                    "−",
                    t::sans(13.0),
                    ink,
                );
            },
        );
        if kit::bar_hint(r, tr.deck_prev_pattern).clicked()
            && let Some(j) = prev
        {
            let id = self.song.patterns[j].id;
            self.select_pattern(id);
        }
        let mut pick = None;
        let name = self.pattern().name.clone();
        let r = kit::dropdown(
            ui,
            "pattern",
            &format!("{:02}  {name}", idx + 1),
            170.0,
            |ui| {
                // Automation clips are patterns too, but they live in the playlist only (FL).
                // Rows in the pattern's own colour, as on the playlist.
                ui.set_min_width(260.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, p) in self
                    .song
                    .patterns
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.automation.is_none())
                {
                    let col = t::pattern_color(p.id, p.color);
                    let on = p.id == self.selected;
                    let (row, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 30.0),
                        egui::Sense::click(),
                    );
                    let paint = ui.painter();
                    let fill = if on {
                        col.gamma_multiply(0.38)
                    } else if resp.hovered() {
                        col.gamma_multiply(0.24)
                    } else {
                        col.gamma_multiply(0.12)
                    };
                    paint.rect_filled(row, 4.0, fill);
                    paint.rect_filled(
                        Rect::from_min_size(row.min, vec2(5.0, row.height())),
                        egui::CornerRadius {
                            nw: 4,
                            sw: 4,
                            ne: 0,
                            se: 0,
                        },
                        col,
                    );
                    if on {
                        paint.rect_stroke(
                            row,
                            4.0,
                            egui::Stroke::new(1.0_f32, col),
                            egui::StrokeKind::Inside,
                        );
                    }
                    paint.text(
                        pos2(row.left() + 14.0, row.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{:02}", i + 1),
                        t::mono(13.0),
                        if on { t::text() } else { t::muted() },
                    );
                    let name = kit::elide(paint, &p.name, t::sans(14.0), row.width() - 52.0);
                    paint.text(
                        pos2(row.left() + 42.0, row.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        t::sans(14.0),
                        t::text(),
                    );
                    if resp.clicked() {
                        pick = Some(p.id);
                        ui.memory_mut(|m| m.close_popup());
                    }
                }
            },
        );
        // Double-click renames the active pattern (same as F2).
        if r.double_clicked() {
            ui.memory_mut(|m| m.close_popup());
            self.renaming = Some((self.selected, name.clone()));
        }
        r.context_menu(|ui| self.selected_pattern_menu(ui));
        let steps = kit::wheel_steps(ui, &r);
        let mut target = idx;
        for _ in 0..steps.unsigned_abs() {
            let neighbor = if steps > 0 {
                next_note_pattern
            } else {
                prev_note_pattern
            };
            let Some(next) = neighbor(&self.song.patterns, target) else {
                break;
            };
            target = next;
        }
        if target != idx {
            pick = Some(self.song.patterns[target].id);
        }
        kit::bar_hint(r, tr.deck_pattern_hint);
        if let Some(id) = pick {
            self.select_pattern(id);
        }
        let r = kit::button_sized(
            ui,
            vec2(kit::TOOL_H, kit::TOOL_H),
            kit::Kind::Normal,
            true,
            "+",
            |p, face, ink| {
                p.text(
                    face.center(),
                    Align2::CENTER_CENTER,
                    "+",
                    t::sans(13.0),
                    ink,
                );
            },
        );
        if kit::bar_hint(
            r,
            if next.is_some() {
                tr.deck_next_pattern
            } else {
                tr.deck_new_pattern
            },
        )
        .clicked()
        {
            if let Some(j) = next {
                let id = self.song.patterns[j].id;
                self.select_pattern(id);
            } else {
                self.new_pattern();
            }
        }
    }

    /// CPU load of the audio callback and sounding voices (FL: CPU / polyphony).
    fn meters(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let (text, tip) = match &self.audio {
            Some(a) => {
                let load = a.load.load(std::sync::atomic::Ordering::Relaxed) as f32 / 10.0;
                let voices = a.voices.load(std::sync::atomic::Ordering::Relaxed);
                let load_s = format!("{load:.0}");
                let voices_s = format!("{voices}");
                (
                    crate::i18n::fill(
                        tr.deck_cpu_voices,
                        &[("load", &load_s), ("voices", &voices_s)],
                    ),
                    tr.deck_cpu_voices_hint,
                )
            }
            None => (tr.deck_no_audio.to_string(), tr.deck_no_audio_hint),
        };
        let g = kit::caps_galley(ui.painter(), &text, 12.0, t::muted());
        let (r, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
        ui.painter().galley(r.min, g, t::muted());
        kit::bar_hint(resp, tip);
        if let Some(a) = &self.audio {
            use std::sync::atomic::Ordering;
            let count = a.overruns.load(Ordering::Relaxed);
            let now = ui.input(|i| i.time);
            let id = ui.make_persistent_id("audio_overload_lamp");
            let (last, mut changed_at) = ui
                .data_mut(|d| d.get_temp::<(u32, Option<f64>)>(id))
                .unwrap_or((0, None));
            if count != last {
                changed_at = Some(now);
            }
            let lit = changed_at.is_some_and(|time| now - time < 2.0);
            if lit {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        2.0 - (now - changed_at.unwrap()),
                    ));
            }
            let (lamp, response) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::click());
            ui.painter().circle_filled(
                lamp.center(),
                3.5,
                if lit { t::bad() } else { t::lcd_off() },
            );
            let response = response.on_hover_text(crate::i18n::fill(
                tr.deck_overloads_tip,
                &[("count", &count.to_string())],
            ));
            if response.clicked() {
                a.overruns.store(0, Ordering::Relaxed);
                ui.data_mut(|d| d.insert_temp(id, (0_u32, None::<f64>)));
            } else {
                ui.data_mut(|d| d.insert_temp(id, (count, changed_at)));
            }
        }
    }

    /// Recessed Master bus oscilloscope / spectrum display in the transport deck.
    fn deck_monitor(&mut self, ui: &mut Ui) {
        use crate::settings::DeckMonitor;
        use std::sync::atomic::Ordering;

        let tr = self.tr();
        let mode = self.settings.general.deck_monitor;
        let Some(a) = &self.audio else { return };
        if mode == DeckMonitor::Off {
            a.master_scope.track.store(usize::MAX, Ordering::Relaxed);
            return;
        }
        a.master_scope.track.store(0, Ordering::Relaxed);

        ui.add_space(6.0);
        let size = vec2(110.0, 32.0);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = ui.painter();
        p.rect_filled(rect, 4.0, t::sunken());
        p.rect_stroke(
            rect,
            4.0,
            Stroke::new(1.0_f32, t::edge()),
            egui::StrokeKind::Inside,
        );
        let inner = rect.shrink2(vec2(3.0, 3.0));
        // Subtle baseline / grid.
        let mid_y = inner.center().y;
        p.line_segment(
            [pos2(inner.left(), mid_y), pos2(inner.right(), mid_y)],
            Stroke::new(1.0_f32, t::lcd_off()),
        );

        let mut buf = [0.0f32; 1024];
        a.master_scope.read(&mut buf);
        let peak = buf.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        if self.is_playing() || peak > 1e-4 {
            ui.ctx().request_repaint();
        }

        match mode {
            DeckMonitor::Scope => {
                // Rising zero-crossing trigger in the first half keeps periodic waves steady.
                let mut start = 0usize;
                if peak > 1e-3 {
                    for i in 1..512 {
                        if buf[i - 1] <= 0.0 && buf[i] > 0.0 {
                            start = i;
                            break;
                        }
                    }
                }
                let span = 512usize;
                let step = 4usize;
                let count = span / step;
                let mut pts = Vec::with_capacity(count);
                let half_h = inner.height() * 0.46;
                for i in 0..count {
                    let s = buf[start + i * step].clamp(-1.0, 1.0);
                    let x = inner.left() + inner.width() * (i as f32 / (count - 1).max(1) as f32);
                    let y = mid_y - s * half_h;
                    pts.push(pos2(x, y));
                }
                let color = if peak > 0.99 { t::bad() } else { t::ok() };
                p.add(Shape::line(pts, Stroke::new(1.25_f32, color)));
            }
            DeckMonitor::Spectrum => {
                let db = super::fx_views::spectrum_db(&buf);
                let rate = a.running.rate.max(8_000) as f32;
                let nyq = rate * 0.5;
                let bins = db.len().max(1);
                const BARS: usize = 22;
                let f_lo = 40.0f32;
                let f_hi = nyq.min(18_000.0).max(f_lo * 2.0);
                let ratio = f_hi / f_lo;

                let cache_id = ui.make_persistent_id("deck_spec_bars");
                let mut held: [f32; BARS] =
                    ui.data_mut(|d| d.get_temp(cache_id)).unwrap_or([0.0; BARS]);

                let gap = 1.5;
                let bw = ((inner.width() - gap * (BARS - 1) as f32) / BARS as f32).max(1.5);
                for (i, slot) in held.iter_mut().enumerate() {
                    let f0 = f_lo * ratio.powf(i as f32 / BARS as f32);
                    let f1 = f_lo * ratio.powf((i + 1) as f32 / BARS as f32);
                    let k0 = ((f0 / nyq) * bins as f32).floor() as usize;
                    let k1 = (((f1 / nyq) * bins as f32).ceil() as usize)
                        .max(k0 + 1)
                        .min(bins);
                    let mut m = -96.0f32;
                    for &v in &db[k0.min(bins - 1)..k1] {
                        m = m.max(v);
                    }
                    let norm = ((m + 60.0) / 60.0).clamp(0.0, 1.0);
                    *slot = norm.max(*slot * 0.82);
                    if *slot < 0.004 {
                        *slot = 0.0;
                    }
                    let h = (*slot * inner.height()).max(1.0);
                    let x = inner.left() + i as f32 * (bw + gap);
                    let bar = Rect::from_min_max(
                        pos2(x, inner.bottom() - h),
                        pos2(x + bw, inner.bottom()),
                    );
                    let col = if *slot > 0.92 {
                        t::bad()
                    } else if *slot > 0.78 {
                        t::wait()
                    } else {
                        t::enc_blue()
                    };
                    p.rect_filled(bar, 1.0, col);
                }
                if held.iter().any(|&v| v > 0.0) {
                    ui.ctx().request_repaint();
                }
                ui.data_mut(|d| d.insert_temp(cache_id, held));
            }
            DeckMonitor::Off => {}
        }

        let tip = match mode {
            DeckMonitor::Scope => tr.deck_scope_tip,
            DeckMonitor::Spectrum => tr.deck_spectrum_tip,
            DeckMonitor::Off => "",
        };
        let resp = kit::bar_hint(resp, tip);
        if resp.clicked() {
            let next = match mode {
                DeckMonitor::Scope => DeckMonitor::Spectrum,
                DeckMonitor::Spectrum => DeckMonitor::Scope,
                DeckMonitor::Off => DeckMonitor::Scope,
            };
            self.set_deck_monitor(next);
        }
        resp.context_menu(|ui| {
            kit::menu_style(ui);
            for opt in DeckMonitor::ALL {
                if ui
                    .selectable_label(mode == opt, tr.deck_monitor_label(opt))
                    .clicked()
                {
                    self.set_deck_monitor(opt);
                    ui.close_menu();
                }
            }
        });
    }

    pub(super) fn set_deck_monitor(&mut self, mode: crate::settings::DeckMonitor) {
        self.settings.general.deck_monitor = mode;
        if mode == crate::settings::DeckMonitor::Off
            && let Some(a) = &self.audio
        {
            a.master_scope
                .track
                .store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
        }
        self.save_settings();
    }

    /// Metronome, count-in and wait-for-input (FL's three small keys by the
    /// transport). A lit key has a green lamp.
    fn transport_toggles(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let size = vec2(34.0, 34.0);
        let counting = self
            .audio
            .as_ref()
            .is_some_and(|a| a.count_in.load(std::sync::atomic::Ordering::Relaxed) > 0);
        let g = self.settings.general.clone();
        let lamp = |p: &egui::Painter, face: Rect, on: bool| {
            kit::led(
                p,
                face.right_top() + vec2(-6.0, 6.0),
                2.5,
                on.then_some(t::ok()),
            )
        };
        // Metronome: the pyramid and its arm.
        let r = kit::button_sized(
            ui,
            size,
            kit::Kind::Normal,
            true,
            tr.deck_metronome,
            |p, face, ink| {
                let c = face.center() + vec2(0.0, 1.0);
                let ink = if g.metronome { ink } else { t::faint() };
                let s = Stroke::new(1.5_f32, ink);
                p.add(Shape::closed_line(
                    vec![
                        c + vec2(-4.0, -9.0),
                        c + vec2(4.0, -9.0),
                        c + vec2(8.0, 9.0),
                        c + vec2(-8.0, 9.0),
                    ],
                    s,
                ));
                p.line_segment([c + vec2(0.0, 6.0), c + vec2(6.0, -7.0)], s);
                lamp(p, face, g.metronome);
            },
        );
        if kit::bar_hint(
            r,
            if g.metronome {
                tr.deck_metronome_on_tip
            } else {
                tr.deck_metronome_off_tip
            },
        )
        .clicked()
        {
            self.toggle_metronome();
        }
        // Count-in: a stopwatch; it blinks while counting.
        let blink = counting && (ui.input(|i| i.time) * 4.0) as i64 % 2 == 0;
        let r = kit::button_sized(
            ui,
            size,
            kit::Kind::Normal,
            true,
            tr.deck_count_in,
            |p, face, ink| {
                let c = face.center() + vec2(0.0, 1.5);
                let ink = if g.count_in || counting {
                    if blink { t::ok() } else { ink }
                } else {
                    t::faint()
                };
                let s = Stroke::new(1.5_f32, ink);
                p.circle_stroke(c, 8.0, s);
                p.line_segment([c + vec2(-2.5, -11.5), c + vec2(2.5, -11.5)], s);
                p.line_segment([c, c + vec2(0.0, -5.0)], s);
                p.line_segment([c, c + vec2(4.0, 2.0)], s);
                lamp(p, face, g.count_in);
            },
        );
        if counting {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
        }
        let when = if g.count_in_always {
            tr.deck_count_in_every_play
        } else {
            tr.deck_count_in_recording
        };
        let tip = if g.count_in {
            crate::i18n::fill(tr.deck_count_in_on_tip, &[("when", when)])
        } else {
            crate::i18n::fill(tr.deck_count_in_off_tip, &[("when", when)])
        };
        let r = kit::bar_hint(r, tip);
        if r.clicked() {
            self.settings.general.count_in = !g.count_in;
            self.save_settings();
            self.say(
                Tone::Quiet,
                if self.settings.general.count_in {
                    crate::i18n::fill(tr.deck_count_in_on_status, &[("when", when)])
                } else {
                    tr.deck_count_in_off_status.to_string()
                },
            );
        }
        r.context_menu(|ui| {
            kit::menu_style(ui);
            let mut always = self.settings.general.count_in_always;
            if ui.radio(!always, tr.deck_count_in_menu_rec).clicked() {
                always = false;
            }
            if ui.radio(always, tr.deck_count_in_menu_always).clicked() {
                always = true;
            }
            if always != self.settings.general.count_in_always {
                self.settings.general.count_in_always = always;
                self.settings.general.count_in = true;
                self.save_settings();
                ui.close_menu();
            }
        });
        // Wait for input: an hourglass; it blinks while waiting.
        let waiting = self.waiting_input;
        let blink = waiting && (ui.input(|i| i.time) * 3.0) as i64 % 2 == 0;
        let r = kit::button_sized(
            ui,
            size,
            kit::Kind::Normal,
            true,
            tr.deck_wait_input,
            |p, face, ink| {
                let c = face.center() + vec2(0.0, 1.0);
                let ink = if g.wait_input || waiting {
                    if blink { t::ok() } else { ink }
                } else {
                    t::faint()
                };
                let s = Stroke::new(1.5_f32, ink);
                p.line_segment([c + vec2(-6.0, -9.0), c + vec2(6.0, -9.0)], s);
                p.line_segment([c + vec2(-6.0, 9.0), c + vec2(6.0, 9.0)], s);
                p.add(Shape::line(
                    vec![c + vec2(-5.0, -9.0), c + vec2(5.0, 9.0)],
                    s,
                ));
                p.add(Shape::line(
                    vec![c + vec2(5.0, -9.0), c + vec2(-5.0, 9.0)],
                    s,
                ));
                lamp(p, face, g.wait_input);
            },
        );
        if waiting {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
        }
        let tip = if g.wait_input {
            tr.deck_wait_input_on_tip
        } else {
            tr.deck_wait_input_off_tip
        };
        if kit::bar_hint(r, tip).clicked() {
            self.settings.general.wait_input = !g.wait_input;
            if !self.settings.general.wait_input {
                self.waiting_input = false;
            }
            self.save_settings();
            self.say(
                Tone::Quiet,
                if self.settings.general.wait_input {
                    tr.deck_wait_input_on_status
                } else {
                    tr.deck_wait_input_off_status
                },
            );
        }
    }

    /// Typing keyboard to piano (Ctrl+T) and Multilink to controllers
    /// (Ctrl+J): two hardware keys matching `transport_toggles`, wired to
    /// the exact same toggles as OPTIONS / TOOLS.
    fn midi_tools(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let size = vec2(34.0, 34.0);
        let lamp = |p: &egui::Painter, face: Rect, on: bool| {
            kit::led(
                p,
                face.right_top() + vec2(-6.0, 6.0),
                2.5,
                on.then_some(t::ok()),
            )
        };
        let on = self.settings.general.typing_keyboard;
        let r = kit::button_sized(
            ui,
            size,
            kit::Kind::Normal,
            true,
            tr.opt_typing_piano,
            |p, face, ink| {
                let ink = if on { ink } else { t::faint() };
                p.text(
                    face.center(),
                    Align2::CENTER_CENTER,
                    egui_phosphor::regular::KEYBOARD,
                    t::icon(17.0),
                    ink,
                );
                lamp(p, face, on);
            },
        );
        let r = kit::tip(
            r,
            if on {
                tr.deck_typing_on_tip
            } else {
                tr.deck_typing_off_tip
            },
        );
        if r.clicked() {
            self.toggle_typing_piano();
        }
        let on = self.multilink.is_some();
        let r = kit::button_sized(
            ui,
            size,
            kit::Kind::Normal,
            true,
            tr.tools_multilink,
            |p, face, ink| {
                let ink = if on { ink } else { t::faint() };
                p.text(
                    face.center(),
                    Align2::CENTER_CENTER,
                    egui_phosphor::regular::SLIDERS_HORIZONTAL,
                    t::icon(17.0),
                    ink,
                );
                lamp(p, face, on);
            },
        );
        let r = kit::tip(
            r,
            if on {
                tr.deck_multilink_on_tip
            } else {
                tr.deck_multilink_off_tip
            },
        );
        if r.clicked() {
            self.toggle_multilink();
        }
    }

    /// Undo / Redo / Save keys. The save key carries a wait-coloured dot
    /// only while the project is dirty: a saved project is silent.
    fn history_block(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let can_undo = !self.history.is_empty();
        let can_redo = !self.future.is_empty();
        let dirty = self.dirty();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let r = kit::button_sized(
                ui,
                vec2(28.0, 28.0),
                kit::Kind::Normal,
                can_undo,
                tr.edit_undo,
                |p, face, ink| {
                    p.text(
                        face.center(),
                        Align2::CENTER_CENTER,
                        egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE,
                        t::icon(15.0),
                        ink,
                    );
                },
            );
            let tip = if can_undo {
                crate::i18n::fill(tr.deck_undo_tip, &[("name", tr.edit_undo)])
            } else {
                tr.edit_nothing_undo.to_string()
            };
            if kit::tip(r, tip).clicked() {
                self.undo();
            }
            let r = kit::button_sized(
                ui,
                vec2(28.0, 28.0),
                kit::Kind::Normal,
                can_redo,
                tr.edit_redo,
                |p, face, ink| {
                    p.text(
                        face.center(),
                        Align2::CENTER_CENTER,
                        egui_phosphor::regular::ARROW_CLOCKWISE,
                        t::icon(15.0),
                        ink,
                    );
                },
            );
            let tip = if can_redo {
                crate::i18n::fill(tr.deck_redo_tip, &[("name", tr.edit_redo)])
            } else {
                tr.edit_nothing_redo.to_string()
            };
            if kit::tip(r, tip).clicked() {
                self.redo();
            }
            let r = kit::button_sized(
                ui,
                vec2(28.0, 28.0),
                kit::Kind::Normal,
                true,
                tr.file_save,
                |p, face, ink| {
                    p.text(
                        face.center(),
                        Align2::CENTER_CENTER,
                        egui_phosphor::regular::FLOPPY_DISK,
                        t::icon(15.0),
                        ink,
                    );
                    if dirty {
                        p.circle_filled(face.right_top() + vec2(-5.0, 5.0), 2.0, t::wait());
                    }
                },
            );
            let tip = if dirty {
                tr.deck_save_dirty_tip
            } else {
                tr.deck_save_tip
            };
            if kit::tip(r, tip).clicked() {
                self.save();
            }
        });
    }

    /// Master volume mini-knob (the Mixer's master fader taper and target)
    /// plus the panic key beside it.
    fn master_block(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let target = keyframexl::automation::Target::MixerVolume { track: 0 };
        kit::automatable(ui, target);
        let mut v = keyframexl::sequence::volume_pos(
            self.song.mixer.first().map(|m| m.volume).unwrap_or(1.0),
        ) as f64;
        let fmt = |pos: f64| {
            keyframexl::sequence::gain_db_text(keyframexl::sequence::volume_gain(pos as f32))
        };
        let spec = kit::Knob {
            label: tr.mixer_master,
            color: t::enc_orange(),
            min: 0.0,
            max: 1.0,
            default: keyframexl::sequence::volume_pos(1.0) as f64,
            log: false,
            fmt: &fmt,
            hint: tr.mixer_vol_hint,
        };
        let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
        let (_, started, changed) =
            kit::mini_knob(ui, rect, ui.id().with("deck-master-vol"), &spec, &mut v);
        if started {
            self.checkpoint();
        }
        if changed {
            let gain = keyframexl::sequence::volume_gain(v as f32);
            if let Some(m) = self.song.mixer.first_mut() {
                m.volume = gain;
            }
            self.publish_param(target, gain);
        }
        let r = kit::button_sized(
            ui,
            vec2(28.0, 28.0),
            kit::Kind::Normal,
            true,
            tr.set_panic,
            |p, face, ink| {
                p.text(
                    face.center(),
                    Align2::CENTER_CENTER,
                    egui_phosphor::regular::SPEAKER_SLASH,
                    t::icon(15.0),
                    ink,
                );
            },
        );
        if kit::tip(r, tr.set_panic).clicked() {
            self.panic();
        }
    }

    /// Workspace preset switcher (Alt+1/2/3), the same chips as VIEW →
    /// Workspace in deck form.
    fn workspaces(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let labels = [
            tr.workspace_preset(0),
            tr.workspace_preset(1),
            tr.workspace_preset(2),
        ];
        let (pick, track) = kit::chips(ui, "deck-workspaces", &labels, self.ws.active, None);
        if ui
            .ctx()
            .input(|i| i.pointer.hover_pos().is_some_and(|p| track.contains(p)))
        {
            kit::set_hint(ui.ctx(), tr.deck_workspace_tip);
        }
        if let Some(i) = pick {
            self.win(Cmd::Preset(i));
        }
    }

    /// FL-style position scrubber: a bounded sunken well with bar ticks, a
    /// raised progress fill, the song loop/time-selection span in Song
    /// mode, and a white playhead with a top caret. Click or drag seeks.
    fn scrub_block(&mut self, ui: &mut Ui, width: f32) {
        use keyframexl::sequence::{BAR, Tick};
        let tr = self.tr();
        let (total, total_bars): (Tick, u32) = if self.song_mode {
            let bars = self.song.bars().max(4);
            (self.song.bar_tick(bars), bars)
        } else {
            let len = self.pattern().length.max(BAR);
            (len, ((len + BAR - 1) / BAR).max(1) as u32)
        };
        let total = total.max(1);
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click_and_drag());
        let p = ui.painter().clone();
        let well = kit::sunken(&p, rect, 6.0);
        // Seek first, so the paint below already shows the new playhead.
        let mut seek: Option<Tick> = None;
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let f = ((pos.x - well.left()) / well.width()).clamp(0.0, 1.0);
                seek = Some((f * total as f32) as Tick);
            }
        }
        if let Some(t) = seek {
            self.seek_tick(t);
        }
        let at = self.playhead_tick().clamp(0, total);
        let frac = |t: Tick| t.clamp(0, total) as f32 / total as f32;
        // Song loop / time-selection span.
        if self.song_mode
            && let Some((a, b)) = self.song.loop_range
        {
            if b > a {
                let xa = well.left() + frac(a) * well.width();
                let xb = well.left() + frac(b) * well.width();
                p.rect_filled(
                    Rect::from_min_max(pos2(xa, well.top()), pos2(xb, well.bottom())),
                    2.0,
                    t::selection(),
                );
                p.line_segment(
                    [pos2(xa, well.top() + 0.75), pos2(xb, well.top() + 0.75)],
                    Stroke::new(1.5_f32, t::wait()),
                );
            }
        }
        let x = well.left() + frac(at) * well.width();
        // Progress fill up to the playhead.
        if x > well.left() + 1.0 {
            p.rect_filled(
                Rect::from_min_max(
                    pos2(well.left() + 1.0, well.top() + 2.0),
                    pos2(x, well.bottom() - 2.0),
                ),
                2.0,
                t::raised(),
            );
        }
        // Bar ticks along the bottom of the well.
        for i in 1..total_bars.min(256) {
            let t = if self.song_mode {
                self.song.bar_tick(i)
            } else {
                i as Tick * BAR
            };
            if t >= total {
                break;
            }
            let tx = well.left() + frac(t) * well.width();
            p.line_segment(
                [pos2(tx, well.bottom() - 5.0), pos2(tx, well.bottom() - 1.0)],
                Stroke::new(1.0_f32, t::line()),
            );
        }
        // Playhead: a crisp white 2 px line with a small top caret.
        p.line_segment(
            [pos2(x, well.top() + 2.0), pos2(x, well.bottom() - 2.0)],
            Stroke::new(2.0_f32, t::text()),
        );
        p.add(Shape::convex_polygon(
            vec![
                pos2(x - 4.0, well.top() + 1.0),
                pos2(x + 4.0, well.top() + 1.0),
                pos2(x, well.top() + 6.0),
            ],
            t::text(),
            Stroke::NONE,
        ));
        let pos_label = if self.song_mode {
            super::playlist::song_bar_pos(&self.song.meters, at)
        } else {
            super::roll::bar_pos(at)
        };
        let tip = crate::i18n::fill(
            tr.deck_scrub_tip,
            &[
                ("pos", &pos_label),
                ("total", &tr.rack_bars.fmt(tr.lang, total_bars as usize)),
            ],
        );
        kit::tip(resp, tip);
        if self.is_playing() {
            ui.ctx().request_repaint();
        }
    }

    fn transport_keys(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let playing = self.is_playing();
        let enabled = self.audio.is_some();
        let size = vec2(48.0, 40.0);
        let name = if playing { tr.deck_pause } else { tr.deck_play };
        let r = kit::button_sized(ui, size, kit::Kind::Brand, enabled, name, |p, face, ink| {
            if playing {
                kit::icon_pause(p, face.center(), 14.0, ink);
            } else {
                kit::icon_play(p, face.center() + vec2(1.0, 0.0), 16.0, ink);
            }
        });
        if kit::bar_hint(
            r,
            if playing {
                tr.deck_pause_tip
            } else {
                tr.deck_play_tip
            },
        )
        .clicked()
        {
            self.play_pause();
        }
        let r = kit::button_sized(
            ui,
            size,
            kit::Kind::Normal,
            enabled,
            tr.deck_stop,
            |p, face, ink| {
                kit::icon_stop(p, face.center(), 13.0, ink);
            },
        );
        if kit::bar_hint(r, tr.deck_stop_tip).clicked() {
            self.stop();
        }
        // Record: armed mixer tracks record while playing (FL: R).
        let on = self.rec.on;
        let taking = !self.rec.parts.is_empty();
        // No start time in record.rs: remember when the take began in egui
        // memory while parts are non-empty.
        let start_id = egui::Id::new("kfxl-rec-start");
        let now = ui.input(|i| i.time);
        if taking {
            let started: Option<f64> = ui.data(|d| d.get_temp(start_id));
            if started.is_none() {
                ui.data_mut(|d| d.insert_temp(start_id, now));
            }
        } else {
            ui.data_mut(|d| d.remove::<f64>(start_id));
        }
        let started: Option<f64> = ui.data(|d| d.get_temp(start_id));
        let r = kit::button_sized(
            ui,
            vec2(40.0, 40.0),
            kit::Kind::Normal,
            enabled,
            tr.deck_record,
            |p, face, _| {
                let c = if on || taking { t::brand() } else { t::faint() };
                if taking {
                    // Recording: the whole key face reads red.
                    p.circle_filled(face.center(), 11.0, c);
                    p.circle_stroke(
                        face.center(),
                        14.0,
                        Stroke::new(1.0_f32, c.gamma_multiply(0.6)),
                    );
                } else {
                    p.circle_filled(face.center(), 6.5, c);
                    if on {
                        p.circle_stroke(
                            face.center(),
                            9.5,
                            Stroke::new(1.0_f32, c.gamma_multiply(0.6)),
                        );
                    }
                }
            },
        );
        let auto_taking = !self.auto_take.lanes.is_empty();
        let tip = if taking {
            tr.deck_rec_tracks_tip.fmt(tr.lang, self.rec.parts.len())
        } else if auto_taking {
            tr.deck_rec_auto_tip
                .fmt(tr.lang, self.auto_take.lanes.len())
        } else if on {
            tr.deck_rec_on_tip.to_string()
        } else {
            tr.deck_rec_off_tip.to_string()
        };
        let r = kit::bar_hint(r, tip);
        if r.clicked() {
            self.toggle_record();
        }
        r.context_menu(|ui| {
            kit::menu_style(ui);
            let mut auto_rec = self.rec.automation;
            if ui.checkbox(&mut auto_rec, tr.opt_record_auto).clicked() {
                self.toggle_record_automation();
                ui.close_menu();
            }
            let mut input_rec = self.rec.input;
            if ui.checkbox(&mut input_rec, tr.opt_record_input).clicked() {
                self.toggle_input();
                ui.close_menu();
            }
        });
        if taking {
            let elapsed = started.map(|t0| (now - t0).max(0.0) as u64).unwrap_or(0);
            ui.label(
                egui::RichText::new(format!("REC {}:{:02}", elapsed / 60, elapsed % 60))
                    .font(t::mono(12.0))
                    .color(t::brand()),
            );
            ui.ctx().request_repaint();
        }
    }

    /// Recessed segment display: position and tempo. Ghost segments stay visible.
    fn lcd(&mut self, ui: &mut Ui) {
        let tr = self.tr();
        let (rect, _) = ui.allocate_exact_size(vec2(244.0, 42.0), Sense::hover());
        let p = ui.painter();
        let well = kit::sunken(p, rect, 8.0);
        let playing = self.is_playing();
        let step = self.position_step();
        let (mut bar, mut sixteenth) = (step / 16 + 1, step % 16 + 1);
        // Song mode with time signatures: the bar's own count (3/4 runs to 12).
        let mut sig = (4u8, 4u8);
        if self.song_mode && !self.song.meters.is_empty() {
            let tick = step as keyframexl::sequence::Tick * keyframexl::sequence::STEP;
            let (b, start, _, num, den) = keyframexl::tempo::bar_at(&self.song.meters, tick);
            bar = b as usize + 1;
            sixteenth = ((tick - start) / keyframexl::sequence::STEP) as usize + 1;
            sig = (num, den);
        }
        let h = 18.0;
        let top = well.top() + 18.0;
        let lx = well.left() + 12.0;
        // Run indicator: a lit triangle while the transport moves.
        let run = if playing { t::lcd_on() } else { t::lcd_off() };
        kit::icon_play(p, pos2(lx + 4.0, top + h / 2.0), 10.0, run);
        let x0 = lx + 16.0;
        kit::caps(
            p,
            pos2(x0, well.top() + 3.0),
            Align2::LEFT_TOP,
            tr.lcd_bar,
            12.0,
            t::faint(),
        );
        let w = kit::seg_text(
            p,
            pos2(x0, top),
            h,
            &format!("{:02}", bar.min(99)),
            t::lcd_on(),
            t::lcd_off(),
        );
        let x1 = x0 + w + 4.0;
        let w2 = kit::seg_text(p, pos2(x1, top), h, ":", t::lcd_on(), t::lcd_off());
        let x2 = x1 + w2 + 2.0;
        kit::caps(
            p,
            pos2(x2, well.top() + 3.0),
            Align2::LEFT_TOP,
            tr.lcd_step,
            12.0,
            t::faint(),
        );
        let w3 = kit::seg_text(
            p,
            pos2(x2, top),
            h,
            &format!("{sixteenth:02}"),
            t::lcd_on(),
            t::lcd_off(),
        );
        // Divider, then tempo.
        let dx = x2 + w3 + 10.0;
        p.line_segment(
            [pos2(dx, well.top() + 6.0), pos2(dx, well.bottom() - 6.0)],
            Stroke::new(1.0_f32, t::line()),
        );
        let tx = dx + 12.0;
        kit::caps(
            p,
            pos2(tx, well.top() + 3.0),
            Align2::LEFT_TOP,
            "bpm",
            12.0,
            t::faint(),
        );
        let tempo = format!("{:5.1}", self.tempo_now());
        let p = p.clone();
        let steppers = Rect::from_min_max(
            pos2(well.right() - 26.0, well.top() + 3.0),
            pos2(well.right() - 4.0, well.bottom() - 3.0),
        );
        let bpm = Rect::from_min_max(
            pos2(dx + 2.0, well.top() + 2.0),
            pos2(steppers.left() - 34.0, well.bottom() - 2.0),
        );
        #[cfg(test)]
        {
            self.probe.bpm = Some(bpm);
        }
        self.tempo_field(ui, bpm, &p);
        let typing = ui
            .data(|d| d.get_temp::<String>(ui.id().with("tempo-type")))
            .is_some();
        if !typing {
            kit::seg_text(&p, pos2(tx, top), h, &tempo, t::lcd_on(), t::lcd_off());
        }
        kit::caps(
            &p,
            pos2(steppers.left() - 6.0, well.top() + 3.0),
            Align2::RIGHT_TOP,
            &format!("{}/{}", sig.0, sig.1),
            12.0,
            t::faint(),
        );
        // A map in play: a blue dot left of the digits (address colour; shape = state).
        if self.tempo_table().is_some() {
            p.circle_filled(pos2(tx - 6.0, top + h / 2.0), 2.0, t::enc_blue());
        }
        self.tempo_steppers(ui, steppers);
    }

    /// ▲▼ on the LCD: ±1 BPM, Shift ±0.1; held, they repeat. One undo step per press.
    fn tempo_steppers(&mut self, ui: &mut Ui, rect: Rect) {
        let tr = self.tr();
        let half = rect.height() / 2.0;
        let (shift, now) = ui.input(|i| (i.modifiers.shift, i.time));
        for (k, up) in [(0, true), (1, false)] {
            let r = Rect::from_min_size(
                pos2(rect.left(), rect.top() + k as f32 * half),
                vec2(rect.width(), half - 1.0),
            );
            let id = ui.id().with(("tempo-step", up));
            let resp = ui.interact(r, id, Sense::click());
            let name = if up {
                tr.deck_tempo_up
            } else {
                tr.deck_tempo_down
            };
            kit::paint_button(
                ui,
                r,
                &resp,
                kit::Kind::Normal,
                true,
                name,
                |p, face, ink| {
                    let c = face.center();
                    let (a, b) = (4.0, 2.5);
                    let pts = if up {
                        vec![c + vec2(0.0, -b), c + vec2(a, b), c + vec2(-a, b)]
                    } else {
                        vec![c + vec2(0.0, b), c + vec2(-a, -b), c + vec2(a, -b)]
                    };
                    p.add(Shape::convex_polygon(pts, ink, Stroke::NONE));
                },
            );
            let resp = kit::bar_hint(
                resp,
                crate::i18n::fill(tr.deck_tempo_step_tip, &[("name", name)]),
            );
            // Press: one step and an undo point; held past 0.4 s it repeats every 60 ms.
            let held: Option<f64> = ui.data(|d| d.get_temp(id));
            let mut steps = 0;
            if resp.is_pointer_button_down_on() {
                match held {
                    None => {
                        self.checkpoint();
                        steps = 1;
                        ui.data_mut(|d| d.insert_temp(id, now + 0.4));
                    }
                    Some(next) if now >= next => {
                        steps = 1;
                        ui.data_mut(|d| d.insert_temp(id, now + 0.06));
                    }
                    _ => {}
                }
                ui.ctx().request_repaint();
            } else if held.is_some() {
                ui.data_mut(|d| d.remove::<f64>(id));
            }
            if steps > 0 {
                let d = if shift { 0.1 } else { 1.0 } * if up { 1.0 } else { -1.0 };
                let tempo = (((self.edited_tempo() + d) * 10.0).round() / 10.0).clamp(40.0, 300.0);
                if tempo != self.edited_tempo() {
                    self.set_edited_tempo(tempo);
                    self.publish();
                    kit::note_tweaked(ui.ctx(), keyframexl::automation::Target::Tempo);
                    self.say(
                        Tone::Quiet,
                        crate::i18n::fill(tr.status_tempo_set, &[("bpm", &format!("{tempo:.1}"))]),
                    );
                }
            }
        }
    }

    /// FL tempo field: drag up/down (Shift fine), wheel ±1 BPM (Shift ±0.1),
    /// double-click to type, right-click to reset. One undo step per gesture.
    fn tempo_field(&mut self, ui: &mut Ui, rect: Rect, p: &egui::Painter) {
        let tr = self.tr();
        let r = ui.interact(rect, ui.id().with("tempo-field"), Sense::click_and_drag());
        let type_id = ui.id().with("tempo-type");
        let wheel_id = ui.id().with("tempo-wheel");
        let now = ui.input(|i| i.time);
        if r.hovered() {
            p.rect_stroke(
                rect,
                4.0,
                Stroke::new(1.0_f32, t::line()),
                egui::StrokeKind::Inside,
            );
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let before = self.edited_tempo();
        let mut tempo = before;
        let digit_id = r.id.with("tempo-digit");
        let fractional = ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|pos| tempo_fractional(rect, pos.x));
        if r.drag_started() {
            self.checkpoint();
            ui.data_mut(|d| {
                d.insert_temp(digit_id, fractional);
                d.insert_temp(r.id.with("tempo-drag-remainder"), 0.0_f32);
            });
        }
        let drag = kit::captured_drag(ui, &r);
        let drag_fractional = ui
            .data(|d| d.get_temp::<bool>(digit_id))
            .unwrap_or(fractional);
        let remainder_id = r.id.with("tempo-drag-remainder");
        let motion = ui.data(|d| d.get_temp::<f32>(remainder_id)).unwrap_or(0.0) - drag.y;
        let steps = (motion / 5.0).trunc();
        ui.data_mut(|d| d.insert_temp(remainder_id, motion - steps * 5.0));
        tempo += steps as f64 * if drag_fractional { 0.1 } else { 1.0 };
        if r.hovered() {
            // Count notches from the raw delta (egui spreads the smooth one
            // over frames, and per-frame rounding would lose the tail).
            let d = ui.input_mut(|i| {
                let d = i.raw_scroll_delta.y;
                i.raw_scroll_delta = egui::Vec2::ZERO;
                i.smooth_scroll_delta = egui::Vec2::ZERO;
                d
            });
            if d != 0.0 {
                // A run of wheel turns is one undo step.
                let last: f64 = ui.data(|m| m.get_temp(wheel_id)).unwrap_or(-10.0);
                if now - last > 0.6 {
                    self.checkpoint();
                }
                ui.data_mut(|m| m.insert_temp(wheel_id, now));
                tempo += (d / 50.0) as f64 * if fractional { 0.1 } else { 1.0 };
            }
        }
        let mut reset_tempo = false;
        let mut paste_tempo: Option<f64> = None;
        let bpm_clip_id = egui::Id::new("kfxl-tempo-clip");
        r.context_menu(|ui| {
            kit::menu_style(ui);
            let default_bpm = "120.0 BPM";
            if ui
                .button(tr.kit_reset)
                .on_hover_text(crate::i18n::fill(
                    tr.kit_reset_back_to,
                    &[("value", default_bpm)],
                ))
                .clicked()
            {
                reset_tempo = true;
                ui.close_menu();
            }
            if ui.button(tr.kit_type_value).clicked() {
                ui.data_mut(|m| m.insert_temp(type_id, String::new()));
                ui.close_menu();
            }
            ui.separator();
            if ui.button(tr.kit_copy_value).clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(bpm_clip_id, before));
                ui.ctx().copy_text(format!("{before:.1}"));
                ui.close_menu();
            }
            let copied: Option<f64> = ui.ctx().data(|d| d.get_temp(bpm_clip_id));
            let paste = ui.add_enabled(copied.is_some(), egui::Button::new(tr.kit_paste_value));
            if let Some(v) = copied
                && paste.clicked()
            {
                paste_tempo = Some(v);
                ui.close_menu();
            }
            ui.separator();
            kit::auto_menu_item(ui, keyframexl::automation::Target::Tempo);
        });
        if reset_tempo {
            self.checkpoint();
            tempo = 120.0;
        } else if let Some(v) = paste_tempo {
            self.checkpoint();
            tempo = v;
        }
        if r.double_clicked() {
            // Empty with the current tempo as a hint: typing replaces it.
            ui.data_mut(|m| m.insert_temp(type_id, String::new()));
        }
        if let Some(mut text) = ui.data(|m| m.get_temp::<String>(type_id)) {
            let te = ui.put(
                rect.shrink(4.0),
                egui::TextEdit::singleline(&mut text)
                    .font(t::mono(16.0))
                    .hint_text(format!("{before:.1}"))
                    .desired_width(rect.width() - 8.0),
            );
            te.request_focus();
            let (enter, esc) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if enter && text.trim().is_empty() {
                ui.data_mut(|m| m.remove::<String>(type_id));
            } else if enter {
                match text.trim().replace(',', ".").parse::<f64>() {
                    Ok(v) if (40.0..=300.0).contains(&v) => {
                        self.checkpoint();
                        tempo = v;
                        ui.data_mut(|m| m.remove::<String>(type_id));
                    }
                    _ => {
                        self.say(Tone::Bad, tr.status_tempo_range_err);
                        ui.data_mut(|m| m.insert_temp(type_id, text));
                    }
                }
            } else if esc || te.lost_focus() {
                ui.data_mut(|m| m.remove::<String>(type_id));
            } else {
                ui.data_mut(|m| m.insert_temp(type_id, text));
            }
        }
        let tempo = (tempo * 10.0).round() / 10.0;
        let tempo = tempo.clamp(40.0, 300.0);
        if tempo != before {
            self.set_edited_tempo(tempo);
            self.publish();
            kit::note_tweaked(ui.ctx(), keyframexl::automation::Target::Tempo);
            let bpm_s = format!("{tempo:.1}");
            if self.tempo_table().is_some() {
                let at = self.playhead_tick();
                self.say(
                    Tone::Quiet,
                    crate::i18n::fill(
                        tr.status_tempo_event_set,
                        &[("pos", &super::roll::bar_pos(at)), ("bpm", &bpm_s)],
                    ),
                );
            } else {
                self.say(
                    Tone::Quiet,
                    crate::i18n::fill(tr.status_tempo_set, &[("bpm", &bpm_s)]),
                );
            }
        }
        kit::bar_hint(r, tr.deck_tempo_field_tip);
    }
}

/// Real width of a block at 100% UI scale (measured from the allocations
/// each block makes, widest language), used only to decide what a narrow
/// window clips. Row 1 at 1366 px: the fixed blocks plus the scrubber's
/// 90 px floor exactly fill the inner width.
fn block_min_width(block: DeckBlock) -> f32 {
    match block {
        DeckBlock::Transport => 148.0,
        DeckBlock::Mode => 140.0,
        DeckBlock::Lcd => 244.0,
        DeckBlock::Tap => 54.0,
        DeckBlock::Toggles => 114.0,
        DeckBlock::MidiTools => 74.0,
        DeckBlock::Scrub => 90.0,
        DeckBlock::History => 92.0,
        DeckBlock::Master => 62.0,
        DeckBlock::Meters => 140.0,
        DeckBlock::Monitor => 116.0,
        DeckBlock::Windows => 490.0,
        DeckBlock::Snap => 110.0,
        DeckBlock::Pattern => 234.0,
        DeckBlock::Workspaces => 320.0,
        DeckBlock::Hint => 0.0,
    }
}

/// Blocks a too-narrow row drops, in order (P5 §5.4). Transport, Pattern
/// and Snap are never dropped: without them the deck cannot be driven.
const CLIP_ORDER: [DeckBlock; 13] = [
    DeckBlock::Hint,
    DeckBlock::Workspaces,
    DeckBlock::Scrub,
    DeckBlock::History,
    DeckBlock::MidiTools,
    DeckBlock::Tap,
    DeckBlock::Master,
    DeckBlock::Toggles,
    DeckBlock::Windows,
    DeckBlock::Meters,
    DeckBlock::Monitor,
    DeckBlock::Mode,
    DeckBlock::Lcd,
];

/// The blocks of a row that fit `width`, dropping the lowest priority
/// blocks first instead of cutting a block in half.
fn clipped_blocks(blocks: &[DeckBlock], width: f32) -> Vec<DeckBlock> {
    let mut shown = blocks.to_vec();
    let total = |shown: &[DeckBlock]| -> f32 {
        shown.iter().map(|b| block_min_width(*b)).sum::<f32>()
            + 6.0 * (shown.len().saturating_sub(1) as f32)
    };
    for block in CLIP_ORDER {
        if total(&shown) <= width {
            break;
        }
        if let Some(pos) = shown.iter().position(|b| *b == block) {
            shown.remove(pos);
        }
    }
    shown
}

fn tempo_fractional(rect: Rect, x: f32) -> bool {
    let advance = kit::seg_digit_w(18.0) + 18.0 * 0.26;
    x >= rect.left() + 10.0 + 3.0 * advance
}

/// Nearest note (non-automation) pattern before / after `from` in list order.
/// Automation clips live in the playlist only (FL): ◀ / ▶ never land on them.
fn prev_note_pattern(
    patterns: &[std::sync::Arc<keyframexl::sequence::Pattern>],
    from: usize,
) -> Option<usize> {
    (0..from.min(patterns.len()))
        .rev()
        .find(|&i| patterns[i].automation.is_none())
}

fn next_note_pattern(
    patterns: &[std::sync::Arc<keyframexl::sequence::Pattern>],
    from: usize,
) -> Option<usize> {
    (from.saturating_add(1)..patterns.len()).find(|&i| patterns[i].automation.is_none())
}

#[cfg(test)]
mod tempo_digit_tests {
    use super::*;
    #[test]
    fn fractional_digit_starts_after_three_digits() {
        let rect = Rect::from_min_size(egui::pos2(100.0, 0.0), egui::vec2(100.0, 30.0));
        let boundary = 110.0 + 3.0 * (kit::seg_digit_w(18.0) + 18.0 * 0.26);
        assert!(!tempo_fractional(rect, boundary - 0.1));
        assert!(tempo_fractional(rect, boundary));
    }
}

#[cfg(test)]
mod note_step_tests {
    use super::{next_note_pattern, prev_note_pattern};
    use keyframexl::automation::{Envelope, Target};
    use keyframexl::sequence::Pattern;

    fn notes(id: u64) -> Pattern {
        Pattern::new(id, &format!("Pattern {id}"))
    }

    fn auto(id: u64) -> Pattern {
        let mut p = Pattern::new(id, "Auto");
        p.automation = Some(Envelope::flat(
            Target::MixerVolume { track: 0 },
            0.5,
            p.length,
        ));
        p
    }

    #[test]
    fn steppers_skip_automation_clips() {
        let ps: Vec<std::sync::Arc<_>> = vec![
            notes(1).into(),
            auto(2).into(),
            notes(3).into(),
            auto(4).into(),
        ];
        assert_eq!(prev_note_pattern(&ps, 2), Some(0));
        assert_eq!(next_note_pattern(&ps, 0), Some(2));
        // At the last note pattern there is no next note: + makes a new one.
        assert_eq!(next_note_pattern(&ps, 2), None);
        assert_eq!(prev_note_pattern(&ps, 0), None);
        // From an automation clip both directions find the nearest notes.
        assert_eq!(prev_note_pattern(&ps, 1), Some(0));
        assert_eq!(next_note_pattern(&ps, 1), Some(2));
        // A trailing automation clip still counts as the end.
        let ps: Vec<std::sync::Arc<_>> = vec![notes(1).into(), auto(2).into()];
        assert_eq!(next_note_pattern(&ps, 0), None);
    }
}

#[cfg(test)]
mod clip_tests {
    use super::{DeckBlock, clipped_blocks};

    #[test]
    fn full_rows_fit_the_default_window_width() {
        // 1366 px laptop window minus the two 16 px page margins: every
        // block of both rows fits, the scrubber at its 90 px floor.
        let row1 = clipped_blocks(&DeckBlock::DEFAULT_ROW1, 1366.0 - 32.0);
        assert_eq!(row1, DeckBlock::DEFAULT_ROW1.to_vec());
        let row2 = clipped_blocks(&DeckBlock::DEFAULT_ROW2, 1366.0 - 32.0);
        assert_eq!(row2, DeckBlock::DEFAULT_ROW2.to_vec());
    }

    #[test]
    fn minimum_window_clips_optional_blocks_cleanly() {
        // 1180 px window minus the two 16 px page margins: the scrubber
        // and history drop from row 1, workspaces and the hint bar from
        // row 2, and nothing is cut in half.
        let row1 = clipped_blocks(&DeckBlock::DEFAULT_ROW1, 1180.0 - 32.0);
        assert!(!row1.contains(&DeckBlock::Scrub));
        assert!(!row1.contains(&DeckBlock::History));
        for block in [
            DeckBlock::Transport,
            DeckBlock::Mode,
            DeckBlock::Lcd,
            DeckBlock::Tap,
            DeckBlock::Toggles,
            DeckBlock::MidiTools,
            DeckBlock::Master,
            DeckBlock::Meters,
            DeckBlock::Monitor,
        ] {
            assert!(row1.contains(&block), "{block:?} survives at 1180 px");
        }
        let row2 = clipped_blocks(&DeckBlock::DEFAULT_ROW2, 1180.0 - 32.0);
        assert_eq!(
            row2,
            vec![DeckBlock::Windows, DeckBlock::Snap, DeckBlock::Pattern]
        );
    }

    #[test]
    fn narrow_rows_drop_low_priority_blocks_first() {
        let shown = clipped_blocks(&DeckBlock::DEFAULT_ROW1, 700.0);
        assert!(!shown.contains(&DeckBlock::Scrub));
        assert!(!shown.contains(&DeckBlock::History));
        assert!(!shown.contains(&DeckBlock::MidiTools));
        assert!(!shown.contains(&DeckBlock::Tap));
        assert!(!shown.contains(&DeckBlock::Master));
        assert!(!shown.contains(&DeckBlock::Toggles));
        assert!(!shown.contains(&DeckBlock::Meters));
        assert!(shown.contains(&DeckBlock::Transport));
        assert!(shown.contains(&DeckBlock::Mode));
        assert!(shown.contains(&DeckBlock::Lcd));
        assert!(shown.contains(&DeckBlock::Monitor));

        let shown = clipped_blocks(&DeckBlock::DEFAULT_ROW2, 100.0);
        assert_eq!(shown, vec![DeckBlock::Snap, DeckBlock::Pattern]);

        // Even at absurd widths the never-clipped blocks stay.
        let shown = clipped_blocks(&DeckBlock::DEFAULT_ROW1, 10.0);
        assert_eq!(shown, vec![DeckBlock::Transport]);
    }
}
