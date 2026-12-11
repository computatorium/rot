use super::*;

pub(super) struct Ids {
    pub(super) crumbs: Id<Breadcrumbs>,
    pub(super) path: Id<PathField>,
    pub(super) places: Id<List>,
    pub(super) table: Id<Table<FileModel>>,
    pub(super) name: Option<Id<TextInput>>,
    pub(super) filter: Option<Id<ComboBox>>,
    pub(super) choices: Vec<(String, Picker)>,
    pub(super) hint: Id<Label>,
}

pub(super) enum Picker {
    Check(Id<Checkbox>),
    Pick(Id<ComboBox>, Vec<String>),
}

pub(super) struct FileLogic {
    pub(super) mode: Mode,
    pub(super) suggested: String,
    pub(super) names: Vec<String>,
    pub(super) filters: Vec<Filter>,
    pub(super) choices: Vec<Choice>,
    pub(super) ok_label: String,
    pub(super) cwd: PathBuf,
    pub(super) home: PathBuf,
    pub(super) places: Vec<Place>,
    pub(super) show_hidden: bool,
    pub(super) filter: usize,
    pub(super) sort: (usize, SortDir),
    pub(super) confirm: Option<PathBuf>,
    pub(super) path_mode: bool,
    pub(super) primary: Option<Id<Button>>,
    pub(super) ids: Option<Ids>,
}

impl FileLogic {
    pub(super) fn new(d: FileDialog, ok_label: String) -> FileLogic {
        let home = home_dir();
        let start = d
            .start
            .filter(|p| p.is_dir())
            .or_else(|| std::env::current_dir().ok().filter(|p| p.is_dir()))
            .unwrap_or_else(|| home.clone());
        FileLogic {
            mode: d.mode,
            suggested: d.suggested,
            names: d.names,
            filter: d.current_filter.min(d.filters.len().saturating_sub(1)),
            filters: d.filters,
            choices: d.choices,
            ok_label,
            cwd: normalize(&start),
            places: system_places(&home),
            home,
            show_hidden: d.hidden,
            sort: (0, SortDir::Asc),
            confirm: None,
            path_mode: false,
            primary: None,
            ids: None,
        }
    }

    pub(super) fn filter(&self) -> Option<&Filter> {
        self.filters.get(self.filter)
    }

    pub(super) fn go(&mut self, ui: &mut Ui, dir: PathBuf) {
        let opts = ListOpts {
            hidden: self.show_hidden,
            filter: self.filters.get(self.filter),
            dirs_only: self.mode.folders(),
        };
        let (mut entries, truncated) = match read_entries(&dir, opts) {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("Cannot open {}: {}", dir.display(), e);
                self.hint(ui, &msg, Tone::Urgent);
                return;
            }
        };
        sort_entries(&mut entries, self.sort.0, self.sort.1);
        self.cwd = dir;
        self.confirm = None;
        let Some(ids) = &self.ids else { return };
        let (table, crumbs, list, hint) = (ids.table, ids.crumbs, ids.places, ids.hint);
        let segs = segments(&self.cwd);
        ui.update(crumbs, |c| c.set_value(segs));
        let here = self.places.iter().position(|p| p.path == self.cwd);
        ui.update(list, |l| l.set_value(here));
        if let Some(t) = ui.get_mut(table) {
            t.update(|m| m.set(entries));
            t.clear_selection();
            t.set_scroll_y(0.0);
        }
        if truncated {
            let msg = format!("Showing the first {MAX_ENTRIES} entries");
            self.hint(ui, &msg, Tone::Muted);
        } else {
            ui.update(hint, |h| h.set_text(""));
            ui.set_hidden(hint, true);
        }
        self.leave_path_mode(ui);
        self.refresh(ui);
    }

    pub(super) fn hint(&self, ui: &mut Ui, text: &str, tone: Tone) {
        let Some(ids) = &self.ids else { return };
        let h = ids.hint;
        ui.update(h, |l| {
            let a = l.set_tone(tone);
            let b = l.set_text(text);
            a || b
        });
        ui.set_hidden(h, text.is_empty());
    }

    pub(super) fn picked(&self, ui: &Ui) -> Vec<(String, bool)> {
        let Some(ids) = &self.ids else {
            return Vec::new();
        };
        let Some(t) = ui.get(ids.table) else {
            return Vec::new();
        };
        t.selected_keys()
            .into_iter()
            .filter_map(|k| t.model().get(k).map(|e| (e.name.clone(), e.dir)))
            .collect()
    }

    pub(super) fn name_text(&self, ui: &Ui) -> String {
        self.ids
            .as_ref()
            .and_then(|i| i.name)
            .and_then(|n| ui.get(n))
            .map_or(String::new(), |n| n.value().to_string())
    }

    pub(super) fn verdict(&self, ui: &Ui) -> Verdict {
        self.decide(&self.picked(ui), &self.name_text(ui))
    }

    pub(super) fn refresh(&mut self, ui: &mut Ui) {
        let Some(p) = self.primary else { return };
        let label = if self.confirm.is_some() {
            "Replace"
        } else {
            self.ok_label.as_str()
        };
        let enabled = match self.mode {
            Mode::Save => !self.name_text(ui).trim().is_empty(),
            Mode::Open { .. } => !self.picked(ui).is_empty(),
            Mode::Folder { .. } | Mode::SaveInto => true,
        };
        let label = label.to_string();
        ui.update(p, |b| b.set_label(label));
        ui.set_disabled(p, !enabled);
    }

    pub(super) fn enter_path_mode(&mut self, ui: &mut Ui, text: &str) {
        let Some(ids) = &self.ids else { return };
        let (crumbs, path) = (ids.crumbs, ids.path);
        self.path_mode = true;
        ui.set_hidden(crumbs, true);
        ui.set_hidden(path, false);
        let t = text.to_string();
        ui.update(path, |p| p.0.set_value(t));
        ui.set_focus(Some(path.id()));
    }

    pub(super) fn leave_path_mode(&mut self, ui: &mut Ui) {
        if !self.path_mode {
            return;
        }
        let Some(ids) = &self.ids else { return };
        let (crumbs, path, table) = (ids.crumbs, ids.path, ids.table);
        self.path_mode = false;
        ui.set_hidden(path, true);
        ui.set_hidden(crumbs, false);
        ui.set_focus(Some(table.id()));
    }

    pub(super) fn submit_path(&mut self, ui: &mut Ui) -> LogicOut {
        let Some(ids) = &self.ids else {
            return LogicOut::Handled;
        };
        let text = ui
            .get(ids.path)
            .map_or(String::new(), |p| p.0.value().to_string());
        let p = resolve(&text, &self.cwd, &self.home);
        if p.is_dir() {
            self.go(ui, p);
            return LogicOut::Handled;
        }
        match (self.mode, p.exists(), p.parent()) {
            (Mode::Open { .. }, true, Some(dir)) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                self.go(ui, dir.to_path_buf());
                if let (Some(n), Some(ids)) = (name, &self.ids) {
                    let t = ids.table;
                    if let Some(t) = ui.get_mut(t)
                        && let Some(r) = t.model().entries.iter().position(|e| e.name == n)
                    {
                        t.select_row(r);
                    }
                    self.refresh(ui);
                }
                LogicOut::Handled
            }
            (Mode::Save, _, Some(dir)) if dir.is_dir() => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.go(ui, dir.to_path_buf());
                if let Some(n) = self.ids.as_ref().and_then(|i| i.name) {
                    ui.update(n, |t| t.set_value(name));
                    ui.set_focus(Some(n.id()));
                }
                self.refresh(ui);
                LogicOut::Handled
            }
            _ => {
                self.hint(ui, &format!("{} does not exist", p.display()), Tone::Urgent);
                LogicOut::Handled
            }
        }
    }

    pub(super) fn complete_path(&mut self, ui: &mut Ui) {
        let Some(ids) = &self.ids else { return };
        let path = ids.path;
        let text = ui
            .get(path)
            .map_or(String::new(), |p| p.0.value().to_string());
        let c = complete(&text, &self.cwd, &self.home, self.mode.folders());
        ui.update(path, |p| p.0.set_value(c.text.clone()));
        if c.candidates.len() > 1 {
            let list = c
                .candidates
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join("   ");
            let more = if c.candidates.len() > 12 {
                "   \u{2026}"
            } else {
                ""
            };
            self.hint(ui, &format!("{list}{more}"), Tone::Muted);
        } else {
            self.hint(ui, "", Tone::Muted);
        }
    }

    pub(super) fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> LogicOut {
        let m = k.mods;
        match k.key {
            Key::Char('l') if m.ctrl && !m.alt => {
                let t = format!("{}/", self.cwd.display()).replace("//", "/");
                self.enter_path_mode(ui, &t);
                LogicOut::Handled
            }
            Key::Char('h') if m.ctrl && !m.alt => {
                self.show_hidden = !self.show_hidden;
                self.go(ui, self.cwd.clone());
                LogicOut::Handled
            }
            Key::Up if m.alt => {
                if let Some(p) = self.cwd.parent() {
                    self.go(ui, p.to_path_buf());
                }
                LogicOut::Handled
            }
            Key::Home if m.alt => {
                self.go(ui, self.home.clone());
                LogicOut::Handled
            }
            Key::F(5) => {
                self.go(ui, self.cwd.clone());
                LogicOut::Handled
            }
            _ => match k.text.as_deref() {
                Some(t @ ("/" | "~")) if !m.ctrl && !m.alt => {
                    self.enter_path_mode(ui, t);
                    LogicOut::Handled
                }
                _ => LogicOut::Pass,
            },
        }
    }
}

impl FileLogic {
    pub(super) fn values(&self, ui: &Ui, paths: Vec<PathBuf>) -> Vec<(String, Value)> {
        let mut out = vec![(PATHS_KEY.to_string(), Value::Paths(paths))];
        if !self.filters.is_empty() {
            out.push((FILTER_KEY.to_string(), Value::Index(Some(self.filter))));
        }
        for (id, p) in self.ids.iter().flat_map(|i| &i.choices) {
            let v = match p {
                Picker::Check(c) => ui.get(*c).map(|c| c.value().to_string()),
                Picker::Pick(c, opts) => ui
                    .get(*c)
                    .and_then(|c| c.value())
                    .and_then(|i| opts.get(i).cloned()),
            };
            if let Some(v) = v {
                out.push((choice_key(id), Value::Text(v)));
            }
        }
        out
    }
}

pub(super) fn ids_name(l: &FileLogic) -> Option<Id<TextInput>> {
    l.ids.as_ref().and_then(|i| i.name)
}
