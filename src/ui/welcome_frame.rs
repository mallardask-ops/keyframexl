//! Welcome hub: loading the picked song/template into the project.

use super::*;

impl App {
    pub(super) fn load_welcome_song(
        &mut self,
        song: Song,
        status: impl Into<String>,
        with_default_kit: bool,
        open_instrument: Option<u64>,
    ) {
        self.flp_freeze = None;
        self.close_riff();
        self.unload_all_plugins();
        self.checkpoint();
        self.selected = song.patterns.first().map(|p| p.id).unwrap_or(1);
        if let Some(id) = open_instrument.or_else(|| song.instruments.first().map(|i| i.id)) {
            self.instrument = id;
            self.roll_inst = id;
        }
        self.roll_scale = song.info.scale;
        self.open_info_next = false;
        self.song = song;
        self.clip = None;
        self.path = None;
        self.saved_edits = self.edits;
        self.publish();
        if with_default_kit {
            self.load_default_kit();
        }
        if let Some(id) = open_instrument {
            self.win(Cmd::Show(Tab::Instrument { id }));
        }
        self.say(Tone::Done, status);
    }

    pub(crate) fn welcome_frame(&mut self, ctx: &egui::Context) {
        if !self.welcome_open {
            return;
        }
        let tr = self.tr();
        let update_version = match &self.updater.state {
            crate::updater::CheckState::Available(info)
                if !crate::updater::is_skipped(
                    self.settings.general.skipped_version.as_deref(),
                    &info.version,
                ) =>
            {
                Some(info.version.clone())
            }
            _ => None,
        };
        let was_show = self.settings.general.show_welcome;
        let action = welcome::show_welcome(
            ctx,
            &mut self.welcome,
            tr,
            &self.recent,
            &mut self.settings.general.show_welcome,
            update_version.as_deref(),
        );
        if self.settings.general.show_welcome != was_show {
            self.save_settings();
        }
        let Some(action) = action else {
            return;
        };
        self.welcome_open = false;
        match action {
            welcome::WelcomeAction::Close => {}
            welcome::WelcomeAction::NewProject => self.request(Pending::New),
            welcome::WelcomeAction::OpenProject => self.request(Pending::Open(None)),
            welcome::WelcomeAction::OpenRecent(path) => self.request(Pending::Open(Some(path))),
            welcome::WelcomeAction::ImportBundle => self.import_project_bundle(),
            welcome::WelcomeAction::ImportFlp => self.import_flp_dialog(),
            welcome::WelcomeAction::OpenSettings => self.open_settings(settings_ui::Page::Audio),
            welcome::WelcomeAction::OpenUpdater => {
                self.updater.dialog_open = true;
            }
            welcome::WelcomeAction::LoadTemplate(kind) => {
                let song = welcome::build_template(kind);
                let title = tr.template_title(kind);
                let with_kit = matches!(
                    kind,
                    welcome::TemplateKind::EmptyBeat
                        | welcome::TemplateKind::DemoBeat
                        | welcome::TemplateKind::TideStudio
                        | welcome::TemplateKind::VocalSession
                );
                let open_inst = match kind {
                    welcome::TemplateKind::TideStudio => song
                        .instruments
                        .iter()
                        .find(|i| {
                            matches!(i.kind, keyframexl::sequence::InstrumentKind::Synth { .. })
                        })
                        .map(|i| i.id),
                    welcome::TemplateKind::ForgeSfx => song
                        .instruments
                        .iter()
                        .find(|i| {
                            matches!(i.kind, keyframexl::sequence::InstrumentKind::Forge { .. })
                        })
                        .map(|i| i.id),
                    welcome::TemplateKind::VocalSession => song
                        .instruments
                        .iter()
                        .find(|i| {
                            matches!(i.kind, keyframexl::sequence::InstrumentKind::Vocal { .. })
                        })
                        .map(|i| i.id),
                    _ => None,
                };
                self.load_welcome_song(
                    song,
                    crate::i18n::fill(tr.status_started_template, &[("title", title)]),
                    with_kit,
                    open_inst,
                );
            }
            welcome::WelcomeAction::LoadGenre(g) => {
                let song = g.build();
                self.load_welcome_song(
                    song,
                    crate::i18n::fill(tr.status_started_template, &[("title", tr.genre_title(g))]),
                    false,
                    None,
                );
            }
            welcome::WelcomeAction::LoadTidePreset(idx) => {
                let song = welcome::build_tide_preset_song(idx);
                let open_inst = song.instruments.first().map(|i| i.id);
                let name = song.info.title.clone();
                self.load_welcome_song(
                    song,
                    crate::i18n::fill(tr.status_loaded_tide_preset, &[("name", &name)]),
                    false,
                    open_inst,
                );
            }
            welcome::WelcomeAction::LoadForgeRecipe(idx) => {
                let song = welcome::build_forge_recipe_song(idx);
                let open_inst = song.instruments.first().map(|i| i.id);
                let name = song.info.title.clone();
                self.load_welcome_song(
                    song,
                    crate::i18n::fill(tr.status_loaded_forge_recipe, &[("name", &name)]),
                    false,
                    open_inst,
                );
            }
        }
    }
}
