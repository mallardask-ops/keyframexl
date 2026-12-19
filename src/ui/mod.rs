//! KeyFrameXL shell: deck (transport) on top, browser on the left, a dock of
//! editor windows in the middle (tabs, splits, floating), status line at the
//! bottom. Layout and look follow docs/ui-rules.md; surfaces are painted with `kit`.

mod app_state;
mod automation;
mod browser;
mod deck;
mod export;
mod files;
mod flp_import;
mod forge;
mod fx_response;
mod fx_views;
mod import_dialog;
mod instrument;
mod kit;
mod library;
mod manual;
mod markdown;
mod menu;
mod midi_io;
mod mixer;
mod playlist;
mod plugins_ui;
mod presets_ui;
mod project;
mod project_files;
mod rack;
pub(crate) mod record;
mod riff_machine;
pub(crate) mod roll;
mod roll_cull;
mod roll_stretch;
mod sampler;
mod script;
mod settings_ui;
mod shell;
mod shortcuts;
mod show;
mod startup;
mod synth;
mod tap;
mod tempo_lane;
mod transport;
mod updater_ui;
mod vocal;
pub(crate) mod welcome;
mod welcome_frame;
mod window_geometry;
mod workspace;

pub(crate) use project::Pending;
pub use workspace::{Cmd, Kind, Tab};

use crate::{audio::Audio, theme as t};
#[cfg(test)]
use eframe::egui::Rect;
use eframe::egui::{self, Stroke};
pub(super) use eframe::egui::{Align2, Pos2, Sense, vec2};
use keyframexl::sequence::Song;
pub(super) use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

#[cfg(test)]
pub const DECK_H: f32 = deck::ROW1_H + deck::ROW2_H;
pub const BROWSER_W: f32 = 208.0;
pub const STATUS_H: f32 = 28.0;
pub const PAGE: f32 = 16.0;
/// The Bass sampler of a new project: the piano roll opens on it.
pub const BASS: u64 = 4;

/// Piano roll tools, FL's toolbar and keys.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Tool {
    #[default]
    Draw,
    Paint,
    Delete,
    Mute,
    Slice,
    Select,
    Zoom,
    Slide,
}

impl Tool {
    pub const ALL: [Tool; 8] = [
        Tool::Draw,
        Tool::Paint,
        Tool::Delete,
        Tool::Mute,
        Tool::Slice,
        Tool::Select,
        Tool::Zoom,
        Tool::Slide,
    ];
    pub fn key(self) -> egui::Key {
        match self {
            Tool::Draw => egui::Key::P,
            Tool::Paint => egui::Key::B,
            Tool::Delete => egui::Key::D,
            Tool::Mute => egui::Key::T,
            Tool::Slice => egui::Key::C,
            Tool::Select => egui::Key::E,
            Tool::Zoom => egui::Key::Z,
            Tool::Slide => egui::Key::S,
        }
    }
}

/// Piano roll snap. A view setting: notes keep any tick; Alt skips snap.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Snap {
    Half,
    #[default]
    Step,
    Triplet,
    Beat,
    Bar,
    Off,
}
impl Snap {
    pub const ALL: [Snap; 6] = [
        Snap::Half,
        Snap::Step,
        Snap::Triplet,
        Snap::Beat,
        Snap::Bar,
        Snap::Off,
    ];
    /// Grid in ticks.
    pub fn grid(self) -> keyframexl::sequence::Tick {
        use keyframexl::sequence::{BAR, PPQ, STEP};
        match self {
            Snap::Half => STEP / 2,
            Snap::Step => STEP,
            Snap::Triplet => PPQ / 3,
            Snap::Beat => PPQ,
            Snap::Bar => BAR,
            Snap::Off => 1,
        }
    }
}

/// Which part of a window header a caller fills, see [`App::panel_header`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Slot {
    Menu,
    Tools,
}

/// Status tone. Green only for the result of an action the user just ran.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Quiet,
    Done,
    Wait,
    Bad,
}

pub struct App {
    pub(crate) song: Song,
    history: Vec<Song>,
    future: Vec<Song>,
    pub(crate) ws: workspace::Workspace,
    win_cmds: Vec<Cmd>,
    /// Tab with keyboard/pointer focus at the start of this frame.
    pub(crate) focus: Option<Tab>,
    persist: bool,
    startup_maximized: bool,
    startup_maximize_nudge_done: bool,
    startup_maximize_frames: u8,
    layout_text: String,
    layout_saved_at: f64,
    pub(crate) selected: u64,
    /// Instrument of the last focused piano roll (F7 opens it).
    pub(crate) instrument: u64,
    /// Instrument of the piano roll being drawn right now.
    pub(crate) roll_inst: u64,
    /// Piano roll scroll and zoom per instrument.
    pub(crate) roll_view: std::collections::HashMap<u64, roll::RollView>,
    /// Selected notes (ids) of the roll being edited.
    pub(crate) roll_sel: Vec<u64>,
    /// Selected slides (indices into the current pattern's `slides`, for
    /// `roll_inst`) of the roll being edited.
    pub(crate) roll_slide_sel: Vec<usize>,
    /// Cached sorted range index for piano roll culling and hit-testing.
    pub(crate) roll_index: roll_cull::RollIndex,
    riff: Option<riff_machine::Session>,
    /// Where a dropped MIDI clip lands, as drawn last frame: channel rack
    /// rows and piano rolls (screen rect, channel).
    pub(crate) midi_zones: Vec<(egui::Rect, u64)>,
    /// Playlist grid geometry from last frame for dropping audio clips:
    /// (visible grid rect, grid_left, grid_top, bar_w, lane_h).
    pub(crate) playlist_drop: Option<(egui::Rect, f32, f32, f32, f32)>,
    /// The pointer where files were just dropped (X11 asked directly: a drag
    /// from a plugin editor leaves egui's own pointer stale).
    pub(crate) drop_pointer: Option<egui::Pos2>,
    /// Length of the last note drawn, moved or resized (FL: new notes take it).
    pub(crate) last_len: Option<keyframexl::sequence::Tick>,
    /// Last clicked/resized/trimmed clip on the playlist: `(pattern_id, offset, length)`.
    pub(crate) last_clip: Option<(
        u64,
        keyframexl::sequence::Tick,
        Option<keyframexl::sequence::Tick>,
    )>,
    /// Open double-click Note Properties dialog in the piano roll.
    pub(crate) note_props: Option<roll::NotePropsDialog>,
    /// What the piano roll's event lane edits.
    pub(crate) lane_target: roll::LaneTarget,
    /// Copied notes (Ctrl+C), positions as copied.
    pub(crate) note_clip: Vec<keyframexl::sequence::Note>,
    /// Copied slides (Ctrl+C), travelling with `note_clip`.
    pub(crate) slide_clip: Vec<keyframexl::sequence::Glide>,
    /// Writing the OS clipboard marker for `note_clip` is pending (egui-winit
    /// swallows Ctrl+V while the OS clipboard holds no text).
    pending_clip_sync: bool,
    /// Signature of the `note_clip` last written to the OS clipboard.
    clip_sync_sig: u64,
    /// Other channels' notes as outlines in the piano roll.
    pub(crate) ghosts: bool,
    /// A right-drag erase already took its undo step.
    erasing: bool,
    /// Selected channels in the channel rack (FL selector).
    pub(crate) rack_sel: Vec<u64>,
    /// Channel rack graph editor shown (Ctrl+K).
    pub(crate) rack_graph: bool,
    /// Mixer: selected track and effect slot, meter levels, last meter read.
    pub(crate) mix_sel: usize,
    pub(crate) mix_slot: usize,
    /// A route cable being dragged from a strip's route button, if any.
    pub(crate) route_drag: Option<mixer::RouteDrag>,
    /// Strip rects of the last mixer frame (drop targets; tests read them too).
    pub(crate) mix_strip_rects: Vec<eframe::egui::Rect>,
    /// The insert soloed last (its lamp shows blue while the solo holds).
    pub(crate) mix_solo: Option<usize>,
    /// Colour group for new piano roll notes.
    pub(crate) note_color: u8,
    /// New piano roll notes are porta notes.
    pub(crate) porta_new: bool,
    /// Piano roll key for row highlighting (FL: Scale highlighting); None = off.
    pub(crate) roll_scale: Option<keyframexl::scale::Scale>,
    /// A channel just made for a dropped file: its sound landing joins that undo step.
    pub(crate) join_preset: Option<u64>,
    /// Automation clip (pattern id) open in the envelope editor.
    pub(crate) auto_open: Option<u64>,
    /// Last value sent to each automated plugin parameter (plugin, param).
    pub(crate) auto_sent: std::collections::HashMap<(u64, u32), f32>,
    /// Most recently tweaked automatable control (`Tools → Last tweaked`).
    pub(crate) last_tweaked: Option<keyframexl::automation::Target>,
    /// Value copied via `Tools → Last tweaked → Copy value`.
    pub(crate) auto_clipboard: Option<(keyframexl::automation::Target, f32)>,
    /// Active Multilink to controllers session (`Ctrl+J`).
    pub(crate) multilink: Option<automation::Multilink>,
    /// Live automation samples captured while Record + Play are active.
    pub(crate) auto_take: automation::AutoTake,
    /// New and moved notes land on the scale.
    pub(crate) scale_snap: bool,
    /// Armed mixer tracks, Record switch and takes in progress.
    pub(crate) rec: record::Recorder,
    /// Sound libraries found on this computer (filled in the background).
    pub(crate) libraries: library::Libraries,
    libraries_rx: Option<mpsc::Receiver<library::Libraries>>,
    /// The live note sounding while a key or the mouse is held: (id, channel, pitch).
    pub(crate) held: Option<(u64, u64, u8)>,
    live_id: u64,
    /// Live check: a MIDI file to import after the library search.
    capture_midi: Option<std::path::PathBuf>,
    /// Piano roll key held down (drawn lit).
    pub(crate) key_down: Option<u8>,
    /// Export audio dialog and the choices it remembers.
    pub(crate) export: Option<export::ExportDialog>,
    pub(crate) export_prefs: export::ExportPrefs,
    meters: Vec<f32>,
    meter_at: std::time::Instant,
    /// Browser tab: 0 project, 1 files.
    pub(crate) browser_tab: usize,
    pub(crate) files: files::Files,
    /// File being previewed and its decode in flight.
    pub(crate) previewing: Option<std::path::PathBuf>,
    preview_rx: Option<(
        std::path::PathBuf,
        mpsc::Receiver<Result<crate::audio::Preview, String>>,
    )>,
    /// Forge renders, mutations and bounces in flight.
    pub(crate) forge_jobs: forge::Jobs,
    /// Sampler editor page and zone selection per channel.
    pub(crate) sampler_view: std::collections::HashMap<u64, sampler::SamplerUi>,
    pub(crate) clip: Option<usize>,
    pub(crate) tool: Tool,
    pub(crate) snap: Snap,
    pub(crate) velocity: u8,
    pub(crate) song_mode: bool,
    /// Keep the playhead on screen while playing (FL: follow).
    pub(crate) follow: bool,
    status: (Tone, String),
    roll_gesture: Option<(u64, roll::Gesture)>,
    pub(crate) tap_win: Option<tap::TapWindow>,
    audio: Option<Audio>,
    capture: Option<(std::path::PathBuf, u32)>,
    /// Scripted input for live checks (`KFXL_CAPTURE_SCRIPT`).
    script: Option<script::Script>,
    /// Where the project was opened from or last saved; Save writes here.
    pub(crate) path: Option<std::path::PathBuf>,
    /// Edits since start, and the count at the last save/open (unsaved marker).
    edits: u64,
    saved_edits: u64,
    /// Pattern rename in progress (F2): (pattern, text).
    renaming: Option<(u64, String)>,
    show_shortcuts: bool,
    /// Stretched zone audio made in the background: (instrument, zone, result).
    stretch_jobs: (
        std::sync::mpsc::Sender<(u64, usize, keyframexl::sampler::Stretched)>,
        std::sync::mpsc::Receiver<(u64, usize, keyframexl::sampler::Stretched)>,
    ),
    /// Stretch keys being made now.
    stretch_busy: std::collections::HashSet<u64>,
    /// HELP → Manual window.
    show_manual: bool,
    /// A New/Open/Quit waiting on "Save changes?".
    pub(crate) pending: Option<Pending>,
    /// The close was confirmed (or nothing was unsaved).
    quit_ok: bool,
    /// An installed update to start once this window has closed.
    pub(crate) relaunch: Option<std::path::PathBuf>,
    /// Open recent, newest first.
    pub(crate) recent: Vec<std::path::PathBuf>,
    title: String,
    /// Edit count and time of the last autosave.
    autosaved: (u64, f64),
    /// Preset load in flight: (target sampler, result).
    /// Preset loads in flight: (target channel, result, quiet). Quiet loads
    /// (the default kit) take no undo step and leave the project saved.
    /// Loads waiting for a free slot (three run at once).
    pub(crate) load_queue: std::collections::VecDeque<(u64, std::path::PathBuf, bool)>,
    /// FL audio clip start points (seconds) to cut a sampler's sample at once
    /// it loads (see `flp::slice_preset`).
    pub(crate) flp_slices: std::collections::HashMap<u64, keyframexl::flp::AudioSlices>,
    /// FL Studio rendering an imported project's generators: progress
    /// lines, then the WAV per FL channel (see `flp_freeze`).
    pub(crate) flp_freeze: Option<std::sync::mpsc::Receiver<FreezeMsg>>,
    /// FL channel → (name, instrument, mixer insert) of the import waiting for them.
    pub(crate) flp_freeze_for: Vec<(u32, String, u64, u16)>,
    /// Voicebank download / install running in the background, with its label.
    /// The system CJK font is loaded (once a singing channel exists).
    cjk_font: bool,
    pub(crate) vocal_job: Option<(String, mpsc::Receiver<Result<std::path::PathBuf, String>>)>,
    /// A note's lyric being typed in the piano roll (note id, text), and the lyrics dialog's text.
    pub(crate) lyric_edit: Option<(u64, String)>,
    pub(crate) lyrics_dialog: Option<String>,
    pub(crate) importing: Vec<(
        u64,
        mpsc::Receiver<Result<keyframexl::sequence::SamplePreset, String>>,
        bool,
    )>,
    /// Audio files being decoded in the background to become playlist audio clips:
    /// (start tick, track, receiver).
    pub(crate) importing_clips: Vec<(
        keyframexl::sequence::Tick,
        u32,
        mpsc::Receiver<Result<keyframexl::sequence::SamplePreset, String>>,
    )>,
    /// Options (F10): audio, MIDI, plugins, general; and its window.
    pub(crate) settings: crate::settings::Settings,
    pub(crate) settings_ui: Option<settings_ui::SettingsUi>,
    /// MIDI keyboards; keys held on them (lit in the piano roll); notes being recorded.
    pub(crate) midi_in: Option<crate::midi_in::MidiIn>,
    /// MIDI hardware output ports & 24 PPQN Clock Master.
    pub(crate) midi_out: Option<crate::midi_out::MidiOut>,
    pub(crate) midi_keys: [bool; 128],
    pub(crate) midi_rec: settings_ui::Recording,
    pub(crate) midi_take: bool,
    /// Controller learn: the control waiting for its MIDI CC, if armed.
    pub(crate) midi_learn: Option<keyframexl::automation::Target>,
    /// Last controller move, to group one gesture into one undo step.
    pub(crate) midi_cc_last: Option<std::time::Instant>,
    /// Non-blocking GitHub Releases update checker.
    pub(crate) updater: crate::updater::UpdateChecker,
    /// Startup / hub welcome screen state and visibility.
    pub(crate) welcome: welcome::WelcomeState,
    pub(crate) welcome_open: bool,
    import_dialog: Option<import_dialog::ImportDialog>,
    /// Hosted plugins (VST3, VST2, CLAP).
    pub(crate) plugins: plugins_ui::PluginState,
    /// Built-in effects open in their own windows: (mixer track, slot).
    pub(crate) fx_windows: Vec<(usize, usize)>,
    /// Play was pressed with Record and Wait for input on: the first note starts it.
    pub(crate) waiting_input: bool,
    /// Full-canvas Demo / Showcase overlay state.
    pub(crate) show: Option<show::ShowState>,
    /// Open Project info on the next UI frame (e.g. when a loaded project sets `show_on_open`).
    pub(crate) open_info_next: bool,
    #[cfg(test)]
    pub(crate) probe: Probe,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct Probe {
    pub pad: Option<Rect>,
    pub roll: Option<roll::Geom>,
    pub add: Option<Rect>,
    pub unique: Option<Rect>,
    pub clip1: Option<Rect>,
    pub add_channel: Option<Rect>,
    /// Playlist grid: (grid rect, pixels per bar, lane height, first visible bar).
    pub pl_grid: Option<(Rect, f32, f32)>,
    /// Tempo field on the LCD.
    pub bpm: Option<Rect>,
}

impl App {
    /// Clear the piano roll selection (notes and slides together: slide
    /// indices belong to the current pattern and channel).
    pub(crate) fn clear_roll_sel(&mut self) {
        self.roll_sel.clear();
        self.roll_slide_sel.clear();
    }

    pub(crate) fn has_note_or_slide_clip(&self) -> bool {
        !self.note_clip.is_empty() || !self.slide_clip.is_empty()
    }

    pub(crate) fn has_roll_selection(&self) -> bool {
        !self.roll_sel.is_empty() || !self.roll_slide_sel.is_empty()
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        kit::relative_value_input(ctx, raw);
        if let Some(s) = &mut self.script {
            s.feed(raw.time.unwrap_or(0.0), raw);
        }
    }

    /// A take in progress is written before the window goes away.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.persist {
            self.save_settings();
            let text = self.ws.to_text();
            let _ = workspace::Workspace::save(&text);
        }
        if !self.rec.parts.is_empty() {
            self.finish_takes();
        }
        self.shutdown_show();
        self.shutdown_plugins();
        if let Some(exe) = self.relaunch.take()
            && let Err(e) = crate::updater::relaunch_binary(&exe)
        {
            eprintln!("{e}");
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let frame_start = std::time::Instant::now();
        crate::i18n::set_ctx_lang(ctx, self.settings.general.language);
        self.flush_clip_sync(ctx);
        self.poll_stretch(ctx);
        // The theme switches before anything draws (the style is read per frame).
        let want = t::resolve(self.settings.general.theme);
        if want != t::theme() {
            t::apply(ctx, want);
        }
        self.sync_convolution_irs(ctx);
        self.capture_export(ctx);
        self.capture_forge_bounce();
        // On X11 and Windows plugin editors are embedded inside our host window.
        if self.plugins.parent.is_none() {
            use crate::plugins::NativeWindow;
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            #[allow(clippy::unnecessary_cast)]
            {
                self.plugins.parent = match frame.window_handle().map(|h| h.as_raw()) {
                    Ok(RawWindowHandle::Xlib(h)) => Some(NativeWindow::X11(h.window as u32)),
                    Ok(RawWindowHandle::Xcb(h)) => Some(NativeWindow::X11(h.window.get())),
                    Ok(RawWindowHandle::Win32(h)) => {
                        Some(NativeWindow::Win32(h.hwnd.get() as usize as u64))
                    }
                    _ => None,
                };
            }
        }
        kit::track_keyboard_nav(ctx);
        let was = self.focus.take();
        self.focus = workspace::focused(self.ws.dock());
        match &self.focus {
            Some(Tab::Roll { instrument }) => {
                self.instrument = *instrument;
                // A roll that just got the focus becomes the leading channel
                // and owns the selection and Paste.
                if was != self.focus {
                    self.rack_sel = vec![*instrument];
                    if self.roll_inst != *instrument {
                        self.roll_inst = *instrument;
                        self.clear_roll_sel();
                    }
                }
            }
            Some(Tab::Instrument { id }) => {
                if was != self.focus {
                    self.set_lead_channel(*id);
                } else if self.song.instrument(*id).is_some() {
                    self.instrument = *id;
                }
            }
            _ => {}
        }
        if let Some(a) = &self.audio {
            a.tick();
        }
        self.riff_main_input(ctx);
        self.record_frame();
        self.vocal_frame(ctx);
        if !self.cjk_font
            && self
                .song
                .instruments
                .iter()
                .any(|i| matches!(i.kind, keyframexl::sequence::InstrumentKind::Vocal { .. }))
        {
            self.cjk_font = true;
            if let Some(font) = t::find_cjk_font() {
                ctx.set_fonts(t::font_definitions(Some(font)));
            }
        }
        if let Some(libs) = self.libraries_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.libraries_rx = None;
            self.libraries = libs;
            self.add_library_roots();
            // A fresh, untouched project gets real sounds.
            if self.path.is_none() && !self.dirty() {
                self.load_default_kit();
            }
            if let Some(p) = self.capture_midi.take() {
                self.import_midi(&p);
            }
        }
        self.midi_frame();
        self.midi_learn_frame(ctx);
        self.audio_watch(ctx);
        self.plugins_frame();
        if self.show_overlay(ctx) {
            self.plugins_end_frame(ctx);
            return;
        }
        self.poll_import();
        self.poll_flp_freeze();
        self.poll_preview();
        self.poll_forge(ctx);
        self.dropped_files(ctx);
        // Rebuilt as the rack, rolls and playlist draw below.
        self.midi_zones.clear();
        self.playlist_drop = None;
        self.tap_keys(ctx);
        self.shortcuts(ctx);
        // The desktop's frame follows the setting, also when it changes.
        if self.capture.is_none() {
            let want = !self.own_title_bar();
            let id = egui::Id::new("decorations-applied");
            if ctx.data(|d| d.get_temp::<bool>(id)) != Some(want) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(want));
                ctx.data_mut(|d| d.insert_temp(id, want));
            }
        }
        self.window_edges(ctx);
        egui::TopBottomPanel::top("menu")
            .exact_height(menu::MENU_H)
            .frame(egui::Frame::new().fill(t::side()))
            .show_separator_line(false)
            .show(ctx, |ui| self.main_menu(ui));
        egui::TopBottomPanel::top("deck")
            .exact_height(crate::settings::deck_height(&self.settings.general.deck))
            .frame(egui::Frame::new().fill(t::side()))
            .show_separator_line(false)
            .show(ctx, |ui| self.deck(ui));
        egui::TopBottomPanel::bottom("status")
            .exact_height(STATUS_H)
            .frame(egui::Frame::new())
            .show_separator_line(false)
            .show(ctx, |ui| self.status_bar(ui));
        if self.ws.browser {
            let panel = egui::SidePanel::left("browser")
                .default_width(browser::width(ctx))
                .width_range(160.0..=360.0)
                .resizable(true)
                .frame(egui::Frame::new().fill(t::side()))
                .show_separator_line(false)
                .show(ctx, |ui| self.browser(ui));
            browser::save_width(ctx, panel.response.rect.width(), self.persist);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t::bg()))
            .show(ctx, |ui| {
                let outer = ui.max_rect();
                let p = ui.painter();
                p.line_segment(
                    [outer.left_top(), outer.right_top()],
                    Stroke::new(1.0_f32, t::edge()),
                );
                p.line_segment(
                    [outer.left_top(), outer.left_bottom()],
                    Stroke::new(1.0_f32, t::edge()),
                );
                let style = workspace::dock_style(ui.style());
                // Floating windows: the tab bar is the title bar, flush with the
                // window edge (no second frame around it).
                ui.style_mut().spacing.window_margin = egui::Margin::ZERO;
                // Floating windows stay inside the work area: its edges and
                // sectors are what they snap to.
                let bounds = outer.shrink(4.0);
                let a = self.ws.active;
                let mut dock =
                    std::mem::replace(&mut self.ws.slots[a], egui_dock::DockState::new(vec![]));
                let modal_open = self.welcome_open || self.pending.is_some();
                ui.add_enabled_ui(!modal_open, |ui| {
                    egui_dock::DockArea::new(&mut dock)
                        .id(egui::Id::new(("kfxl-dock", a)))
                        .style(style)
                        .show_add_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .show_leaf_close_all_buttons(false)
                        .window_bounds(bounds)
                        .show_inside(ui, &mut workspace::Viewer { app: self });
                });
                self.ws.slots[a] = dock;
                if self.ws.dock().main_surface().is_empty() && self.ws.dock().surfaces_count() <= 1
                {
                    self.empty_workspace(ui, outer);
                }
                self.apply_win_cmds(outer);
                self.sync_tool_tabs();
            });
        self.shortcuts_window(ctx);
        self.manual_window(ctx);
        self.rename_window(ctx);
        self.export_window(ctx);
        self.tap_window(ctx);
        self.import_window(ctx);
        self.fx_windows_ui(ctx);
        self.automation_frame(ctx);
        self.automation_window(ctx);
        self.plugin_picker(ctx);
        self.quantize_window(ctx);
        self.note_props_window(ctx);
        self.lyrics_window(ctx);
        self.project_frame(ctx);
        self.updater_frame(ctx);
        self.welcome_frame(ctx);
        // egui's own Ctrl+= / Ctrl+− have no limits; keep the layout usable.
        // Captures may request a density up to 4 (KFXL_CAPTURE_PPP), which
        // is a zoom_factor on a scale-1 output, so allow it there.
        use crate::settings::{UI_SCALE_MAX, UI_SCALE_MIN};
        let max = if self.capture.is_some() {
            4.0
        } else {
            UI_SCALE_MAX
        };
        let z = ctx.zoom_factor();
        if !(UI_SCALE_MIN..=max).contains(&z) {
            ctx.set_zoom_factor(z.clamp(UI_SCALE_MIN, max));
        }
        // Whatever changed the size (keys, VIEW menu), Settings remember it.
        let z = ctx.zoom_factor();
        if (z - self.settings.general.ui_scale).abs() > 0.001 {
            self.settings.general.ui_scale = z;
            self.save_settings();
        }
        if self.persist {
            self.ws.zoom = z;
            self.update_window_geometry(ctx, z);
        }
        self.prune_tabs();
        self.autosave_layout(ctx.input(|i| i.time));
        self.drop_overlay(ctx);
        self.plugins_end_frame(ctx);
        kit::finish_pointer_capture(ctx, self.plugins.parent.is_some());
        self.capture_frame(ctx);
        if std::env::var_os("KFXL_FRAME_TRACE").is_some() {
            let ms = frame_start.elapsed().as_secs_f64() * 1000.0;
            if ms > 20.0 {
                eprintln!("slow frame {ms:.1} ms");
            }
        }
        let scripted = self.script.as_ref().is_some_and(|s| s.pending());
        let midi_lit = self.midi_keys.iter().any(|k| *k);
        let plugins_busy = self.plugins.scan_rx.is_some()
            || self
                .plugins
                .live
                .values()
                .any(|l| l.proc.is_none() && l.error.is_none());
        let fast = midi_lit
            || plugins_busy
            || self.is_playing()
            || !self.importing.is_empty()
            || !self.importing_clips.is_empty()
            || self.vocal_job.is_some()
            || self.audio.as_ref().is_some_and(|a| a.vocal.status.busy())
            || !self.load_queue.is_empty()
            || self.status.0 == Tone::Wait
            || !self.rec.parts.is_empty()
            || scripted;
        ctx.request_repaint_after(Duration::from_millis(if fast { 16 } else { 250 }));
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod playlist_tests;
#[cfg(test)]
mod show_tests;

/// The next free `name_N.kfxl` beside `path` (FL: Save new version).
pub(crate) fn next_version(path: &std::path::Path) -> std::path::PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".into());
    let (base, n) = match stem.rsplit_once('_') {
        Some((b, d)) if !b.is_empty() && d.parse::<u32>().is_ok() => {
            (b.to_string(), d.parse::<u32>().unwrap())
        }
        _ => (stem.clone(), 1),
    };
    (n + 1..)
        .map(|k| path.with_file_name(format!("{base}_{k}.kfxl")))
        .find(|p| !p.exists())
        .expect("a free name")
}

/// Messages from FL Studio rendering imported channels.
pub(crate) enum FreezeMsg {
    Progress(String),
    Done(Result<Vec<(u32, keyframexl::sequence::SamplePreset)>, String>),
}
