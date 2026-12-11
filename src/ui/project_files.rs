//! Project files: save/open, bundles, and named versions (`save_to`).

use super::*;

impl App {
    // ------------------------------------------------------------ files

    /// Save to the project's file; ask for one the first time.
    pub(crate) fn save(&mut self) {
        match self.path.clone() {
            Some(path) => self.save_to(path),
            None => self.save_as(),
        }
    }

    /// FL's Save new version: `beat.kfxl` → `beat_2.kfxl`, `beat_2` → `beat_3`;
    /// never overwrites. An unsaved project asks for a name first.
    pub(crate) fn save_new_version(&mut self) {
        let Some(path) = self.path.clone() else {
            self.save_as();
            return;
        };
        let target = next_version(&path);
        self.save_to(target);
    }

    pub(crate) fn save_as(&mut self) {
        let tr = self.tr();
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "project.kfxl".into());
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(tr.dlg_filter_kfxl, &["kfxl"])
            .set_file_name(name)
            .save_file()
        {
            self.save_to(path);
        }
    }

    fn save_to(&mut self, path: std::path::PathBuf) {
        let tr = self.tr();
        // Plugins keep their sound settings inside themselves: fetch them first.
        self.collect_plugin_states();
        match keyframexl::project_io::save(&self.song, &path) {
            Ok(()) => {
                self.say(
                    Tone::Done,
                    crate::i18n::fill(tr.status_saved, &[("path", &path.display().to_string())]),
                );
                self.remember(&path);
                self.path = Some(path);
                self.saved_edits = self.edits;
            }
            Err(e) => self.say(
                Tone::Bad,
                crate::i18n::fill(tr.status_not_saved, &[("err", &e.to_string())]),
            ),
        }
    }

    pub(crate) fn new_project(&mut self) {
        let tr = self.tr();
        self.flp_freeze = None;
        self.close_riff();
        self.unload_all_plugins();
        self.checkpoint();
        self.song = Song::default();
        self.selected = self.song.patterns[0].id;
        self.roll_scale = None;
        self.open_info_next = false;
        self.clip = None;
        self.path = None;
        self.saved_edits = self.edits;
        self.publish();
        self.say(Tone::Quiet, tr.status_new_project);
        self.load_default_kit();
    }

    pub(crate) fn export_project_bundle(&mut self) {
        let tr = self.tr();
        let stem = self.project_name();
        let default_name = format!("{stem}.zip");
        let Some(dest) = rfd::FileDialog::new()
            .add_filter(tr.dlg_filter_bundle, &["zip"])
            .set_file_name(default_name)
            .save_file()
        else {
            return;
        };
        self.collect_plugin_states();
        let opts = keyframexl::bundle::BundleOptions::default();
        match keyframexl::bundle::export_bundle(&self.song, &stem, &dest, &opts) {
            Ok(report) => {
                let mut parts = vec![crate::i18n::fill(
                    tr.status_bundled,
                    &[("path", &dest.display().to_string())],
                )];
                if report.bundled_irs > 0 {
                    parts.push(tr.bundled_irs.fmt(tr.lang, report.bundled_irs));
                }
                if report.plugins > 0 {
                    parts.push(tr.bundled_plugin_refs.fmt(tr.lang, report.plugins));
                }
                if !report.missing_irs.is_empty() {
                    parts.push(
                        tr.bundled_missing_irs
                            .fmt(tr.lang, report.missing_irs.len()),
                    );
                }
                let tone = if report.missing_irs.is_empty() {
                    Tone::Done
                } else {
                    Tone::Wait
                };
                self.say(tone, parts.join(" · "));
            }
            Err(e) => self.say(
                Tone::Bad,
                crate::i18n::fill(tr.status_bundle_export_failed, &[("err", &e.to_string())]),
            ),
        }
    }

    pub(crate) fn import_project_bundle(&mut self) {
        let tr = self.tr();
        let Some(zip_path) = rfd::FileDialog::new()
            .add_filter(tr.dlg_filter_bundle, &["zip"])
            .pick_file()
        else {
            return;
        };
        self.request(Pending::Open(Some(zip_path)));
    }

    fn import_bundle_path(&mut self, zip_path: &std::path::Path) {
        let tr = self.tr();
        let stem = zip_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "project_bundle".into());
        let parent = zip_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let extract_dir = parent.join(&stem);
        match keyframexl::bundle::import_bundle(zip_path, &extract_dir) {
            Ok(imported) => {
                self.flp_freeze = None;
                self.close_riff();
                self.unload_all_plugins();
                self.checkpoint();
                self.selected = imported.song.patterns[0].id;
                self.roll_scale = imported.song.info.scale;
                self.open_info_next = imported.song.info.show_on_open;
                self.song = imported.song;
                self.clip = None;
                self.path = Some(imported.project_path.clone());
                self.saved_edits = self.edits;
                self.publish();
                self.remember(&imported.project_path);
                let extra = if imported.restored_irs > 0 {
                    tr.bundle_restored_irs.fmt(tr.lang, imported.restored_irs)
                } else {
                    String::new()
                };
                self.say(
                    Tone::Done,
                    crate::i18n::fill(
                        tr.status_bundle_unpacked,
                        &[
                            ("path", &extract_dir.display().to_string()),
                            ("extra", &extra),
                        ],
                    ),
                );
            }
            Err(e) => self.say(
                Tone::Bad,
                crate::i18n::fill(tr.status_bundle_open_failed, &[("err", &e.to_string())]),
            ),
        }
    }

    pub(crate) fn open(&mut self) {
        let tr = self.tr();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(tr.dlg_filter_open_all, &["kfxl", "zip", "flp"])
            .pick_file()
        {
            self.open_path(&path);
        }
    }

    pub(crate) fn open_path(&mut self, path: &std::path::Path) {
        let tr = self.tr();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("flp"))
        {
            return self.import_flp(path);
        }
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            return self.import_bundle_path(path);
        }
        match keyframexl::project_io::open(path) {
            Ok(s) => {
                self.flp_freeze = None;
                self.close_riff();
                self.unload_all_plugins();
                self.checkpoint();
                self.selected = s.patterns[0].id;
                self.roll_scale = s.info.scale;
                self.open_info_next = s.info.show_on_open;
                self.song = s;
                self.clip = None;
                self.path = Some(path.to_path_buf());
                self.saved_edits = self.edits;
                self.publish();
                self.say(
                    Tone::Done,
                    crate::i18n::fill(tr.status_opened, &[("path", &path.display().to_string())]),
                );
                self.remember(path);
            }
            Err(e) => {
                self.recent.retain(|p| p != path);
                self.say(
                    Tone::Bad,
                    crate::i18n::fill(
                        tr.status_cannot_open,
                        &[
                            ("path", &path.display().to_string()),
                            ("err", &e.to_string()),
                        ],
                    ),
                );
            }
        }
    }

    pub(crate) fn import_flp_dialog(&mut self) {
        let tr = self.tr();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(tr.dlg_filter_flp, &["flp"])
            .pick_file()
        {
            self.request(Pending::Open(Some(path)));
        }
    }
}
