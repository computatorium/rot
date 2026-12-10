use rot_core::locale::{self, CivilDate};
use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, ButtonStyle, Checkbox, ComboBox, Container, DateEdit, Event, Id, Label, Layout,
    LevelMeter, Space, TagInput, TextArea, TextInput, TimeEdit, Tone, Ui,
};
use rot_vault::Uuid;
use rot_vault::edit::{Edit, EntryDraft};

use super::detail::Pane;
use super::vault_page::{set_heading, strength_view};
use super::worker::Req;
use super::{Fill, Secrets};

const TOP_LEVEL: &str = "Top level";
const EXPIRY_DAYS: i64 = 90;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    Closed,
    New,
    Edit(Uuid),
}

pub struct Editor {
    root: Id<Container>,
    heading: Id<Label>,
    title: Id<TextInput>,
    folder: Id<ComboBox>,
    username: Id<TextInput>,
    password: Id<TextInput>,
    generate: Id<Button>,
    meter: Id<LevelMeter>,
    url: Id<TextInput>,
    notes: Id<TextArea>,
    favourite: Id<Checkbox>,
    tags: Id<TagInput>,
    expires: Id<Checkbox>,
    date: Id<DateEdit>,
    time: Id<TimeEdit>,
    error: Id<Label>,
    save: Id<Button>,
    cancel: Id<Button>,
    mode: Mode,
    base: EntryDraft,
    groups: Vec<Vec<String>>,
    origin: Vec<String>,
    saving: bool,
}

fn caption(ui: &mut Ui, parent: Id<Container>, text: &str) {
    ui.add(
        parent,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
}

fn split_local(t: i64) -> Option<(CivilDate, u8, u8)> {
    let s = rot_core::fmt::iso_local(t);
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<u8>().ok();
    let year = s.get(0..4)?.parse::<i32>().ok()?;
    let date = CivilDate::new(year, num(5, 7)?, num(8, 10)?)?;
    Some((date, num(11, 13)?, num(14, 16)?))
}

fn join_local(date: CivilDate, h: u8, m: u8) -> Option<i64> {
    date.at_unix(h, m, 0, &locale::system_zone())
}

impl Editor {
    pub fn build(ui: &mut Ui, parent: Id<Container>) -> Editor {
        let m = ui.theme().metrics;
        let root = ui.add(parent, Container::new(), Layout::scroll());
        let body = ui.add(
            root,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .pad(Space::Md)
                .align(Align::Stretch),
        );
        let heading = ui.add(body, super::vault_page::heading(""), Layout::default());
        caption(ui, body, "Title");
        let title = ui.add(body, TextInput::new(), Layout::default());
        caption(ui, body, "Folder");
        let folder = ui.add(body, ComboBox::new([TOP_LEVEL], Some(0)), Layout::default());
        caption(ui, body, "Username");
        let username = ui.add(body, TextInput::new(), Layout::default());
        caption(ui, body, "Password");
        let line = ui.add(
            body,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let password = ui.add(
            line,
            TextInput::password().mono(),
            Layout::default().grow(1.0),
        );
        let generate = ui.add(
            line,
            Button::new("Generate\u{2026}").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let meter = ui.add(
            body,
            LevelMeter::new("Password strength")
                .levels(2.0, 2.0)
                .show_value(true),
            Layout::default(),
        );
        caption(ui, body, "Website");
        let url = ui.add(body, TextInput::new(), Layout::default());
        caption(ui, body, "Notes");
        let notes = ui.add(
            body,
            TextArea::new().wrap(true).label("Notes"),
            Layout::default().min_h(m.control_h * 4.0),
        );
        caption(ui, body, "Tags");
        let tags = ui.add(
            body,
            TagInput::new().placeholder("Add a tag"),
            Layout::default(),
        );
        let favourite = ui.add(body, Checkbox::new("Favourite", false), Layout::default());
        let expiry = ui.add(
            body,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let expires = ui.add(expiry, Checkbox::new("Expires", false), Layout::default());
        let today = CivilDate::today().add_days(EXPIRY_DAYS);
        let date = ui.add(expiry, DateEdit::new(today), Layout::default());
        let time = ui.add(expiry, TimeEdit::new(12, 0), Layout::default());
        ui.set_disabled(date, true);
        ui.set_disabled(time, true);
        let error = ui.add(
            body,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        let actions = ui.add(
            body,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let save = ui.add(
            actions,
            Button::new("Save").style(ButtonStyle::Primary),
            Layout::default(),
        );
        let cancel = ui.add(actions, Button::new("Cancel"), Layout::default());
        ui.set_hidden(root, true);
        Editor {
            root,
            heading,
            title,
            folder,
            username,
            password,
            generate,
            meter,
            url,
            notes,
            favourite,
            tags,
            expires,
            date,
            time,
            error,
            save,
            cancel,
            mode: Mode::Closed,
            base: EntryDraft::default(),
            groups: Vec::new(),
            origin: Vec::new(),
            saving: false,
        }
    }
}

impl Secrets {
    pub(crate) fn editor_active(&self) -> bool {
        self.editor.mode != Mode::Closed
    }

    pub(crate) fn editor_show(&mut self, ui: &mut Ui, on: bool) {
        ui.set_hidden(self.editor.root, !on);
    }

    pub(crate) fn editor_suggest(&mut self, ui: &mut Ui, tags: Vec<String>) {
        ui.update(self.editor.tags, |t| {
            t.set_suggestions(tags);
            false
        });
    }

    fn editor_groups(&mut self, ui: &mut Ui) {
        let found = self.vault_folders();
        let labels: Vec<String> = std::iter::once(TOP_LEVEL.to_string())
            .chain(found.iter().map(|p| p.join(" / ")))
            .collect();
        self.editor.groups = std::iter::once(Vec::new()).chain(found).collect();
        ui.update(self.editor.folder, |c| c.set_items(labels));
    }

    pub(crate) fn editor_new(&mut self, ui: &mut Ui, group: Vec<String>) {
        self.editor.mode = Mode::New;
        self.editor.origin = group;
        ui.update(self.editor.heading, |l| set_heading(l, "New item"));
        self.editor_fill(ui, EntryDraft::default());
    }

    pub(crate) fn editor_edit(&mut self, ui: &mut Ui) {
        if self.editor_active() {
            return;
        }
        let Some(d) = self.detail_summary() else {
            self.say(ui, "Select an item first.");
            return;
        };
        let (id, group, title) = d;
        self.editor.mode = Mode::Edit(id);
        self.editor.origin = group;
        let heading = format!("Edit {title}");
        ui.update(self.editor.heading, |l| set_heading(l, &heading));
        self.vault_send(ui, Req::Draft(id));
    }

    pub(crate) fn editor_fill(&mut self, ui: &mut Ui, d: EntryDraft) {
        if !self.editor_active() {
            return;
        }
        self.editor_groups(ui);
        let at = self
            .editor
            .groups
            .iter()
            .position(|g| *g == self.editor.origin)
            .unwrap_or(0);
        ui.update(self.editor.folder, |c| c.set_value(Some(at)));
        ui.update(self.editor.title, |t| t.set_value(d.title.clone()));
        ui.update(self.editor.username, |t| t.set_value(d.username.clone()));
        ui.update(self.editor.password, |t| {
            t.set_value(d.password.expose());
            t.set_shown(false)
        });
        ui.update(self.editor.url, |t| t.set_value(d.url.clone()));
        ui.update(self.editor.notes, |t| t.set_text(&d.notes));
        ui.update(self.editor.favourite, |c| c.set_value(d.favourite));
        ui.update(self.editor.tags, |t| t.set_value(d.tags.clone()));
        let (date, h, m) = d.expires.and_then(split_local).unwrap_or((
            CivilDate::today().add_days(EXPIRY_DAYS),
            12,
            0,
        ));
        ui.update(self.editor.expires, |c| c.set_value(d.expires.is_some()));
        ui.update(self.editor.date, |w| w.set_value(date));
        ui.update(self.editor.time, |w| w.set_value(h, m, 0));
        ui.set_disabled(self.editor.date, d.expires.is_none());
        ui.set_disabled(self.editor.time, d.expires.is_none());
        ui.set_hidden(self.editor.error, true);
        ui.set_disabled(self.editor.save, false);
        self.editor.base = d;
        self.editor.saving = false;
        self.editor_rate(ui);
        self.vault_set_enabled(ui, false);
        self.pane(ui, Pane::Editor);
        ui.set_focus(Some(self.editor.title.id()));
    }

    pub(crate) fn editor_hide(&mut self, ui: &mut Ui) {
        self.editor.mode = Mode::Closed;
        self.editor.saving = false;
        self.editor.base = EntryDraft::default();
        ui.update(self.editor.password, |t| t.set_value(""));
        ui.update(self.editor.notes, |t| t.set_text(""));
        ui.update(self.editor.title, |t| t.set_value(""));
        ui.update(self.editor.username, |t| t.set_value(""));
        ui.update(self.editor.url, |t| t.set_value(""));
        ui.update(self.editor.tags, |t| t.set_value(Vec::new()));
        ui.set_hidden(self.editor.root, true);
        self.vault_set_enabled(ui, true);
    }

    pub(crate) fn editor_cancel(&mut self, ui: &mut Ui) {
        if !self.editor_active() {
            return;
        }
        self.editor_hide(ui);
        let pane = if self.detail_has_current() {
            Pane::Detail
        } else {
            Pane::Empty
        };
        self.pane(ui, pane);
        if self.page == super::Page::Vault {
            self.vault_focus(ui);
        }
    }

    pub(crate) fn editor_saved(&mut self, ui: &mut Ui) {
        if self.editor.saving {
            self.editor_hide(ui);
            self.pane(ui, Pane::Empty);
        }
    }

    pub(crate) fn editor_failed(&mut self, ui: &mut Ui) {
        if self.editor.saving {
            self.editor.saving = false;
            ui.set_disabled(self.editor.save, false);
        }
    }

    pub(crate) fn editor_fill_password(&mut self, ui: &mut Ui, text: &str) {
        if !self.editor_active() {
            return;
        }
        ui.update(self.editor.password, |t| {
            t.set_value(text);
            t.set_shown(true)
        });
        self.editor_rate(ui);
    }

    fn editor_rate(&mut self, ui: &mut Ui) {
        let text = |id: Id<TextInput>, ui: &Ui| {
            ui.get(id)
                .map(|t| t.value().to_string())
                .unwrap_or_default()
        };
        let password = text(self.editor.password, ui);
        let title = text(self.editor.title, ui);
        let user = text(self.editor.username, ui);
        let (value, label) = strength_view(&password, &[title.as_str(), user.as_str()]);
        ui.update(self.editor.meter, |m| {
            m.set_value(value);
            m.set_value_text(label)
        });
    }

    pub(crate) fn editor_save(&mut self, ui: &mut Ui) {
        if !self.editor_active() || self.editor.saving {
            return;
        }
        let text = |id: Id<TextInput>| {
            ui.get(id)
                .map(|t| t.value().to_string())
                .unwrap_or_default()
        };
        let title = text(self.editor.title).trim().to_string();
        if title.is_empty() {
            self.editor_error(ui, "Give the item a title.");
            return;
        }
        let mut draft = self.editor.base.clone();
        draft.title = title;
        draft.username = text(self.editor.username);
        draft.password = Secret::new(text(self.editor.password));
        draft.url = text(self.editor.url).trim().to_string();
        draft.notes = ui
            .get(self.editor.notes)
            .map(TextArea::text)
            .unwrap_or_default();
        draft.favourite = ui.get(self.editor.favourite).is_some_and(Checkbox::value);
        if let Some(t) = ui.get(self.editor.tags) {
            let mut tags = t.value().to_vec();
            let pending = t.pending().trim().to_string();
            if !pending.is_empty() && !tags.contains(&pending) {
                tags.push(pending);
            }
            draft.tags = tags;
        }
        let expires = ui.get(self.editor.expires).is_some_and(Checkbox::value);
        draft.expires = if expires {
            let date = ui.get(self.editor.date).map(DateEdit::value);
            let time = ui.get(self.editor.time).map(TimeEdit::value);
            match (date, time) {
                (Some(d), Some((h, m, _))) => join_local(d, h, m),
                _ => None,
            }
        } else {
            None
        };
        if expires && draft.expires.is_none() {
            self.editor_error(ui, "That expiry date does not exist.");
            return;
        }
        let group = ui
            .get(self.editor.folder)
            .and_then(ComboBox::value)
            .and_then(|i| self.editor.groups.get(i))
            .cloned()
            .unwrap_or_default();
        let (edits, select) = match self.editor.mode.clone() {
            Mode::Closed => return,
            Mode::New => (vec![Edit::Create { group, draft }], None),
            Mode::Edit(id) => {
                let mut edits = vec![Edit::Update { id, draft }];
                if group != self.editor.origin {
                    edits.push(Edit::Move {
                        ids: vec![id],
                        to: group,
                    });
                }
                (edits, Some(id))
            }
        };
        self.editor.saving = true;
        ui.set_disabled(self.editor.save, true);
        ui.set_hidden(self.editor.error, true);
        self.vault_send(ui, Req::Apply { edits, select });
    }

    fn editor_error(&mut self, ui: &mut Ui, text: &str) {
        ui.update(self.editor.error, |l| l.set_text(text));
        ui.set_hidden(self.editor.error, false);
    }

    pub(crate) fn editor_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        if !self.editor_active() {
            return Some(e);
        }
        match e {
            Event::Clicked(w) if w == self.editor.save.id() => {
                self.editor_save(ui);
                None
            }
            Event::Clicked(w) if w == self.editor.cancel.id() => {
                self.editor_cancel(ui);
                None
            }
            Event::Clicked(w) if w == self.editor.generate.id() => {
                self.generator(ui, Fill::Editor);
                None
            }
            Event::Toggled(w, on) if w == self.editor.expires.id() => {
                ui.set_disabled(self.editor.date, !on);
                ui.set_disabled(self.editor.time, !on);
                None
            }
            Event::Changed(w)
                if w == self.editor.password.id()
                    || w == self.editor.title.id()
                    || w == self.editor.username.id() =>
            {
                self.editor_rate(ui);
                None
            }
            Event::Cancel => {
                self.editor_cancel(ui);
                None
            }
            other => Some(other),
        }
    }
}
