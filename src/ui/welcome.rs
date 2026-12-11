//! Welcome screen: the hub shown at startup (and from `HELP → Welcome`).
//!
//! Recent projects and quick actions on the left; starting points on the
//! right (project templates, KeyFrame Tide factory presets, Forge recipes).
//! `show_welcome` owns no app state: it draws, and returns what was picked.
//! The caller acts on the returned [`WelcomeAction`], so the whole screen runs
//! in a headless egui context for tests.

use super::kit;
use crate::i18n::Strings;
use crate::theme as t;
use eframe::egui::{
    self, Align, Align2, CornerRadius, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2,
    vec2,
};
use egui_phosphor::regular::{
    DISC, GAME_CONTROLLER, LIGHTNING, MICROPHONE_STAGE, MUSIC_NOTES, SPEAKER_HIGH, SQUARES_FOUR,
    VINYL_RECORD, WAVE_SAWTOOTH, WAVE_SINE, WAVEFORM, WIND,
};
use keyframexl::{
    forge::{ForgeSound, recipes::Recipe},
    fx::{FxKind, FxSlot},
    sequence::{BAR, InstrumentKind, Note, STEP, STEP_PITCH, Song, default_tempo},
    synth::SynthPatch,
    vocal::{Voice, install},
};
use std::path::{Path, PathBuf};

const BRAND_TITLE: &str = "KeyFrameXL"; // i18n: ignore

// ------------------------------------------------------------- templates

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateKind {
    EmptyBeat,
    DemoBeat,
    TideStudio,
    ForgeSfx,
    VocalSession,
    BlankMinimal,
}

impl TemplateKind {
    pub const ALL: [TemplateKind; 6] = [
        TemplateKind::EmptyBeat,
        TemplateKind::DemoBeat,
        TemplateKind::TideStudio,
        TemplateKind::ForgeSfx,
        TemplateKind::VocalSession,
        TemplateKind::BlankMinimal,
    ];

    pub fn channel_count(self) -> usize {
        match self {
            TemplateKind::EmptyBeat => 4,
            TemplateKind::DemoBeat => 4,
            TemplateKind::TideStudio => 6,
            TemplateKind::ForgeSfx => 1,
            TemplateKind::VocalSession => 5,
            TemplateKind::BlankMinimal => 1,
        }
    }

    /// Channel count and tempo, as the card prints them.
    pub fn tag(self, tr: &Strings) -> String {
        format!("{} {} · 120 BPM", self.channel_count(), tr.tpl_tag_ch)
    }

    /// Phosphor icon for the row's leading slot.
    fn icon(self) -> &'static str {
        match self {
            TemplateKind::EmptyBeat => SQUARES_FOUR,
            TemplateKind::DemoBeat => MUSIC_NOTES,
            TemplateKind::TideStudio => WAVE_SINE,
            TemplateKind::ForgeSfx => GAME_CONTROLLER,
            TemplateKind::VocalSession => MICROPHONE_STAGE,
            TemplateKind::BlankMinimal => WAVEFORM,
        }
    }
}

/// A project with no channels: only the first empty pattern and the mixer.
fn bare_song() -> Song {
    let mut song = Song::default();
    song.instruments.clear();
    song.tempo = default_tempo();
    song
}

/// Route a channel to mixer insert `insert` and name that insert.
fn route(song: &mut Song, channel: u64, insert: usize, name: &str, fx: &[FxKind]) {
    if let Some(i) = song.instruments.iter_mut().find(|i| i.id == channel) {
        i.mixer = insert as u16;
    }
    let track = &mut song.mixer[insert];
    track.name = name.into();
    track.fx = fx.iter().map(|k| FxSlot::new(*k)).collect();
}

fn tide_channel(song: &mut Song, name: &str, preset: usize) -> u64 {
    song.add_channel(
        name,
        InstrumentKind::Synth {
            patch: SynthPatch::factory(preset),
        },
    )
}

fn forge_channel(song: &mut Song, recipe: Recipe) -> u64 {
    song.add_channel(
        recipe.label(),
        InstrumentKind::Forge {
            sound: ForgeSound::new(recipe.patch()),
        },
    )
}

/// The first installed voicebank (Teto first), or an empty voice to pick later.
fn default_voice() -> Voice {
    let banks = install::installed();
    let pick = banks
        .iter()
        .find(|b| b.name.contains("テト") || b.name.to_lowercase().contains("teto"))
        .or(banks.first());
    match pick {
        Some(b) => Voice::new(&b.path.to_string_lossy(), &b.name),
        None => Voice::new("", ""),
    }
}

pub fn build_template(kind: TemplateKind) -> Song {
    let song = match kind {
        TemplateKind::EmptyBeat => Song::default(),
        TemplateKind::DemoBeat => Song::demo(),
        TemplateKind::TideStudio => {
            let mut song = Song::default();
            let pad = tide_channel(&mut song, "Soft Pad", 1);
            let bass = tide_channel(&mut song, "Bass", 3);
            route(&mut song, pad, 5, "Pad", &[FxKind::Reverb]);
            route(&mut song, bass, 6, "Bass", &[FxKind::Delay]);
            for pitch in [60, 63, 67] {
                song.add_note(1, Note::new(pad, 0, BAR, pitch, 90));
            }
            song.add_note(1, Note::new(bass, 0, BAR, 36, 100));
            song
        }
        TemplateKind::ForgeSfx => {
            let mut song = bare_song();
            let id = forge_channel(&mut song, Recipe::Jump);
            song.mixer[0].fx = vec![FxSlot::new(FxKind::Limiter)];
            for step in [0, 8] {
                song.add_note(1, Note::new(id, step * STEP, STEP, STEP_PITCH, 100));
            }
            song
        }
        TemplateKind::VocalSession => {
            let mut song = Song::default();
            let id = song.add_channel(
                "Vocal",
                InstrumentKind::Vocal {
                    voice: default_voice(),
                },
            );
            route(
                &mut song,
                id,
                5,
                "Vocal",
                &[FxKind::ParamEq, FxKind::Compressor, FxKind::Reverb],
            );
            song
        }
        TemplateKind::BlankMinimal => {
            let mut song = bare_song();
            song.add_sampler("Sampler 1");
            song
        }
    };
    debug_assert!(song.validate().is_ok());
    song
}

/// A clean project whose only channel is KeyFrame Tide on factory preset
/// `preset_idx`, with four notes to hear it by.
pub fn build_tide_preset_song(preset_idx: usize) -> Song {
    let idx = preset_idx.min(SynthPatch::PRESETS.len() - 1);
    let name = SynthPatch::PRESETS[idx];
    let mut song = bare_song();
    let id = tide_channel(&mut song, name, idx);
    for (step, pitch) in [(0, 60), (4, 63), (8, 67), (12, 72)] {
        song.add_note(1, Note::new(id, step * STEP, 3 * STEP, pitch, 100));
    }
    song.info.title = name.into();
    debug_assert!(song.validate().is_ok());
    song
}

/// Forge recipe names, in the order `build_forge_recipe_song` takes.
pub fn forge_recipe_names() -> Vec<&'static str> {
    Recipe::ALL.iter().map(|r| r.label()).collect()
}

/// A clean project whose only channel is a Forge sound on recipe `recipe_idx`.
pub fn build_forge_recipe_song(recipe_idx: usize) -> Song {
    let recipe = Recipe::ALL[recipe_idx.min(Recipe::ALL.len() - 1)];
    let mut song = bare_song();
    let id = forge_channel(&mut song, recipe);
    song.mixer[0].fx = vec![FxSlot::new(FxKind::Limiter)];
    song.add_note(1, Note::new(id, 0, STEP, STEP_PITCH, 100));
    song.info.title = recipe.label().into();
    debug_assert!(song.validate().is_ok());
    song
}

// ----------------------------------------------------------------- state

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WelcomeTab {
    #[default]
    Templates,
    Genres,
    Tide,
    Forge,
}

#[derive(Clone, Debug, Default)]
pub struct WelcomeState {
    pub tab: WelcomeTab,
    pub query: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WelcomeAction {
    NewProject,
    OpenProject,
    OpenRecent(PathBuf),
    ImportBundle,
    ImportFlp,
    OpenSettings,
    OpenUpdater,
    LoadTemplate(TemplateKind),
    LoadTidePreset(usize),
    LoadForgeRecipe(usize),
    LoadGenre(keyframexl::genres::Genre),
    Close,
}

// ---------------------------------------------------------------- layout

const MODAL_W: f32 = 880.0;
const MODAL_H: f32 = 560.0;
const HEADER_H: f32 = 44.0;
const FOOTER_H: f32 = 36.0;
const LEFT_W: f32 = 296.0;
const LEFT_W_NARROW: f32 = 252.0;
/// Below this the rail stacks over the deck instead of squeezing both.
const STACK_W: f32 = 620.0;
const PAD: f32 = 16.0;
const GAP: f32 = 10.0;
const ROW_H: f32 = 40.0;
const ACTION_H: f32 = kit::TOOL_H;
const ACTION_GAP: f32 = 6.0;
/// New project (34) + gap + two rows of paired secondary actions (26 each).
const ACTIONS_H: f32 = kit::CONTROL_H + ACTION_GAP + 2.0 * ACTION_H + ACTION_GAP;
const DECK_ROW_H: f32 = 50.0;
const LIST_ROW_H: f32 = 32.0;

pub fn show_welcome(
    ctx: &egui::Context,
    state: &mut WelcomeState,
    tr: &Strings,
    recent: &[PathBuf],
    show_on_startup: &mut bool,
    update_version: Option<&str>,
) -> Option<WelcomeAction> {
    let mut action: Option<WelcomeAction> = None;
    let screen = ctx.screen_rect();
    let size = vec2(
        MODAL_W.min((screen.width() - 32.0).max(480.0)),
        MODAL_H.min((screen.height() - 32.0).max(380.0)),
    );
    let frame = egui::Frame::new()
        .fill(t::bg())
        .stroke(Stroke::new(1.5_f32, t::edge()))
        .corner_radius(10.0);
    egui::Modal::new(egui::Id::new("kfxl-welcome"))
        .backdrop_color(t::shadow().gamma_multiply(0.7))
        .frame(frame)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let (modal, r) = ui.allocate_exact_size(size, Sense::hover());
            r.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Other, true, tr.welcome_window_title)
            });
            header(ui, modal, tr, update_version, &mut action);
            let body_top = modal.top() + HEADER_H;
            let body_bottom = modal.bottom() - FOOTER_H;
            let body_h = (body_bottom - body_top).max(0.0);
            let (left, right) = if size.x < STACK_W {
                let left_h = (body_h * 0.45).clamp(170.0, 282.0).min(body_h);
                let left = Rect::from_min_max(
                    pos2(modal.left(), body_top),
                    pos2(modal.right(), body_top + left_h),
                );
                let right = Rect::from_min_max(
                    pos2(modal.left(), body_top + left_h),
                    pos2(modal.right(), body_bottom),
                );
                (left, right)
            } else {
                let left_w = if size.x < 760.0 {
                    LEFT_W_NARROW
                } else {
                    LEFT_W
                };
                let left = Rect::from_min_max(
                    pos2(modal.left(), body_top),
                    pos2(modal.left() + left_w, body_bottom),
                );
                let right = Rect::from_min_max(
                    pos2(left.right(), body_top),
                    pos2(modal.right(), body_bottom),
                );
                (left, right)
            };
            left_column(ui, left, tr, recent, &mut action);
            right_column(ui, right, state, tr, &mut action);
            footer(ui, modal, tr, show_on_startup);
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action.get_or_insert(WelcomeAction::Close);
    }
    action
}

fn top_corners(r: u8) -> CornerRadius {
    CornerRadius {
        nw: r,
        ne: r,
        sw: 0,
        se: 0,
    }
}

fn header(
    ui: &mut Ui,
    modal: Rect,
    tr: &Strings,
    update_version: Option<&str>,
    action: &mut Option<WelcomeAction>,
) {
    let p = ui.painter().clone();
    let h = Rect::from_min_size(modal.min, vec2(modal.width(), HEADER_H));
    p.rect_filled(h.shrink2(vec2(1.0, 0.0)), top_corners(9), t::panel_top());
    p.line_segment(
        [
            pos2(h.left(), h.bottom() - 0.5),
            pos2(h.right(), h.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, t::line()),
    );
    kit::icon_brand(
        &p,
        Rect::from_center_size(pos2(h.left() + PAD + 13.0, h.center().y), vec2(26.0, 26.0)),
    );
    let x = h.left() + PAD + 26.0 + 10.0;
    let title_w = kit::text_width(&p, BRAND_TITLE, t::semibold(16.0));
    p.text(
        pos2(x, h.center().y),
        Align2::LEFT_CENTER,
        BRAND_TITLE,
        t::semibold(16.0),
        t::text(),
    );
    let ver_text = format!("v{}", keyframexl::version::VERSION);
    let ver_x = x + title_w + 8.0;
    let ver_w = kit::text_width(&p, &ver_text, t::mono(12.0));
    p.text(
        pos2(ver_x, h.center().y),
        Align2::LEFT_CENTER,
        &ver_text,
        t::mono(12.0),
        t::muted(),
    );
    let mut meta_right = ver_x + ver_w;
    if keyframexl::version::is_nightly() {
        let label = format!("· {}", keyframexl::version::Channel::Nightly.label());
        let w = kit::text_width(&p, &label, t::mono(12.0));
        p.text(
            pos2(meta_right + 6.0, h.center().y),
            Align2::LEFT_CENTER,
            &label,
            t::mono(12.0),
            t::faint(),
        );
        meta_right += 6.0 + w;
    }

    let close =
        Rect::from_center_size(pos2(h.right() - PAD - 14.0, h.center().y), vec2(28.0, 28.0));
    let r = ui.interact(close, ui.id().with("welcome-close"), Sense::click());
    kit::paint_button(
        ui,
        close,
        &r,
        kit::Kind::Ghost,
        true,
        tr.common_close,
        |p, face, ink| {
            p.text(
                face.center() - vec2(0.0, 1.0),
                Align2::CENTER_CENTER,
                "×",
                t::sans(20.0),
                ink,
            );
        },
    );
    if kit::tip(r.clone(), tr.welcome_close_hint).clicked() {
        action.get_or_insert(WelcomeAction::Close);
    }

    if let Some(v) = update_version {
        let label = format!("{} · v{v}", tr.welcome_update_badge);
        let font = t::mono(12.0);
        let avail = (close.left() - GAP - meta_right).max(0.0);
        let shown = kit::elide(&p, &label, font.clone(), (avail - 16.0).max(0.0));
        let w = kit::text_width(&p, &shown, font.clone()) + 16.0;
        if avail >= 48.0 {
            let pill = Rect::from_center_size(
                pos2(close.left() - GAP - w / 2.0, h.center().y),
                vec2(w, 24.0),
            );
            let r = ui.interact(pill, ui.id().with("welcome-update"), Sense::click());
            let hover = kit::hover_amount(ui, &r);
            p.rect_filled(pill, 6.0, kit::mix(t::wait_soft(), t::selection(), hover));
            p.rect_stroke(
                pill,
                6.0,
                Stroke::new(1.0_f32, t::wait()),
                egui::StrokeKind::Inside,
            );
            p.text(pill.center(), Align2::CENTER_CENTER, shown, font, t::wait());
            if kit::show_focus(ui, &r) {
                kit::focus_ring(&p, pill, 6.0);
            }
            if kit::tip(r.clone(), tr.welcome_update_hint).clicked() {
                action.get_or_insert(WelcomeAction::OpenUpdater);
            }
        }
    }
}

fn footer(ui: &mut Ui, modal: Rect, tr: &Strings, show_on_startup: &mut bool) {
    let p = ui.painter().clone();
    let f = Rect::from_min_max(pos2(modal.left(), modal.bottom() - FOOTER_H), modal.max);
    p.rect_filled(
        f.shrink2(vec2(1.0, 0.0)),
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: 9,
            se: 9,
        },
        t::panel_bottom(),
    );
    p.line_segment(
        [
            pos2(f.left(), f.top() + 0.5),
            pos2(f.right(), f.top() + 0.5),
        ],
        Stroke::new(1.0_f32, t::line()),
    );

    // Checkbox: sunken box, a check when on.
    let hint_w = kit::text_width(&p, tr.welcome_close_hint, t::mono(12.0));
    p.text(
        pos2(f.right() - PAD, f.center().y),
        Align2::RIGHT_CENTER,
        tr.welcome_close_hint,
        t::mono(12.0),
        t::faint(),
    );
    let bx = Rect::from_center_size(pos2(f.left() + PAD + 8.0, f.center().y), vec2(16.0, 16.0));
    let label_avail = (f.right() - PAD - hint_w - GAP - (bx.right() + 8.0)).max(0.0);
    let shown_label = kit::elide(&p, tr.welcome_show_on_startup, t::sans(12.0), label_avail);
    let label_w = kit::text_width(&p, &shown_label, t::sans(12.0));
    let hit = Rect::from_min_max(
        pos2(bx.left() - 2.0, f.top() + 3.0),
        pos2(bx.right() + 8.0 + label_w + 4.0, f.bottom() - 3.0),
    );
    let r = ui.interact(hit, ui.id().with("welcome-startup"), Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            true,
            *show_on_startup,
            tr.welcome_show_on_startup,
        )
    });
    kit::sunken(&p, bx, 4.0);
    if *show_on_startup {
        let c = bx.center();
        let st = Stroke::new(1.8_f32, t::text());
        p.line_segment([c + vec2(-4.0, 0.0), c + vec2(-1.5, 3.0)], st);
        p.line_segment([c + vec2(-1.5, 3.0), c + vec2(4.5, -3.5)], st);
    }
    p.text(
        pos2(bx.right() + 8.0, f.center().y),
        Align2::LEFT_CENTER,
        &shown_label,
        t::sans(12.0),
        if r.hovered() { t::text() } else { t::muted() },
    );
    if kit::show_focus(ui, &r) {
        kit::focus_ring(&p, bx, 4.0);
    }
    if r.clicked() {
        *show_on_startup = !*show_on_startup;
    }
}

// ------------------------------------------------------------ left column

fn left_column(
    ui: &mut Ui,
    col: Rect,
    tr: &Strings,
    recent: &[PathBuf],
    action: &mut Option<WelcomeAction>,
) {
    let p = ui.painter().clone();
    p.rect_filled(
        col.shrink2(vec2(1.0, 0.0)),
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: 9,
            se: 0,
        },
        t::side(),
    );
    p.line_segment(
        [
            pos2(col.right() - 0.5, col.top()),
            pos2(col.right() - 0.5, col.bottom()),
        ],
        Stroke::new(1.0_f32, t::line()),
    );
    // Seam under the rail when it stacks over the deck (wide mode: this
    // coincides with the footer seam painted later).
    p.line_segment(
        [
            pos2(col.left(), col.bottom() - 0.5),
            pos2(col.right(), col.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, t::line()),
    );
    let inner = col.shrink(PAD);
    kit::caps(
        &p,
        pos2(inner.left(), inner.top() + 9.0),
        Align2::LEFT_CENTER,
        tr.welcome_recent_heading,
        12.0,
        t::muted(),
    );

    // Actions pinned to the bottom, over a 1 px seam: the one brand
    // hero, then four quiet secondaries in a 2x2 grid.
    let actions = Rect::from_min_max(pos2(inner.left(), inner.bottom() - ACTIONS_H), inner.max);
    p.line_segment(
        [
            pos2(inner.left(), actions.top() - 8.0),
            pos2(inner.right(), actions.top() - 8.0),
        ],
        Stroke::new(1.0_f32, t::line()),
    );
    let mut aui = ui.new_child(UiBuilder::new().max_rect(actions));
    aui.spacing_mut().item_spacing = vec2(0.0, ACTION_GAP);
    let hero = kit::button_sized(
        &mut aui,
        vec2(inner.width(), kit::CONTROL_H),
        kit::Kind::Brand,
        true,
        tr.welcome_new_project,
        |p, face, ink| {
            p.text(
                face.center(),
                Align2::CENTER_CENTER,
                tr.welcome_new_project,
                t::medium(14.0),
                ink,
            );
        },
    );
    if hero.clicked() {
        action.get_or_insert(WelcomeAction::NewProject);
    }
    let rows = [
        (tr.welcome_open_project, WelcomeAction::OpenProject),
        (tr.welcome_import_bundle, WelcomeAction::ImportBundle),
        (tr.welcome_import_flp, WelcomeAction::ImportFlp),
        (tr.welcome_settings, WelcomeAction::OpenSettings),
    ];
    let bw = ((inner.width() - ACTION_GAP) / 2.0).floor();
    for pair in rows.chunks(2) {
        aui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(ACTION_GAP, 0.0);
            for (label, act) in pair {
                let shown = kit::elide(ui.painter(), label, t::sans(12.0), (bw - 16.0).max(0.0));
                let r = kit::button_sized(
                    ui,
                    vec2(bw, ACTION_H),
                    kit::Kind::Normal,
                    true,
                    label,
                    |p, face, ink| {
                        p.text(
                            face.center(),
                            Align2::CENTER_CENTER,
                            &shown,
                            t::sans(12.0),
                            ink,
                        );
                    },
                );
                if kit::tip(r.clone(), *label).clicked() {
                    action.get_or_insert(act.clone());
                }
            }
        });
    }

    let list_top = inner.top() + 26.0;
    let list_bottom = (actions.top() - GAP - 8.0).max(list_top);
    let list = Rect::from_min_max(
        pos2(inner.left(), list_top),
        pos2(inner.right(), list_bottom),
    );
    let mut lui = ui.new_child(
        UiBuilder::new()
            .max_rect(list)
            .layout(Layout::top_down(Align::Min)),
    );
    if recent.is_empty() {
        lui.label(
            RichText::new(tr.welcome_recent_empty)
                .font(t::sans(12.0))
                .color(t::muted()),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("welcome-recent")
        .auto_shrink([false, false])
        .show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            for (i, path) in recent.iter().enumerate() {
                if recent_row(ui, i, path, tr) {
                    action.get_or_insert(WelcomeAction::OpenRecent(path.clone()));
                }
            }
        });
}

/// Home folder shortened to `~`.
fn short_dir(path: &Path) -> String {
    let dir = path.parent().unwrap_or(path);
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = dir.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rest.display())
        };
    }
    dir.display().to_string()
}

fn recent_row(ui: &mut Ui, i: usize, path: &Path, tr: &Strings) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let missing = !path.exists();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &stem));
    let _ = i;
    let p = ui.painter();
    if r.hovered() || r.has_focus() {
        p.rect_filled(rect, 6.0, t::selection());
    }
    let badge_w = if missing {
        kit::text_width(p, &tr.welcome_recent_missing.to_uppercase(), t::mono(12.0)) + 16.0
    } else {
        0.0
    };
    let text_w = rect.width() - 24.0 - badge_w;
    let name = kit::elide(p, &stem, t::medium(13.0), text_w);
    p.text(
        pos2(rect.left() + 12.0, rect.top() + 7.0),
        Align2::LEFT_TOP,
        name,
        t::medium(13.0),
        if missing { t::muted() } else { t::text() },
    );
    let dir = kit::elide(p, &short_dir(path), t::mono(11.0), text_w);
    p.text(
        pos2(rect.left() + 12.0, rect.top() + 25.0),
        Align2::LEFT_TOP,
        dir,
        t::mono(11.0),
        t::faint(),
    );
    if missing {
        p.text(
            pos2(rect.right() - 10.0, rect.top() + 14.0),
            Align2::RIGHT_CENTER,
            tr.welcome_recent_missing.to_uppercase(),
            t::mono(11.0),
            t::bad(),
        );
    }
    if kit::show_focus(ui, &r) {
        kit::focus_ring(ui.painter(), rect, 6.0);
    }
    if missing {
        kit::tip(r.clone(), tr.welcome_recent_missing_hint);
    } else {
        kit::tip(r.clone(), path.display().to_string());
    }
    r.clicked()
}

// ----------------------------------------------------------- right column

fn right_column(
    ui: &mut Ui,
    col: Rect,
    state: &mut WelcomeState,
    tr: &Strings,
    action: &mut Option<WelcomeAction>,
) {
    let p = ui.painter().clone();
    let inner = col.shrink(PAD);
    kit::caps(
        &p,
        pos2(inner.left(), inner.top() + 9.0),
        Align2::LEFT_CENTER,
        tr.welcome_templates_heading,
        12.0,
        t::muted(),
    );
    let q = state.query.trim().to_lowercase();
    // Visible counts per tab, so the filter is honest about what remains.
    let count = match state.tab {
        WelcomeTab::Templates => TemplateKind::ALL.len(),
        WelcomeTab::Genres => keyframexl::genres::Genre::ALL
            .iter()
            .filter(|g| genre_matches(**g, tr, &q))
            .count(),
        WelcomeTab::Tide => SynthPatch::PRESETS
            .iter()
            .enumerate()
            .filter(|(i, n)| tide_matches(*i, n, &q))
            .count(),
        WelcomeTab::Forge => forge_recipe_names()
            .iter()
            .filter(|n| matches_query(n, &q))
            .count(),
    };
    if inner.width() > 48.0 {
        p.text(
            pos2(inner.right(), inner.top() + 9.0),
            Align2::RIGHT_CENTER,
            format!("{count}"),
            t::mono(12.0),
            t::faint(),
        );
    }
    let mut rui = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(inner.left(), inner.top() + 26.0),
                inner.max,
            ))
            .layout(Layout::top_down(Align::Min)),
    );
    rui.spacing_mut().item_spacing = vec2(GAP, GAP);

    let tabs = [
        tr.welcome_tab_templates,
        tr.welcome_tab_genres,
        tr.welcome_tab_tide,
        tr.welcome_tab_forge,
    ];
    let selected = match state.tab {
        WelcomeTab::Templates => 0,
        WelcomeTab::Genres => 1,
        WelcomeTab::Tide => 2,
        WelcomeTab::Forge => 3,
    };
    let mut clicked = None;
    if inner.width() < 500.0 {
        if let Some(c) = egui::ScrollArea::horizontal()
            .id_salt("welcome-tabs-scroll")
            .auto_shrink([false, false])
            .max_height(kit::CONTROL_H + 4.0)
            .show(&mut rui, |ui| {
                let (c, _) = kit::chips(ui, "welcome-tabs", &tabs, selected, None);
                c
            })
            .inner
        {
            clicked = Some(c);
        }
    } else {
        let (c, _) = kit::chips(&mut rui, "welcome-tabs", &tabs, selected, None);
        clicked = c;
    }
    if let Some(i) = clicked {
        let next = [
            WelcomeTab::Templates,
            WelcomeTab::Genres,
            WelcomeTab::Tide,
            WelcomeTab::Forge,
        ][i];
        if next != state.tab {
            state.tab = next;
            state.query.clear();
        }
    }
    let q = state.query.trim().to_lowercase();

    if !matches!(state.tab, WelcomeTab::Templates) {
        search_field(&mut rui, &mut state.query, tr);
    }

    match state.tab {
        WelcomeTab::Templates => {
            egui::ScrollArea::vertical()
                .id_salt(("welcome-deck", selected))
                .auto_shrink([false, false])
                .show(&mut rui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    for kind in TemplateKind::ALL {
                        if deck_row(
                            ui,
                            tr.template_title(kind),
                            Some(tr.template_desc(kind)),
                            &kind.tag(tr),
                            kind.icon(),
                        ) {
                            action.get_or_insert(WelcomeAction::LoadTemplate(kind));
                        }
                    }
                });
        }
        WelcomeTab::Genres => {
            egui::ScrollArea::vertical()
                .id_salt(("welcome-deck", selected))
                .auto_shrink([false, false])
                .show(&mut rui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let mut any = false;
                    for g in keyframexl::genres::Genre::ALL.iter() {
                        if !genre_matches(*g, tr, &q) {
                            continue;
                        }
                        any = true;
                        let tag = format!("{:.0} BPM", g.tempo());
                        if deck_row(
                            ui,
                            tr.genre_title(*g),
                            Some(tr.genre_blurb(*g)),
                            &tag,
                            genre_icon(*g),
                        ) {
                            action.get_or_insert(WelcomeAction::LoadGenre(*g));
                        }
                    }
                    if !any {
                        ui.label(
                            RichText::new(tr.welcome_no_match)
                                .font(t::sans(13.0))
                                .color(t::muted()),
                        );
                    }
                });
        }
        WelcomeTab::Tide | WelcomeTab::Forge => {
            let names: Vec<&'static str> = if state.tab == WelcomeTab::Tide {
                SynthPatch::PRESETS.to_vec()
            } else {
                forge_recipe_names()
            };
            let items: Vec<(usize, &str)> = names
                .iter()
                .enumerate()
                .filter(|(i, n)| {
                    if state.tab == WelcomeTab::Tide {
                        tide_matches(*i, n, &q)
                    } else {
                        matches_query(n, &q)
                    }
                })
                .map(|(i, n)| (i, *n))
                .collect();
            let picked = egui::ScrollArea::vertical()
                .id_salt(("welcome-deck", selected))
                .auto_shrink([false, false])
                .show(&mut rui, |ui| {
                    if items.is_empty() {
                        ui.label(
                            RichText::new(tr.welcome_no_match)
                                .font(t::sans(13.0))
                                .color(t::muted()),
                        );
                        return None;
                    }
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let mut picked = None;
                    for (idx, name) in &items {
                        let meta = if state.tab == WelcomeTab::Tide {
                            SynthPatch::CATEGORIES.get(*idx).copied()
                        } else {
                            None
                        };
                        if deck_list_row(ui, *idx, name, meta) {
                            picked = Some(*idx);
                        }
                    }
                    picked
                })
                .inner;
            if let Some(idx) = picked {
                action.get_or_insert(if state.tab == WelcomeTab::Tide {
                    WelcomeAction::LoadTidePreset(idx)
                } else {
                    WelcomeAction::LoadForgeRecipe(idx)
                });
            }
        }
    }
}

fn matches_query(text: &str, q: &str) -> bool {
    q.is_empty() || text.to_lowercase().contains(q)
}

fn tide_matches(idx: usize, name: &str, q: &str) -> bool {
    matches_query(name, q)
        || SynthPatch::CATEGORIES
            .get(idx)
            .is_some_and(|c| matches_query(c, q))
}

/// Phosphor icon for a genre row's leading slot.
fn genre_icon(genre: keyframexl::genres::Genre) -> &'static str {
    use keyframexl::genres::Genre;
    match genre {
        Genre::LoFi => VINYL_RECORD,
        Genre::Trap => SPEAKER_HIGH,
        Genre::House => DISC,
        Genre::Synthwave => WAVE_SAWTOOTH,
        Genre::Chiptune => GAME_CONTROLLER,
        Genre::DrumAndBass => LIGHTNING,
        Genre::Ambient => WIND,
    }
}

fn genre_matches(genre: keyframexl::genres::Genre, tr: &Strings, q: &str) -> bool {
    matches_query(tr.genre_title(genre), q) || matches_query(tr.genre_blurb(genre), q)
}

fn search_field(ui: &mut Ui, query: &mut String, tr: &Strings) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let p = ui.painter().clone();
    kit::sunken(&p, rect, kit::RADIUS);
    ui.put(
        rect.shrink2(vec2(10.0, 2.0)),
        egui::TextEdit::singleline(query)
            .id(egui::Id::new("welcome-search"))
            .frame(false)
            .font(t::sans(13.0))
            .hint_text(
                RichText::new(tr.welcome_search_presets)
                    .font(t::sans(13.0))
                    .color(t::faint()),
            )
            .vertical_align(Align::Center)
            .desired_width(rect.width() - 20.0),
    );
}

/// A deck row: a leading Phosphor icon, title over a one-line description,
/// and tabular metadata at the right. Flat, with a 1 px seam; hover/focus
/// fill. The icon is `muted` at rest and `text` on hover/focus.
fn deck_row(ui: &mut Ui, title: &str, desc: Option<&str>, tag: &str, icon: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), DECK_ROW_H), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let p = ui.painter().clone();
    if r.hovered() || r.has_focus() {
        p.rect_filled(rect, 6.0, t::selection());
    }
    p.line_segment(
        [
            pos2(rect.left(), rect.bottom() - 0.5),
            pos2(rect.right(), rect.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, t::line()),
    );
    let dy = if r.is_pointer_button_down_on() {
        1.0
    } else {
        0.0
    };
    let slot = Rect::from_center_size(
        pos2(rect.left() + 18.0, rect.center().y + dy),
        vec2(28.0, 28.0),
    );
    let icon_color = if r.hovered() || r.has_focus() {
        t::text()
    } else {
        t::muted()
    };
    p.text(
        slot.center(),
        Align2::CENTER_CENTER,
        icon,
        t::icon(18.0),
        icon_color,
    );
    let tag_w = if tag.is_empty() {
        0.0
    } else {
        kit::text_width(&p, tag, t::mono(11.0))
    };
    let text_w = (rect.width() - 40.0 - tag_w - if tag.is_empty() { 0.0 } else { 12.0 }).max(0.0);
    let tx = rect.left() + 40.0;
    p.text(
        pos2(tx, rect.top() + 9.0 + dy),
        Align2::LEFT_TOP,
        kit::elide(&p, title, t::medium(13.0), text_w),
        t::medium(13.0),
        t::text(),
    );
    if let Some(d) = desc {
        p.text(
            pos2(tx, rect.top() + 28.0 + dy),
            Align2::LEFT_TOP,
            kit::elide(&p, d, t::sans(12.0), text_w),
            t::sans(12.0),
            t::muted(),
        );
    }
    if !tag.is_empty() {
        p.text(
            pos2(rect.right() - 10.0, rect.center().y + dy),
            Align2::RIGHT_CENTER,
            tag,
            t::mono(11.0),
            t::muted(),
        );
    }
    if kit::show_focus(ui, &r) {
        kit::focus_ring(&p, rect, 6.0);
    }
    r.clicked()
}

fn deck_list_row(ui: &mut Ui, idx: usize, name: &str, meta: Option<&str>) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW_H), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let p = ui.painter().clone();
    if r.hovered() || r.has_focus() {
        p.rect_filled(rect, 6.0, t::selection());
    }
    p.line_segment(
        [
            pos2(rect.left(), rect.bottom() - 0.5),
            pos2(rect.right(), rect.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, t::line()),
    );
    let dy = if r.is_pointer_button_down_on() {
        1.0
    } else {
        0.0
    };
    let num = format!("{:02}", idx + 1);
    let num_w = kit::text_width(&p, &num, t::mono(11.0));
    let cy = rect.center().y + dy;
    p.text(
        pos2(rect.left() + 12.0, cy),
        Align2::LEFT_CENTER,
        &num,
        t::mono(11.0),
        t::faint(),
    );
    let meta_w = match meta {
        Some(m) => kit::text_width(&p, m, t::mono(11.0)).min(140.0) + 12.0,
        None => 0.0,
    };
    let name_x = rect.left() + 12.0 + num_w + 10.0;
    p.text(
        pos2(name_x, cy),
        Align2::LEFT_CENTER,
        kit::elide(
            &p,
            name,
            t::sans(13.0),
            (rect.right() - name_x - 10.0 - meta_w).max(0.0),
        ),
        t::sans(13.0),
        t::text(),
    );
    if let Some(m) = meta {
        p.text(
            pos2(rect.right() - 10.0, cy),
            Align2::RIGHT_CENTER,
            kit::elide(&p, m, t::mono(11.0), (meta_w - 12.0).max(0.0)),
            t::mono(11.0),
            t::faint(),
        );
    }
    if kit::show_focus(ui, &r) {
        kit::focus_ring(&p, rect, 6.0);
    }
    r.clicked()
}

// ----------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Vec2};
    use keyframexl::sequence::InstrumentKind as K;

    fn kinds(song: &Song) -> Vec<&'static str> {
        song.instruments
            .iter()
            .map(|i| match i.kind {
                K::Drum { .. } => "drum",
                K::Sampler { .. } => "sampler",
                K::Synth { .. } => "synth",
                K::Vocal { .. } => "vocal",
                K::Plugin { .. } => "plugin",
                K::Forge { .. } => "forge",
            })
            .collect()
    }

    #[test]
    fn every_template_builds_a_valid_song() {
        for kind in TemplateKind::ALL {
            let song = build_template(kind);
            assert_eq!(song.validate(), Ok(()), "{kind:?}");
            assert_eq!(song.tempo, 120.0, "{kind:?}");
            let k = kinds(&song);
            match kind {
                TemplateKind::EmptyBeat => {
                    assert_eq!(k, ["drum", "drum", "drum", "sampler"]);
                    assert!(song.patterns[0].notes.is_empty());
                }
                TemplateKind::DemoBeat => {
                    assert_eq!(k.len(), 4);
                    assert!(!song.patterns[0].notes.is_empty());
                }
                TemplateKind::TideStudio => {
                    assert_eq!(k.len(), 6);
                    assert_eq!(k.iter().filter(|x| **x == "synth").count(), 2);
                    assert_eq!(song.instruments[4].mixer, 5);
                    assert_eq!(song.instruments[5].mixer, 6);
                    assert_eq!(song.mixer[5].fx[0].kind, FxKind::Reverb);
                    assert_eq!(song.mixer[6].fx[0].kind, FxKind::Delay);
                }
                TemplateKind::ForgeSfx => {
                    assert_eq!(k, ["forge"]);
                    assert_eq!(song.mixer[0].fx[0].kind, FxKind::Limiter);
                    assert!(!song.patterns[0].notes.is_empty());
                }
                TemplateKind::VocalSession => {
                    assert_eq!(k.len(), 5);
                    assert_eq!(k[4], "vocal");
                    assert_eq!(song.instruments[4].mixer, 5);
                    let fx: Vec<FxKind> = song.mixer[5].fx.iter().map(|s| s.kind).collect();
                    assert_eq!(fx, [FxKind::ParamEq, FxKind::Compressor, FxKind::Reverb]);
                }
                TemplateKind::BlankMinimal => assert_eq!(k, ["sampler"]),
            }
        }
    }

    #[test]
    fn copy_covers_every_template_and_tags_match_the_songs() {
        for tr in [&crate::i18n::EN, &crate::i18n::UK] {
            for kind in TemplateKind::ALL {
                assert!(!tr.template_title(kind).is_empty());
                assert!(!tr.template_desc(kind).is_empty());
                let n = build_template(kind).instruments.len();
                assert!(
                    kind.tag(tr).starts_with(&format!("{n} {}", tr.tpl_tag_ch)),
                    "{kind:?}"
                );
            }
        }
    }

    #[test]
    fn every_tide_preset_starts_a_valid_project() {
        assert_eq!(SynthPatch::PRESETS.len(), 105);
        for i in 0..SynthPatch::PRESETS.len() {
            let song = build_tide_preset_song(i);
            assert_eq!(song.validate(), Ok(()), "preset {i}");
            assert_eq!(song.instruments.len(), 1);
            assert_eq!(song.instruments[0].name, SynthPatch::PRESETS[i]);
            let K::Synth { patch } = &song.instruments[0].kind else {
                panic!("preset {i} is not a synth");
            };
            assert_eq!(*patch, SynthPatch::factory(i));
            assert_eq!(song.info.title, SynthPatch::PRESETS[i]);
        }
    }

    #[test]
    fn every_forge_recipe_starts_a_valid_project() {
        let names = forge_recipe_names();
        assert_eq!(names.len(), Recipe::ALL.len());
        for (i, name) in names.iter().enumerate() {
            let song = build_forge_recipe_song(i);
            assert_eq!(song.validate(), Ok(()), "recipe {name}");
            assert_eq!(kinds(&song), ["forge"]);
            assert_eq!(song.instruments[0].name, *name);
        }
    }

    fn input(events: Vec<Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1366.0, 768.0))),
            events,
            ..Default::default()
        }
    }

    fn frame(
        ctx: &egui::Context,
        state: &mut WelcomeState,
        recent: &[PathBuf],
        events: Vec<Event>,
        update: Option<&str>,
    ) -> Option<WelcomeAction> {
        let mut startup = true;
        let mut out = None;
        let _ = ctx.run(input(events), |ctx| {
            out = show_welcome(ctx, state, &crate::i18n::EN, recent, &mut startup, update);
        });
        out
    }

    #[test]
    fn renders_every_tab_with_and_without_recent_projects() {
        let ctx = egui::Context::default();
        t::setup(&ctx);
        let here = std::env::current_dir().unwrap().join("Cargo.toml");
        let populated = [
            here,
            PathBuf::from("/nonexistent/folder/lost song.kfxl"),
            dirs::home_dir().unwrap_or_default().join("beat.kfxl"),
        ];
        for tab in [
            WelcomeTab::Templates,
            WelcomeTab::Genres,
            WelcomeTab::Tide,
            WelcomeTab::Forge,
        ] {
            for recent in [&[][..], &populated[..]] {
                for update in [None, Some("9.9.9")] {
                    let mut state = WelcomeState {
                        tab,
                        query: String::new(),
                    };
                    for _ in 0..3 {
                        assert_eq!(frame(&ctx, &mut state, recent, vec![], update), None);
                    }
                    // A search with no match, and one with matches.
                    state.query = "zzzz".into();
                    assert_eq!(frame(&ctx, &mut state, recent, vec![], update), None);
                    state.query = "e".into();
                    assert_eq!(frame(&ctx, &mut state, recent, vec![], update), None);
                }
            }
        }
    }

    #[test]
    fn small_windows_do_not_panic() {
        let ctx = egui::Context::default();
        t::setup(&ctx);
        for size in [Vec2::new(500.0, 400.0), Vec2::new(700.0, 500.0)] {
            for tab in [
                WelcomeTab::Templates,
                WelcomeTab::Genres,
                WelcomeTab::Tide,
                WelcomeTab::Forge,
            ] {
                let mut state = WelcomeState {
                    tab,
                    query: "zzzz".into(),
                };
                let mut startup = false;
                for _ in 0..2 {
                    let raw = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        show_welcome(ctx, &mut state, &crate::i18n::UK, &[], &mut startup, None);
                    });
                }
            }
        }
    }

    #[test]
    fn escape_closes() {
        let ctx = egui::Context::default();
        t::setup(&ctx);
        let mut state = WelcomeState::default();
        frame(&ctx, &mut state, &[], vec![], None);
        let esc = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        assert_eq!(
            frame(&ctx, &mut state, &[], vec![esc], None),
            Some(WelcomeAction::Close)
        );
    }

    fn click_at(ctx: &egui::Context, state: &mut WelcomeState, at: Pos2) -> Option<WelcomeAction> {
        let mv = Event::PointerMoved(at);
        let btn = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        frame(ctx, state, &[], vec![mv], None);
        frame(ctx, state, &[], vec![btn(true)], None);
        frame(ctx, state, &[], vec![btn(false)], None)
    }

    #[test]
    fn clicking_the_first_template_row_loads_it() {
        let ctx = egui::Context::default();
        t::setup(&ctx);
        let mut state = WelcomeState::default();
        for _ in 0..2 {
            frame(&ctx, &mut state, &[], vec![], None);
        }
        // First row: right column's top, under the heading and tab strip.
        let modal_left = (1366.0 - MODAL_W) / 2.0;
        let modal_top = (768.0 - MODAL_H) / 2.0;
        let at = pos2(
            modal_left + LEFT_W + PAD + 80.0,
            modal_top + HEADER_H + PAD + 26.0 + kit::CONTROL_H + GAP + DECK_ROW_H / 2.0,
        );
        assert_eq!(
            click_at(&ctx, &mut state, at),
            Some(WelcomeAction::LoadTemplate(TemplateKind::EmptyBeat))
        );
    }

    #[test]
    fn clicking_the_first_genre_row_loads_it() {
        let ctx = egui::Context::default();
        t::setup(&ctx);
        let mut state = WelcomeState {
            tab: WelcomeTab::Genres,
            query: String::new(),
        };
        for _ in 0..2 {
            frame(&ctx, &mut state, &[], vec![], None);
        }
        let modal_left = (1366.0 - MODAL_W) / 2.0;
        let modal_top = (768.0 - MODAL_H) / 2.0;
        // Heading + tabs + search field sit above the first genre row.
        let at = pos2(
            modal_left + LEFT_W + PAD + 80.0,
            modal_top
                + HEADER_H
                + PAD
                + 26.0
                + kit::CONTROL_H
                + GAP
                + 28.0
                + GAP
                + DECK_ROW_H / 2.0,
        );
        assert_eq!(
            click_at(&ctx, &mut state, at),
            Some(WelcomeAction::LoadGenre(keyframexl::genres::Genre::ALL[0]))
        );
    }

    #[test]
    fn clicking_new_project_is_the_hero_action() {
        let ctx = egui::Context::default();
        t::setup(&ctx);
        let mut state = WelcomeState::default();
        for _ in 0..2 {
            frame(&ctx, &mut state, &[], vec![], None);
        }
        let modal_left = (1366.0 - MODAL_W) / 2.0;
        let modal_bottom = (768.0 + MODAL_H) / 2.0;
        let at = pos2(
            modal_left + PAD + LEFT_W / 2.0,
            modal_bottom - FOOTER_H - PAD - ACTIONS_H + kit::CONTROL_H / 2.0,
        );
        assert_eq!(
            click_at(&ctx, &mut state, at),
            Some(WelcomeAction::NewProject)
        );
    }

    #[test]
    fn short_dir_uses_the_tilde() {
        if let Some(home) = dirs::home_dir() {
            assert_eq!(short_dir(&home.join("a.kfxl")), "~");
            assert_eq!(short_dir(&home.join("Music/a.kfxl")), "~/Music");
        }
        assert_eq!(short_dir(Path::new("/srv/x/a.kfxl")), "/srv/x");
    }
}
