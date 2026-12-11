use super::*;

impl FileLogic {
    fn build_choices(&self, ui: &mut Ui, body: WidgetId) -> Vec<(String, Picker)> {
        if self.choices.is_empty() {
            return Vec::new();
        }
        let row = ui.add(body, Container::new(), Layout::row().wrap().gap(Space::Md));
        let mut out = Vec::new();
        for c in &self.choices {
            let picker = if c.options.is_empty() {
                Picker::Check(ui.add(
                    row,
                    Checkbox::new(c.label.clone(), c.initial == "true"),
                    Layout::default(),
                ))
            } else {
                let cell = ui.add(row, Container::new(), Layout::row().gap(Space::Sm));
                ui.add(cell, Label::new(c.label.clone()), Layout::default());
                let at = c.options.iter().position(|(id, _)| *id == c.initial);
                let combo = ui.add(
                    cell,
                    ComboBox::new(c.options.iter().map(|(_, l)| l.clone()), at.or(Some(0))),
                    Layout::default(),
                );
                Picker::Pick(combo, c.options.iter().map(|(id, _)| id.clone()).collect())
            };
            out.push((c.id.clone(), picker));
        }
        out
    }
}

impl DialogLogic for FileLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, primary: Option<Id<Button>>) {
        self.primary = primary;
        let m = ui.theme().metrics;
        let top = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
        let crumbs = ui.add(
            top,
            Breadcrumbs::new(segments(&self.cwd)),
            Layout::default().grow(1.0),
        );
        let path = ui.add(
            top,
            PathField(TextInput::new().placeholder("Type a path")),
            Layout::default().grow(1.0),
        );
        ui.set_hidden(path, true);

        let split = ui.add(
            body,
            SplitPane::new(Direction::Row)
                .position(m.control_h * 7.0)
                .min(m.control_h * 4.0, m.control_h * 12.0),
            Layout::default().grow(1.0),
        );
        let rows: Vec<ListRow> = self
            .places
            .iter()
            .map(|p| ListRow::new(p.name.clone()).icon(p.icon))
            .collect();
        let places = ui.add(
            split,
            List::new(rows).activate_on_click(true).visible_rows(12),
            Layout::default(),
        );
        let main = ui.add(split, Container::new(), Layout::column().gap(Space::Sm));
        let columns = vec![
            Column::new("Name")
                .width(ColumnWidth::Fr(1.0))
                .min_chars(16.0)
                .sortable(true),
            Column::new("Size").chars(12.0).numeric(true).sortable(true),
            Column::new("Modified").chars(20.0).sortable(true),
        ];
        let multiple = self.mode.multiple();
        let table = ui.add(
            main,
            Table::new(columns, FileModel::new())
                .multi(multiple)
                .visible_rows(12)
                .with_sort(self.sort.0, self.sort.1),
            Layout::default().grow(1.0),
        );
        let hint = ui.add(
            body,
            Label::new("").wrap(true).tone(Tone::Muted),
            Layout::default(),
        );
        ui.set_hidden(hint, true);

        let choices = self.build_choices(ui, body);
        let bottom = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
        let name = (self.mode == Mode::Save).then(|| {
            ui.add(bottom, Label::new("Name"), Layout::default());
            let mut t = TextInput::new();
            let stem = self
                .suggested
                .rfind('.')
                .filter(|i| *i > 0)
                .unwrap_or(self.suggested.len());
            t.set_value(self.suggested.clone());
            t.select(0..stem);
            ui.add(bottom, t, Layout::default().grow(1.0))
        });
        if name.is_none() {
            ui.add(bottom, Container::new(), Layout::row().grow(1.0));
        }
        let filter = (!self.filters.is_empty()).then(|| {
            let items: Vec<String> = self.filters.iter().map(Filter::label).collect();
            ui.add(
                bottom,
                ComboBox::new(items, Some(0)),
                Layout::default().min_w(m.dialog_narrow / 2.0),
            )
        });
        self.ids = Some(Ids {
            crumbs,
            path,
            places,
            table,
            name,
            filter,
            choices,
            hint,
        });
        self.go(ui, self.cwd.clone());
        ui.set_focus(Some(name.map_or(table.id(), |n| n.id())));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let Some(ids) = &self.ids else {
            return LogicOut::Pass;
        };
        let (crumbs, path, places, table, name, filter) = (
            ids.crumbs.id(),
            ids.path.id(),
            ids.places.id(),
            ids.table.id(),
            ids.name.map(|n| n.id()),
            ids.filter.map(|f| f.id()),
        );
        match e {
            Event::SelectionChanged(id, i) if *id == crumbs => {
                let p = path_of_segment(&self.cwd, *i);
                self.go(ui, p);
                LogicOut::Handled
            }
            Event::SelectionChanged(id, i) if Some(*id) == filter => {
                self.filter = *i;
                self.go(ui, self.cwd.clone());
                LogicOut::Handled
            }
            Event::Activated(id, i) if *id == places => {
                if let Some(p) = self.places.get(*i) {
                    let to = p.path.clone();
                    self.go(ui, to);
                }
                LogicOut::Handled
            }
            Event::RowSelected(id, key) if *id == table => {
                self.confirm = None;
                if self.mode == Mode::Save
                    && let (Some(k), Some(n), Some(tid)) =
                        (key, ids_name(self), self.ids.as_ref().map(|i| i.table))
                {
                    let picked = ui
                        .get(tid)
                        .and_then(|t| t.model().get(*k).filter(|e| !e.dir).map(|e| e.name.clone()));
                    if let Some(nm) = picked {
                        ui.update(n, |t| t.set_value(nm));
                    }
                }
                self.refresh(ui);
                LogicOut::Handled
            }
            Event::RowActivated(id, key) if *id == table => {
                let entry = self
                    .ids
                    .as_ref()
                    .and_then(|i| ui.get(i.table))
                    .and_then(|t| t.model().get(*key).cloned());
                match entry {
                    Some(e) if e.dir => {
                        let to = self.cwd.join(&e.name);
                        self.go(ui, to);
                        LogicOut::Handled
                    }
                    Some(e) if !self.mode.folders() => {
                        if let Some(ids) = &self.ids
                            && let Some(t) = ui.get_mut_quiet(ids.table)
                            && let Some(r) = t.model().row_of_key(*key)
                        {
                            t.select_row(r);
                        }
                        if let Some(n) = ids_name(self) {
                            ui.update(n, |t| t.set_value(e.name.clone()));
                        }
                        self.refresh(ui);
                        LogicOut::Accept
                    }
                    _ => LogicOut::Handled,
                }
            }
            Event::SortRequested(id, col, dir) if *id == table => {
                self.sort = (*col, *dir);
                let (c, d) = self.sort;
                if let Some(ids) = &self.ids
                    && let Some(t) = ui.get_mut(ids.table)
                {
                    t.update(|m| {
                        sort_entries(&mut m.entries, c, d);
                        m.reindex();
                    });
                    t.set_sort(Some((c, d)));
                }
                LogicOut::Handled
            }
            Event::Submitted(id) if *id == path => self.submit_path(ui),
            Event::Submitted(id) if Some(*id) == name => {
                if matches!(self.verdict(ui), Verdict::Refuse(_)) {
                    LogicOut::Handled
                } else {
                    LogicOut::Accept
                }
            }
            Event::Changed(id) if Some(*id) == name => {
                self.confirm = None;
                self.hint(ui, "", Tone::Muted);
                self.refresh(ui);
                LogicOut::Handled
            }
            Event::Changed(id) if *id == path => {
                self.hint(ui, "", Tone::Muted);
                LogicOut::Handled
            }
            Event::Command(c) if c.as_str() == CMD_COMPLETE => {
                self.complete_path(ui);
                LogicOut::Handled
            }
            Event::Cancel if self.path_mode => {
                self.leave_path_mode(ui);
                self.hint(ui, "", Tone::Muted);
                LogicOut::Handled
            }
            Event::Key(k) => self.key(ui, k),

            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        match self.verdict(ui) {
            Verdict::Accept(paths) => Finish::Close(self.values(ui, paths)),
            Verdict::Enter(dir) => {
                self.go(ui, dir);
                Finish::Stay
            }
            Verdict::Confirm(p, why) => {
                self.confirm = Some(p);
                self.hint(ui, &why, Tone::Warning);
                self.refresh(ui);
                Finish::Stay
            }
            Verdict::Refuse(why) => {
                self.hint(ui, &why, Tone::Urgent);
                Finish::Stay
            }
        }
    }
}
