use rot_ui::StatusReport;
use std::collections::HashMap;

use rot_sys::cancel::CancelToken;
use rot_ui::{
    Align, Button, ButtonStyle, Column, ColumnWidth, Container, Event, Id, Label, Layout, Space,
    Switch, Table, Tone, TreeData, TreeNode, Ui,
};
use rot_vault::health::{HealthItem, HealthOptions, HealthReport};
use rot_vault::paths;
use rot_vault::view::{EntrySummary, HealthFlags};

use super::Secrets;
use super::keyring::model::key_of;
use super::vault_page::{Phase, Row, Rows, VTree, heading, set_heading};
use crate::worker::Req;

const NOTE: &str = "Only the first 5 characters of each password's SHA-1 hash leave this computer. The password itself never does.";

struct Section {
    name: &'static str,
    status: &'static str,
    tone: Tone,
    has: fn(&HealthFlags) -> bool,
}

const SECTIONS: [Section; 8] = [
    Section {
        name: "Breached",
        status: "Breached",
        tone: Tone::Urgent,
        has: |f| f.pwned,
    },
    Section {
        name: "Expired",
        status: "Expired",
        tone: Tone::Urgent,
        has: |f| f.expired,
    },
    Section {
        name: "Expiring",
        status: "Expiring",
        tone: Tone::Warning,
        has: |f| f.expiring,
    },
    Section {
        name: "Reused",
        status: "Reused",
        tone: Tone::Warning,
        has: |f| f.reused,
    },
    Section {
        name: "Weak",
        status: "Weak",
        tone: Tone::Warning,
        has: |f| f.weak,
    },
    Section {
        name: "Insecure site",
        status: "Insecure",
        tone: Tone::Warning,
        has: |f| f.insecure,
    },
    Section {
        name: "2FA available",
        status: "No 2FA",
        tone: Tone::Warning,
        has: |f| f.no_2fa,
    },
    Section {
        name: "Old",
        status: "Old",
        tone: Tone::Warning,
        has: |f| f.old,
    },
];

pub struct HealthView {
    root: Id<Container>,
    summary: Id<Label>,
    numbers: Vec<Id<Label>>,
    breach: Id<Switch>,
    check: Id<Button>,
    problem: Id<Label>,
    tree: Id<VTree>,
}

fn counts_of(report: &HealthReport) -> [usize; 8] {
    let c = &report.counts;
    [
        c.pwned, c.expired, c.expiring, c.reused, c.weak, c.insecure, c.no_2fa, c.old,
    ]
}

impl HealthView {
    pub fn build(ui: &mut Ui, parent: Id<Container>, breach_on: bool) -> HealthView {
        let root = ui.add(
            parent,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .align(Align::Stretch)
                .grow(1.0),
        );
        let summary = ui.add(root, Label::new("").tone(Tone::Muted), Layout::default());
        let counts = ui.add(
            root,
            Container::new(),
            Layout::row().gap(Space::Lg).pad(Space::Sm),
        );
        let look = ui.theme().panel();
        ui.set_look(counts, look);
        let mut numbers = Vec::new();
        for section in &SECTIONS {
            let cell = ui.add(
                counts,
                Container::new(),
                Layout::column().gap(Space::Xs).align(Align::Start),
            );
            numbers.push(ui.add(cell, heading("0"), Layout::default()));
            ui.add(
                cell,
                Label::new(section.name).tone(Tone::Muted),
                Layout::default(),
            );
        }
        let controls = ui.add(
            root,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let breach = ui.add(
            controls,
            Switch::new("Check for breached passwords", breach_on),
            Layout::default().grow(1.0),
        );
        let check = ui.add(
            controls,
            Button::new("Check now").style(ButtonStyle::Primary),
            Layout::default().shrink(0.0),
        );
        ui.set_disabled(check, !breach_on);
        ui.add(
            root,
            Label::new(NOTE).tone(Tone::Muted).wrap(true),
            Layout::default(),
        );
        let problem = ui.add(
            root,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(problem, true);
        let tree = ui.add(
            root,
            Table::new(
                vec![
                    Column::new("Item").width(ColumnWidth::Fr(1.0)),
                    Column::new("Username").chars(18.0),
                    Column::new("Status").chars(11.0),
                ],
                TreeData::new(Rows::default()),
            ),
            Layout::default().grow(1.0),
        );
        ui.set_hidden(root, true);
        HealthView {
            root,
            summary,
            numbers,
            breach,
            check,
            problem,
            tree,
        }
    }

    pub fn set_visible(&self, ui: &mut Ui, on: bool) {
        ui.set_hidden(self.root, !on);
    }

    pub fn reset(&self, ui: &mut Ui) {
        self.fill(ui, &HealthReport::default(), &[]);
    }

    fn fill(&self, ui: &mut Ui, report: &HealthReport, entries: &[EntrySummary]) {
        let flagged = report.items.len();
        let text = format!(
            "{} flagged. An item appears under each heading that applies.",
            rot_core::fmt::count(flagged, "item", "items")
        );
        ui.update(self.summary, |l| l.set_text(text));
        let counts = counts_of(report);
        for (id, n) in self.numbers.iter().zip(counts) {
            ui.update(*id, |l| set_heading(l, &n.to_string()));
        }
        let users: HashMap<_, _> = entries
            .iter()
            .map(|e| (e.id, e.username.as_str()))
            .collect();
        let mut rows = HashMap::new();
        let mut roots = Vec::new();
        let mut branches = Vec::new();
        for section in &SECTIONS {
            let hits: Vec<&HealthItem> = report
                .items
                .iter()
                .filter(|i| (section.has)(&i.flags))
                .collect();
            if hits.is_empty() {
                continue;
            }
            let head = key_of(&format!("health:{}", section.name));
            rows.insert(
                head,
                Row::Group {
                    path: Vec::new(),
                    name: section.name.to_string(),
                    count: hits.len(),
                },
            );
            roots.push(TreeNode::branch(head));
            let mut children = Vec::new();
            for item in hits {
                let key = key_of(&format!(
                    "health:{}:{}",
                    section.name,
                    paths::id_hex(item.id)
                ));
                rows.insert(
                    key,
                    Row::Entry {
                        id: item.id,
                        name: item.path.clone(),
                        username: users.get(&item.id).copied().unwrap_or("").to_string(),
                        status: section.status,
                        tone: section.tone,
                    },
                );
                children.push(TreeNode::leaf(key));
            }
            branches.push((head, children));
        }
        ui.update(self.tree, |t| {
            t.update(|m| {
                m.cells_mut().set(rows);
                m.set_roots(&roots);
                for (key, children) in &branches {
                    m.set_children(*key, children);
                    m.set_expanded_key(*key, true);
                }
            });
            true
        });
        let error = report.pwned_error.clone().unwrap_or_default();
        ui.update(self.problem, |l| l.set_text(error.clone()));
        ui.set_hidden(self.problem, error.is_empty());
    }
}

impl Secrets {
    pub(crate) fn health_set_breach(&mut self, ui: &mut Ui, on: bool) {
        ui.update(self.vault.health.breach, |s| s.set_value(on));
        ui.set_disabled(self.vault.health.check, !on || self.vault.task.running());
    }

    pub(crate) fn health_options(&self, ui: &Ui) -> HealthOptions {
        let h = &self.config.health;
        let pwned = ui
            .get(self.vault.health.breach)
            .map_or(h.pwned, Switch::value);
        HealthOptions {
            old_days: h.max_age_days,
            expiring_days: h.expiring_days,
            weak_below: h.weak_below.parse().unwrap_or(3),
            pwned,
        }
    }

    pub(crate) fn health_refresh(&mut self, ui: &mut Ui) {
        if self.vault.phase != Phase::Open {
            return;
        }
        let opts = self.health_options(ui);
        self.vault_send(
            ui,
            Req::Health {
                opts,
                cancel: CancelToken::new(),
            },
        );
    }

    pub(crate) fn health_check_now(&mut self, ui: &mut Ui) {
        if self.vault.phase != Phase::Open || self.vault.task.running() {
            return;
        }
        let opts = self.health_options(ui);
        let cancel = CancelToken::new();
        self.vault.task.start(
            ui,
            "Checking passwords against known breaches\u{2026}",
            cancel.clone(),
        );
        ui.set_disabled(self.vault.health.check, true);
        self.vault_send(ui, Req::Health { opts, cancel });
    }

    pub(crate) fn health_finished(&mut self, ui: &mut Ui) {
        let on = ui.get(self.vault.health.breach).is_some_and(Switch::value);
        ui.set_disabled(self.vault.health.check, !on);
    }

    pub(crate) fn health_done(&mut self, ui: &mut Ui, report: &HealthReport) {
        self.vault.task.finish(ui);
        self.health_finished(ui);
        let entries = self
            .vault
            .listing()
            .map(|l| l.entries.clone())
            .unwrap_or_default();
        self.vault.health.fill(ui, report, &entries);
    }

    pub(crate) fn health_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        match e {
            Event::Clicked(w) if w == self.vault.health.check.id() => {
                self.health_check_now(ui);
                None
            }
            Event::Toggled(w, on) if w == self.vault.health.breach.id() => {
                ui.set_disabled(self.vault.health.check, !on || self.vault.task.running());
                if let Err(e) = self
                    .component
                    .set_value("health.pwned", toml::Value::Boolean(on))
                {
                    self.problem(ui, format!("{e:#}"));
                }
                None
            }
            Event::RowSelected(w, Some(key)) | Event::RowActivated(w, key)
                if w == self.vault.health.tree.id() =>
            {
                let id =
                    ui.get(self.vault.health.tree)
                        .and_then(|t| match t.model().cells().row(key) {
                            Some(Row::Entry { id, .. }) => Some(*id),
                            _ => None,
                        });
                if let Some(id) = id {
                    self.vault_select(ui, id);
                }
                None
            }
            other => Some(other),
        }
    }
}
