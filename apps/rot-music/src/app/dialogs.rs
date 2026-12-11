use rot_ui::StatusReport as _;
use std::path::PathBuf;

use rot_core::fmt::count;
use rot_ui::{
    ButtonRole, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, DialogWidth,
    FileDialog, MessageDialog, Ui,
};

use super::{Music, Page, Pending, Place};
use crate::cmd::Command;
use crate::collect::{export, journal, rename, stats, tags, template::Template};
use crate::field::{FIELDS, Field};
use crate::library::TrackId;
use crate::msg::{FilesChanged, Said};
use crate::playlist::{self, ListEntry, Smart};

const CANCEL: u32 = 0;
const OK: u32 = 1;
const NUMBER_KEY: &str = "number";
const RENAME_PREVIEW_LINES: usize = 12;

fn button(id: u32, label: &str, role: ButtonRole) -> DialogButton {
    DialogButton::new(id, label, role)
}

fn info(title: &str, lines: Vec<String>) -> DialogSpec {
    DialogSpec::new(title, DialogBody::Text(lines.join("\n")))
        .width(DialogWidth::Wide)
        .button(button(OK, "Close", ButtonRole::Primary))
}

impl Music {
    pub(super) fn tag(&mut self, id: DialogId, p: Pending) {
        self.tags_dialogs.push((id, p));
    }

    pub(super) fn pending(&mut self, ui: &mut Ui, spec: DialogSpec, p: Pending) {
        let id = ui.open_dialog(spec);
        self.tag(id, p);
    }

    pub(super) fn open_paths(&mut self, ui: &mut Ui, paths: &[String], place: Place) {
        let mut staged = Vec::new();
        let mut local = Vec::new();
        for p in paths {
            let path = std::path::Path::new(p);
            if playlist::is_playlist(path) {
                match playlist::read(path) {
                    Ok(entries) => {
                        for e in entries {
                            let mut s = super::play::bare_item(&e.target, &e.title, &e.artist);
                            let (a, b) = (e.start, e.end);
                            if let Some(a) = a {
                                s.options.push(("start", a.to_string()));
                            }
                            if let Some(b) = b {
                                s.options.push(("end", b.to_string()));
                            }
                            staged.push(s);
                        }
                    }
                    Err(e) => self.problem(ui, e.to_string()),
                }
            } else if path.is_dir() {
                for entry in walkdir::WalkDir::new(path)
                    .sort_by_file_name()
                    .into_iter()
                    .flatten()
                {
                    let f = entry.path();
                    if f.is_file() && crate::library::is_audio(f) {
                        local.push(f.to_string_lossy().into_owned());
                    }
                }
            } else {
                local.push(p.clone());
            }
        }
        let known = self.corpora.first().map(|c| c.lib.clone());
        for t in local {
            let found = known
                .as_ref()
                .and_then(|l| l.tracks().find(|x| x.location() == t).map(|x| x.id));
            match found.and_then(|id| self.stage(0, id.0)) {
                Some(s) => staged.push(s),
                None => staged.push(super::play::bare_item(&t, "", "")),
            }
        }
        self.enqueue(ui, staged, place);
    }

    pub(super) fn dialog_command(&mut self, ui: &mut Ui, c: Command) {
        match c {
            Command::Open => {
                let patterns = crate::library::open_patterns();
                let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
                let d = FileDialog::open()
                    .multiple(true)
                    .title("Open music")
                    .filter("Audio and playlists", &refs)
                    .filter("All files", &["*"]);
                let id = ui.open_file_dialog(d);
                self.tag(id, Pending::OpenFiles);
            }
            Command::OpenFolder => {
                let id = ui.open_file_dialog(FileDialog::folder().title("Open folder"));
                self.tag(id, Pending::OpenFolder);
            }
            Command::SaveQueue => {
                let spec =
                    DialogSpec::new("Save queue as playlist", DialogBody::Text(String::new()))
                        .text_field("name", "Name", "")
                        .button(button(CANCEL, "Cancel", ButtonRole::Cancel))
                        .button(button(OK, "Save", ButtonRole::Primary));
                self.pending(ui, spec, Pending::SaveQueue);
            }
            Command::SaveSmart => {
                let query = self.browse.text.clone();
                let spec = DialogSpec::new(
                    "Save as smart playlist",
                    DialogBody::Text(
                        "Saves the current search as a list that follows the library.".into(),
                    ),
                )
                .text_field("name", "Name", "")
                .text_field("query", "Query", query)
                .button(button(CANCEL, "Cancel", ButtonRole::Cancel))
                .button(button(OK, "Save", ButtonRole::Primary));
                self.pending(ui, spec, Pending::SaveSmart);
            }
            Command::ExportM3u => self.export_dialog(ui, "playlist.m3u8", Pending::ExportM3u),
            Command::ExportCsv => self.export_dialog(ui, "tracks.csv", Pending::ExportCsv),
            Command::ExportJson => self.export_dialog(ui, "tracks.json", Pending::ExportJson),
            Command::DeleteList => self.delete_list(ui),
            Command::EditTags => self.edit_tags(ui),
            Command::RenameFiles => self.rename_form(ui),
            Command::Properties => self.properties(ui),
            Command::Statistics => self.statistics(ui),
            Command::Undo => self.undo_files(ui),
            Command::PlexSignIn => self.plex_sign_in(ui),
            Command::PlexSignOut => self.plex_sign_out(ui),
            Command::PlexRadio => self.plex_radio(ui),
            Command::PlexSimilar => self.plex_similar(ui),
            Command::PlexDownload => self.plex_download(ui),
            Command::PlexRefresh => self.plex_refresh(ui),
            _ => {}
        }
    }

    fn export_dialog(&mut self, ui: &mut Ui, name: &str, p: Pending) {
        let id = ui.open_file_dialog(FileDialog::save(name).title("Export"));
        self.tag(id, p);
    }

    pub(super) fn scoped(&self, ui: &Ui) -> (usize, Vec<u32>) {
        let corpus = self.browse.corpus;
        let ids = self.selected_ids(ui);
        if ids.is_empty() {
            (corpus, self.visible_ids(ui))
        } else {
            (corpus, ids)
        }
    }

    fn entries_of(&self, ui: &Ui) -> Vec<ListEntry> {
        match self.page {
            Page::Queue => self
                .queue
                .iter()
                .map(|q| ListEntry {
                    target: q.target.clone(),
                    title: q.title.clone(),
                    artist: q.artist.clone(),
                    secs: Some(f64::from(q.secs)),
                    ..ListEntry::default()
                })
                .collect(),
            Page::Library => {
                let (corpus, ids) = self.scoped(ui);
                self.corpora
                    .get(corpus)
                    .map(|c| {
                        ids.iter()
                            .filter_map(|i| c.lib.track(TrackId(*i)))
                            .map(|t| ListEntry {
                                target: t.location().to_owned(),
                                title: t.title().to_owned(),
                                artist: t.artist().to_owned(),
                                secs: Some(f64::from(t.rec.duration_ms) / 1000.0),
                                ..ListEntry::default()
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
        }
    }

    fn write_job(&mut self, ui: &mut Ui, path: PathBuf, text: String) {
        let Some(w) = self.waker.clone() else { return };
        let ok = w.spawn_job("export", move || {
            Said(
                rot_sys::fsutil::atomic_write(&path, text.as_bytes(), 0o644)
                    .map(|()| format!("Wrote {}.", path.display()))
                    .map_err(|e| format!("Cannot write {}: {e}", path.display())),
            )
        });
        if ok.is_err() {
            self.problem(ui, "Cannot start the export.");
        }
    }

    fn edit_tags(&mut self, ui: &mut Ui) {
        let (corpus, mut ids) = self.selected_ids_local(ui);
        if ids.is_empty() {
            return self.say(ui, "Select the local tracks to edit first.");
        }
        let shown = self.visible_ids(ui);
        ids.sort_by_key(|i| shown.iter().position(|s| s == i).unwrap_or(usize::MAX));
        let Some(c) = self.corpora.get(corpus) else {
            return;
        };
        let mut initial: Vec<(Field, String)> = Vec::new();
        for f in tags::WRITABLE {
            let mut values = ids
                .iter()
                .filter_map(|i| c.lib.track(TrackId(*i)))
                .map(|t| f.text(&t).into_owned());
            let first = values.next().unwrap_or_default();
            let same = values.all(|v| v == first);
            initial.push((f, if same { first } else { String::new() }));
        }
        let mut spec = DialogSpec::new(
            format!("Edit tags ({})", count(ids.len(), "track", "tracks")),
            DialogBody::Text(
                "Fields left empty on a mixed selection are kept. Artists, genres and composers hold several values: type one and press Enter.".into(),
            ),
        )
        .width(DialogWidth::Wide);
        for (f, v) in &initial {
            if tags::MULTI_FIELDS.contains(f) {
                let chips = v
                    .split("; ")
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect();
                spec = spec.tags_field(f.info().key, f.info().title, chips, c.suggestions(*f));
            } else {
                spec = spec.text_field(f.info().key, f.info().title, v.clone());
            }
        }
        let spec = spec
            .check_field(
                NUMBER_KEY,
                "Number the tracks 1, 2, 3 in the order shown",
                false,
            )
            .button(button(CANCEL, "Cancel", ButtonRole::Cancel))
            .button(button(OK, "Write tags", ButtonRole::Primary));
        self.pending(
            ui,
            spec,
            Pending::EditTags {
                ids,
                corpus,
                initial,
            },
        );
    }

    fn selected_ids_local(&self, ui: &Ui) -> (usize, Vec<u32>) {
        let (corpus, ids) = (self.browse.corpus, self.selected_ids(ui));
        let local = self
            .corpora
            .get(corpus)
            .is_some_and(|c| c.source.writable());
        (corpus, if local { ids } else { Vec::new() })
    }

    fn rename_form(&mut self, ui: &mut Ui) {
        let (corpus, ids) = self.selected_ids_local(ui);
        if ids.is_empty() {
            return self.say(ui, "Select the local tracks to rename first.");
        }
        let root = self
            .cfg
            .library_folders()
            .first()
            .cloned()
            .unwrap_or_default();
        let spec = DialogSpec::new(
            format!("Rename and move ({})", count(ids.len(), "file", "files")),
            DialogBody::Text(
                "Builds each path from the tags. Use / for folders and [ ] around optional parts."
                    .into(),
            ),
        )
        .width(DialogWidth::Wide)
        .text_field(
            "template",
            "Format",
            self.cfg.library.rename_template.clone(),
        )
        .pick_field(
            "root",
            "Under folder",
            rot_core::schema::Ty::Path {
                kind: rot_core::schema::PathKind::Dir,
                extensions: Vec::new(),
                unset: None,
            },
            root.to_string_lossy(),
        )
        .button(button(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(button(OK, "Preview", ButtonRole::Primary));
        self.pending(ui, spec, Pending::RenameForm { ids, corpus });
    }

    fn properties(&mut self, ui: &mut Ui) {
        let (corpus, ids) = self.scoped(ui);
        let Some(id) = ids.first() else { return };
        let Some(t) = self
            .corpora
            .get(corpus)
            .and_then(|c| c.lib.track(TrackId(*id)))
        else {
            return;
        };
        let lines: Vec<String> = FIELDS
            .iter()
            .map(|i| (i.title, i.field.text(&t)))
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}: {v}"))
            .chain([format!("Location: {}", t.location())])
            .collect();
        ui.open_dialog(info("Properties", lines));
    }

    fn statistics(&mut self, ui: &mut Ui) {
        let (corpus, ids) = self.scoped(ui);
        let Some(c) = self.corpora.get(corpus) else {
            return;
        };
        let lines = stats::report(&c.lib, &ids);
        ui.open_dialog(info("Statistics", lines));
    }

    fn delete_list(&mut self, ui: &mut Ui) {
        let Some(e) = self.entries.get(self.entry).cloned() else {
            return;
        };
        match e {
            super::Entry::Saved(name) => {
                if let Err(err) = playlist::delete(&name) {
                    self.problem(ui, format!("Cannot delete {name}: {err}"));
                }
                self.saved = playlist::saved();
            }
            super::Entry::Smart(i) => {
                if i < self.smart.len() {
                    self.smart.remove(i);
                    if let Err(err) = playlist::smart_save(&self.smart) {
                        self.problem(ui, format!("Cannot save the lists: {err:#}"));
                    }
                }
            }
            super::Entry::PlexPlaylist { corpus, key, .. } => {
                self.plex_delete_playlist(corpus, key);
                return;
            }
            _ => return self.say(ui, "Select a playlist to delete."),
        }
        self.entry = 0;
        self.rebuild_nav(ui);
        self.select_entry(ui, 0);
    }

    pub(super) fn add_to_playlist(&mut self, ui: &mut Ui, index: usize) {
        let Some(target) = self.targets.get(index).cloned() else {
            return;
        };
        match target {
            super::Entry::Saved(name) => {
                let mut entries = playlist::load_saved(&name);
                entries.extend(self.entries_of(ui));
                match playlist::save(&name, &entries) {
                    Ok(()) => self.say(ui, format!("Added to {name}.")),
                    Err(e) => self.problem(ui, format!("Cannot save {name}: {e:#}")),
                }
            }
            super::Entry::PlexPlaylist { corpus, key, title } => {
                let (c, ids) = self.scoped(ui);
                self.plex_add_to_playlist(ui, corpus, key, title, c, ids);
            }
            _ => {}
        }
    }

    pub(super) fn write_rating_tags(&mut self, ui: &mut Ui, paths: Vec<String>, rating: u32) {
        let Some(w) = self.waker.clone() else { return };
        let r = w.spawn_job("tag-rating", move || {
            let failed: Vec<String> = paths
                .iter()
                .filter_map(|p| {
                    tags::write(std::path::Path::new(p), &[], Some(rating / 2))
                        .err()
                        .map(|e| format!("{p}: {e}"))
                })
                .collect();
            FilesChanged {
                done: paths.len() - failed.len(),
                failed,
                rescan: false,
                moved: Vec::new(),
            }
        });
        if r.is_err() {
            self.problem(ui, "Cannot start the tag write.");
        }
    }

    pub(super) fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, r: DialogResult) {
        let Some(at) = self.tags_dialogs.iter().position(|(d, _)| *d == id) else {
            return;
        };
        let (_, tag) = self.tags_dialogs.swap_remove(at);
        if self.plex_dialog(&tag) {
            return;
        }
        if matches!(
            tag,
            Pending::Palette(_) | Pending::Jump(_) | Pending::Device(_)
        ) {
            return self.palette_done(ui, &tag, &r);
        }
        let ok = r.is(OK) || r.is(rot_ui::FILE_OK);
        if !ok {
            return;
        }
        match tag {
            Pending::OpenFiles | Pending::OpenFolder => {
                let paths: Vec<String> = r
                    .paths()
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                self.open_paths(ui, &paths, Place::Replace);
            }
            Pending::SaveQueue => {
                let name = r.text("name").unwrap_or_default().trim().to_owned();
                if name.is_empty() {
                    return;
                }
                let entries = self.entries_of(ui);
                let entries = if self.page == Page::Queue {
                    entries
                } else {
                    self.queue
                        .iter()
                        .map(|q| ListEntry {
                            target: q.target.clone(),
                            title: q.title.clone(),
                            artist: q.artist.clone(),
                            secs: Some(f64::from(q.secs)),
                            ..ListEntry::default()
                        })
                        .collect()
                };
                match playlist::save(&name, &entries) {
                    Ok(()) => {
                        self.saved = playlist::saved();
                        self.rebuild_nav(ui);
                        self.say(ui, format!("Saved {name}."));
                    }
                    Err(e) => self.problem(ui, format!("Cannot save {name}: {e:#}")),
                }
            }
            Pending::SaveSmart => {
                let name = r.text("name").unwrap_or_default().trim().to_owned();
                let query = r.text("query").unwrap_or_default().to_owned();
                if name.is_empty() {
                    return;
                }
                self.smart.push(Smart {
                    name,
                    query,
                    sort: self.browse.sort.field.info().key.to_owned(),
                    descending: self.browse.sort.descending,
                });
                if let Err(e) = playlist::smart_save(&self.smart) {
                    self.problem(ui, format!("Cannot save the lists: {e:#}"));
                }
                self.rebuild_nav(ui);
            }
            Pending::ExportM3u | Pending::ExportCsv | Pending::ExportJson => {
                let Some(path) = r.paths().first().cloned() else {
                    return;
                };
                let (corpus, ids) = self.scoped(ui);
                let Some(c) = self.corpora.get(corpus) else {
                    return;
                };
                let text = match tag {
                    Pending::ExportM3u => playlist::export_m3u8(&self.entries_of(ui)),
                    Pending::ExportCsv => export::csv(&c.lib, &ids, &self.columns),
                    _ => export::json(&c.lib, &ids, &self.columns),
                };
                self.write_job(ui, path, text);
            }
            Pending::EditTags {
                ids,
                corpus,
                initial,
            } => self.apply_tags(ui, ids, corpus, initial, &r),
            Pending::RenameForm { ids, corpus } => self.preview_rename(ui, ids, corpus, &r),
            Pending::RenamePlan(plan) => self.run_rename(ui, plan),
            Pending::TagPlan { corpus, plan } => self.run_tags(ui, corpus, plan),
            Pending::PlexSignIn | Pending::Palette(_) | Pending::Jump(_) | Pending::Device(_) => {}
        }
    }

    fn apply_tags(
        &mut self,
        ui: &mut Ui,
        ids: Vec<u32>,
        corpus: usize,
        initial: Vec<(Field, String)>,
        r: &DialogResult,
    ) {
        let mut changes: Vec<(Field, String)> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        for (f, before) in &initial {
            let (now, stored) = if tags::MULTI_FIELDS.contains(f) {
                let chips = r.list(f.info().key).unwrap_or_default();
                (
                    chips.join("; "),
                    chips.join(&crate::library::MULTI.to_string()),
                )
            } else {
                let text = r.text(f.info().key).unwrap_or_default().trim();
                (text.to_owned(), text.to_owned())
            };
            if now == before.trim() {
                continue;
            }
            lines.push(format!(
                "{}: \"{}\" becomes \"{}\"",
                f.info().title,
                before,
                now
            ));
            changes.push((*f, stored));
        }
        let numbered = r.bool(NUMBER_KEY).unwrap_or(false);
        if numbered {
            lines.push(format!(
                "Track numbers: 1 to {} in the order shown",
                ids.len()
            ));
        }
        if changes.is_empty() && !numbered {
            return;
        }
        let plan: Vec<(u32, Vec<(Field, String)>)> = ids
            .iter()
            .enumerate()
            .map(|(n, id)| {
                let mut own = changes.clone();
                if numbered {
                    own.retain(|(f, _)| *f != Field::Track);
                    own.push((Field::Track, (n + 1).to_string()));
                }
                (*id, own)
            })
            .collect();
        let mut d = MessageDialog::confirm(
            "Write tags",
            format!(
                "{} will be rewritten. The originals are kept so Undo can restore them.",
                count(ids.len(), "file", "files")
            ),
            "Write tags",
        );
        for l in lines {
            d = d.change(l);
        }
        self.pending(ui, d.spec(), Pending::TagPlan { corpus, plan });
    }

    fn run_tags(&mut self, ui: &mut Ui, corpus: usize, plan: Vec<(u32, Vec<(Field, String)>)>) {
        let Some(lib) = self.corpora.get(corpus).map(|c| c.lib.clone()) else {
            return;
        };
        let Some(w) = self.waker.clone() else { return };
        let spawned = w.spawn_job("tag-edit", move || {
            let mut failed = Vec::new();
            let mut done = 0;
            let mut journal = match journal::Journal::begin("Tag edit") {
                Ok(j) => j,
                Err(e) => {
                    return FilesChanged {
                        done: 0,
                        failed: vec![format!("cannot keep the originals: {e}")],
                        rescan: false,
                        moved: Vec::new(),
                    };
                }
            };
            for (id, changes) in &plan {
                let Some(t) = lib.track(TrackId(*id)) else {
                    continue;
                };
                let path = std::path::Path::new(t.location());
                let result = journal
                    .backup(path)
                    .map_err(|e| e.to_string())
                    .and_then(|()| tags::write(path, changes, None).map_err(|e| e.to_string()));
                match result {
                    Ok(()) => done += 1,
                    Err(e) => failed.push(format!("{}: {e}", t.location())),
                }
            }
            if let Err(e) = journal.finish() {
                failed.push(format!("undo information: {e:#}"));
            }
            FilesChanged {
                done,
                failed,
                rescan: true,
                moved: Vec::new(),
            }
        });
        if spawned.is_err() {
            self.problem(ui, "Cannot start the tag write.");
        } else {
            self.say(ui, "Writing tags.");
        }
    }

    fn preview_rename(&mut self, ui: &mut Ui, ids: Vec<u32>, corpus: usize, r: &DialogResult) {
        let text = r.text("template").unwrap_or_default().to_owned();
        let root = PathBuf::from(r.text("root").unwrap_or_default().trim());
        if root.as_os_str().is_empty() || !root.is_dir() {
            return self.problem(ui, "Choose an existing folder to rename into.");
        }
        let template = match Template::parse(&text) {
            Ok(t) => t,
            Err(e) => return self.problem(ui, format!("Format: {e}")),
        };
        let Some(lib) = self.corpora.get(corpus).map(|c| c.lib.clone()) else {
            return;
        };
        let plan = rename::plan(
            &root,
            &template,
            ids.iter().filter_map(|i| lib.track(TrackId(*i))),
        );
        let mut lines: Vec<String> = plan
            .moves
            .iter()
            .take(RENAME_PREVIEW_LINES)
            .map(|m| format!("{}\n  -> {}", m.from.display(), m.to.display()))
            .collect();
        if plan.moves.len() > RENAME_PREVIEW_LINES {
            lines.push(format!(
                "and {} more",
                plan.moves.len() - RENAME_PREVIEW_LINES
            ));
        }
        for (p, why) in plan.skipped.iter().take(RENAME_PREVIEW_LINES) {
            lines.push(format!("skipped {}: {why}", p.display()));
        }
        if plan.moves.is_empty() {
            return self.say(ui, "Nothing to rename.");
        }
        let mut d = MessageDialog::confirm(
            "Rename and move",
            format!(
                "{} will move. Undo can move them back.",
                count(plan.moves.len(), "file", "files")
            ),
            "Rename",
        );
        for l in lines {
            d = d.change(l);
        }
        self.pending(ui, d.spec(), Pending::RenamePlan(plan));
    }

    fn run_rename(&mut self, ui: &mut Ui, plan: rename::Plan) {
        let Some(w) = self.waker.clone() else { return };
        let spawned = w.spawn_job("rename", move || {
            let mut journal = match journal::Journal::begin("Rename") {
                Ok(j) => j,
                Err(e) => {
                    return FilesChanged {
                        done: 0,
                        failed: vec![format!("cannot keep undo information: {e}")],
                        rescan: false,
                        moved: Vec::new(),
                    };
                }
            };
            let applied = rename::apply(&plan, &mut journal);
            let mut failed: Vec<String> = applied
                .failed
                .into_iter()
                .map(|(p, e)| format!("{}: {e}", p.display()))
                .collect();
            if let Err(e) = journal.finish() {
                failed.push(format!("undo information: {e:#}"));
            }
            FilesChanged {
                done: applied.done.len(),
                failed,
                rescan: true,
                moved: applied
                    .done
                    .into_iter()
                    .map(|m| {
                        (
                            m.from.to_string_lossy().into_owned(),
                            m.to.to_string_lossy().into_owned(),
                        )
                    })
                    .collect(),
            }
        });
        if spawned.is_err() {
            self.problem(ui, "Cannot start the rename.");
        }
    }

    pub(super) fn undo_files(&mut self, ui: &mut Ui) {
        let Some(w) = self.waker.clone() else { return };
        let spawned = w.spawn_job("undo", || match journal::undo_last() {
            Ok(Some(u)) => FilesChanged {
                done: u.restored + u.moves.len(),
                failed: u.failed,
                rescan: true,
                moved: u
                    .moves
                    .into_iter()
                    .map(|(a, b)| {
                        (
                            a.to_string_lossy().into_owned(),
                            b.to_string_lossy().into_owned(),
                        )
                    })
                    .collect(),
            },
            Ok(None) => FilesChanged {
                done: 0,
                failed: vec!["There is nothing to undo.".to_owned()],
                rescan: false,
                moved: Vec::new(),
            },
            Err(e) => FilesChanged {
                done: 0,
                failed: vec![format!("{e:#}")],
                rescan: false,
                moved: Vec::new(),
            },
        });
        if spawned.is_err() {
            self.problem(ui, "Cannot start the undo.");
        }
    }

    pub(super) fn files_changed(&mut self, ui: &mut Ui, f: FilesChanged) {
        for (from, to) in &f.moved {
            self.user.rekey(from, to);
            if let Err(e) = playlist::rekey_saved(from, to) {
                self.problem(ui, format!("Cannot update the playlists: {e:#}"));
            }
        }
        if !f.moved.is_empty() {
            self.touch_user();
        }
        if let Some(first) = f.failed.first() {
            self.problem(
                ui,
                format!(
                    "{} failed, first: {first}",
                    count(f.failed.len(), "file", "files")
                ),
            );
        } else {
            self.say(ui, format!("Updated {}.", count(f.done, "file", "files")));
        }
        if f.rescan {
            self.rescan(ui);
        }
    }
}
