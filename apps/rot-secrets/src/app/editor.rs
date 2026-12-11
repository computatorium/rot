use rot_ui::StatusReport;
use std::path::PathBuf;

use rot_core::locale::{self, CivilDate, DateStyle};
use rot_kdbx::Value;
use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, ButtonStyle, Checkbox, ComboBox, Container, DateEdit, DialogResult, Event,
    FILE_OK, FileDialog, Id, Label, Layout, MessageDialog, Space, SpinBox, Switch, TagInput,
    TextArea, TextInput, TimeEdit, Tone, Ui, WidgetId,
};
use rot_vault::Uuid;
use rot_vault::edit::{Edit, EntryDraft};
use rot_vault::kinds::{Control, Field, Kind};
use rot_vault::passkey;
use rot_vault::view::{
    EXTRA_URL_PREFIX, NOTES, OTP, PASSWORD, STANDARD_FIELDS, URL, USERNAME, extra_url_name,
};

use super::autotype::AutotypeForm;
use super::detail::Pane;
use super::keyform::caption;
use super::totp_setup;
use super::vault_page::{StrengthMeter, set_heading};
use super::{Fill, Pending, Secrets};
use crate::worker::Req;

const TOP_LEVEL: &str = "Top level";
const EXPIRY_DAYS: i64 = 90;
const ICON_ADD: &str = "list-add-symbolic;list-add";
const ICON_REMOVE: &str = "list-remove-symbolic;edit-delete-symbolic";
const ICON_UP: &str = "go-up-symbolic;pan-up-symbolic";
const ICON_DOWN: &str = "go-down-symbolic;pan-down-symbolic";
const YEAR_MIN: f64 = 1900.0;
const YEAR_MAX: f64 = 2200.0;
const MULTILINE_ROWS: f32 = 3.0;
const NOTES_ROWS: f32 = 4.0;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    Closed,
    New,
    Edit(Uuid),
}

struct UrlRow {
    row: Id<Container>,
    input: Id<TextInput>,
    remove: Id<Button>,
}

struct CustomRow {
    row: Id<Container>,
    name: Id<TextInput>,
    value: Id<TextInput>,
    hidden: Id<Switch>,
    up: Id<Button>,
    down: Id<Button>,
    remove: Id<Button>,
}

enum Input {
    Text(Id<TextInput>),
    Multi(Id<TextArea>),
    Choice(Id<ComboBox>, &'static [&'static str]),
    Date {
        on: Id<Checkbox>,
        date: Id<DateEdit>,
    },
    Month {
        on: Id<Checkbox>,
        month: Id<ComboBox>,
        year: Id<SpinBox>,
    },
}

struct KindRow {
    field: &'static Field,
    input: Input,
}

struct FileItem {
    name: String,
    size: Option<usize>,
    path: Option<PathBuf>,
    remove: Option<Id<Button>>,
}

struct Section {
    root: Id<Container>,
    caption: Id<Label>,
}

struct Carry {
    urls: Vec<String>,
    custom: Vec<(String, Value)>,
}

pub struct Editor {
    root: Id<Container>,
    scroll: Id<Container>,
    heading: Id<Label>,
    kind: Id<ComboBox>,
    title: Id<TextInput>,
    folder: Id<ComboBox>,
    username: Id<TextInput>,
    username_box: Section,
    password: Id<TextInput>,
    password_box: Section,
    generate: Id<Button>,
    regenerate: Id<Button>,
    meter: StrengthMeter,
    url_box: Section,
    urls: Id<Container>,
    add_url: Id<Button>,
    subdomains: Id<Checkbox>,
    otp_box: Section,
    otp_status: Id<Label>,
    otp_set: Id<Button>,
    otp_clear: Id<Button>,
    kind_fields: Id<Container>,
    custom: Id<Container>,
    add_field: Id<Button>,
    files: Id<Container>,
    add_files: Id<Button>,
    notes: Id<TextArea>,
    notes_box: Section,
    favourite: Id<Checkbox>,
    autotype: AutotypeForm,
    preset: Option<String>,
    tags: Id<TagInput>,
    expires: Id<Checkbox>,
    date: Id<DateEdit>,
    date_note: Id<Label>,
    time: Id<TimeEdit>,
    error: Id<Label>,
    save: Id<Button>,
    cancel: Id<Button>,
    mode: Mode,
    base: EntryDraft,
    groups: Vec<Vec<String>>,
    origin: Vec<String>,
    saving: bool,
    asking: bool,
    snapshot: String,
    current: Kind,
    otp: Option<Secret>,
    url_rows: Vec<UrlRow>,
    custom_rows: Vec<CustomRow>,
    kind_rows: Vec<KindRow>,
    file_items: Vec<FileItem>,
    removed: Vec<String>,
}

fn icon_button(ui: &mut Ui, parent: Id<Container>, icon: &str, tip: &str) -> Id<Button> {
    ui.add(
        parent,
        Button::icon(icon)
            .style(ButtonStyle::Compact)
            .tooltip(tip.to_string()),
        Layout::default(),
    )
}

fn row_layout() -> Layout {
    Layout::row().gap(Space::Sm).align(Align::Center)
}

fn section(ui: &mut Ui, parent: Id<Container>, text: &str) -> (Section, Id<Container>) {
    let root = ui.add(
        parent,
        Container::new(),
        Layout::column().gap(Space::Xs).align(Align::Stretch),
    );
    let caption = ui.add(root, Label::new(text).tone(Tone::Muted), Layout::default());
    (Section { root, caption }, root)
}

fn clear(ui: &mut Ui, parent: Id<Container>) {
    for child in ui.children(parent).to_vec() {
        ui.remove(child);
    }
}

fn text_of(ui: &Ui, id: Id<TextInput>) -> String {
    ui.get(id)
        .map(|t| t.value().to_string())
        .unwrap_or_default()
}

fn stored(protected: bool, text: String) -> Value {
    if protected {
        Value::Protected(Secret::new(text))
    } else {
        Value::Plain(text)
    }
}

fn is_extra_url(name: &str) -> bool {
    name.starts_with(EXTRA_URL_PREFIX)
}

fn parse_date(text: &str) -> Option<CivilDate> {
    let mut parts = text.trim().split('-');
    let y = parts.next()?.parse::<i32>().ok()?;
    let m = parts.next()?.parse::<u8>().ok()?;
    let d = parts.next()?.parse::<u8>().ok()?;
    CivilDate::new(y, m, d)
}

fn parse_month_year(text: &str) -> Option<(u8, i32)> {
    let (m, y) = text.trim().split_once('/')?;
    let month = m
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|m| (1..=12).contains(m))?;
    let year = y.trim().parse::<i32>().ok()?;
    Some((month, if year < 100 { 2000 + year } else { year }))
}

impl Editor {
    pub fn build(ui: &mut Ui, parent: Id<Container>) -> Editor {
        let m = ui.theme().metrics;
        let root = ui.add(
            parent,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let header = ui.add(
            root,
            Container::new(),
            Layout::column()
                .pad(Space::Md)
                .align(Align::Stretch)
                .shrink(0.0),
        );
        let heading = ui.add(header, super::vault_page::heading(""), Layout::default());
        let scroll = ui.add(root, Container::new(), Layout::scroll().pad(Space::Md));
        let body = ui.add(
            scroll,
            Container::new(),
            Layout::column().gap(Space::Md).align(Align::Stretch),
        );
        let (_, c) = section(ui, body, "Kind");
        let kind = ui.add(
            c,
            ComboBox::new(Kind::ALL.iter().map(|k| k.label()), Some(0)),
            Layout::default(),
        );
        let (_, c) = section(ui, body, "Title");
        let title = ui.add(c, TextInput::new(), Layout::default());
        let (_, c) = section(ui, body, "Folder");
        let folder = ui.add(c, ComboBox::new([TOP_LEVEL], Some(0)), Layout::default());
        let (username_box, c) = section(ui, body, "Username");
        let username = ui.add(c, TextInput::new(), Layout::default());
        let (password_box, c) = section(ui, body, "Password");
        let line = ui.add(c, Container::new(), row_layout());
        let password = ui.add(
            line,
            TextInput::password().mono(),
            Layout::default().grow(1.0),
        );
        let generate = ui.add(
            line,
            Button::new("Generate\u{2026}").style(ButtonStyle::Compact),
            Layout::default().shrink(0.0),
        );
        let regenerate = ui.add(
            line,
            Button::new("Regenerate").style(ButtonStyle::Compact),
            Layout::default().shrink(0.0),
        );
        ui.set_hidden(regenerate, true);
        let meter = StrengthMeter::build(ui, c, "Password strength");
        let (url_box, c) = section(ui, body, "Website");
        let urls = ui.add(
            c,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        let add_url = ui.add(
            c,
            Button::icon(ICON_ADD)
                .caption("Add website")
                .style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        );
        let subdomains = ui.add(
            c,
            Checkbox::new("Fill on subdomains of these websites too", false),
            Layout::default(),
        );
        let (otp_box, c) = section(ui, body, "One-time password");
        let line = ui.add(c, Container::new(), row_layout());
        let otp_status = ui.add(
            line,
            Label::new("Not set").tone(Tone::Muted),
            Layout::default().grow(1.0),
        );
        let otp_set = ui.add(
            line,
            Button::new("Set up\u{2026}").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let otp_clear = ui.add(
            line,
            Button::new("Remove").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let kind_fields = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Md).align(Align::Stretch),
        );
        let (_, c) = section(ui, body, "Custom fields");
        let custom = ui.add(
            c,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        let add_field = ui.add(
            c,
            Button::icon(ICON_ADD)
                .caption("Add field")
                .style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        );
        let (_, c) = section(ui, body, "Attachments");
        let files = ui.add(
            c,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        let add_files = ui.add(
            c,
            Button::icon(ICON_ADD)
                .caption("Add files\u{2026}")
                .style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        );
        let (notes_box, c) = section(ui, body, "Notes");
        let notes = ui.add(
            c,
            TextArea::new().wrap(true).label("Notes"),
            Layout::default().min_h(m.control_h * NOTES_ROWS),
        );
        let (_, c) = section(ui, body, "Tags");
        let tags = ui.add(
            c,
            TagInput::new().placeholder("Add a tag"),
            Layout::default(),
        );
        let favourite = ui.add(body, Checkbox::new("Favourite", false), Layout::default());
        let expiry = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Xs).align(Align::Stretch),
        );
        let expiry_line = ui.add(expiry, Container::new(), row_layout());
        let expires = ui.add(
            expiry_line,
            Checkbox::new("Expires", false),
            Layout::default(),
        );
        let today = CivilDate::today().add_days(EXPIRY_DAYS);
        let date = ui.add(expiry_line, DateEdit::new(today), Layout::default());
        let time = ui.add(expiry_line, TimeEdit::new(12, 0), Layout::default());
        let date_note = ui.add(
            expiry,
            Label::new(locale::format_date(today, DateStyle::Long)).tone(Tone::Muted),
            Layout::default(),
        );
        ui.set_disabled(date, true);
        ui.set_disabled(time, true);
        ui.set_hidden(date_note, true);
        let autotype = AutotypeForm::build(ui, body);
        let footer = ui.add(
            root,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .pad(Space::Md)
                .align(Align::Stretch)
                .shrink(0.0),
        );
        let error = ui.add(
            footer,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        let actions = ui.add(footer, Container::new(), row_layout());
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
            scroll,
            kind,
            title,
            folder,
            username,
            username_box,
            password,
            password_box,
            generate,
            regenerate,
            meter,
            url_box,
            urls,
            add_url,
            subdomains,
            otp_box,
            otp_status,
            otp_set,
            otp_clear,
            kind_fields,
            custom,
            add_field,
            files,
            add_files,
            notes,
            notes_box,
            favourite,
            autotype,
            preset: None,
            tags,
            expires,
            date,
            date_note,
            time,
            error,
            save,
            cancel,
            mode: Mode::Closed,
            base: EntryDraft::default(),
            groups: Vec::new(),
            origin: Vec::new(),
            saving: false,
            asking: false,
            snapshot: String::new(),
            current: Kind::Login,
            otp: None,
            url_rows: Vec::new(),
            custom_rows: Vec::new(),
            kind_rows: Vec::new(),
            file_items: Vec::new(),
            removed: Vec::new(),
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
        self.editor.file_items.clear();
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

    fn editor_url_row(&mut self, ui: &mut Ui, text: &str) {
        let row = ui.add(self.editor.urls, Container::new(), row_layout());
        let input = ui.add(
            row,
            TextInput::new().with_value(text),
            Layout::default().grow(1.0),
        );
        let remove = icon_button(ui, row, ICON_REMOVE, "Remove website");
        self.editor.url_rows.push(UrlRow { row, input, remove });
        self.editor_sync_urls(ui);
    }

    fn editor_sync_urls(&self, ui: &mut Ui) {
        let alone = self.editor.url_rows.len() < 2;
        for r in &self.editor.url_rows {
            ui.set_hidden(r.remove, alone);
        }
    }

    fn editor_custom_row(&mut self, ui: &mut Ui, name: &str, value: &Value) {
        let row = ui.add(self.editor.custom, Container::new(), row_layout());
        let hidden_on = value.is_protected();
        let name_input = ui.add(
            row,
            TextInput::new().with_value(name).placeholder("Name"),
            Layout::default().grow(1.0),
        );
        let value_input = ui.add(
            row,
            TextInput::password()
                .with_value(value.as_str())
                .placeholder("Value"),
            Layout::default().grow(2.0),
        );
        ui.update(value_input, |t| t.set_shown(!hidden_on));
        let hidden = ui.add(row, Switch::new("Hidden", hidden_on), Layout::default());
        let up = icon_button(ui, row, ICON_UP, "Move up");
        let down = icon_button(ui, row, ICON_DOWN, "Move down");
        let remove = icon_button(ui, row, ICON_REMOVE, "Remove field");
        self.editor.custom_rows.push(CustomRow {
            row,
            name: name_input,
            value: value_input,
            hidden,
            up,
            down,
            remove,
        });
    }

    fn editor_kind_row(&mut self, ui: &mut Ui, field: &'static Field, value: &str) {
        let m = ui.theme().metrics;
        let block = ui.add(
            self.editor.kind_fields,
            Container::new(),
            Layout::column().gap(Space::Xs).align(Align::Stretch),
        );
        caption(ui, block, field.label);
        let input = match field.control {
            Control::Multiline => {
                let area = ui.add(
                    block,
                    TextArea::new().wrap(true).label(field.label),
                    Layout::default().min_h(m.control_h * MULTILINE_ROWS),
                );
                ui.update(area, |a| a.set_text(value));
                Input::Multi(area)
            }
            Control::Choice(options) => {
                let at = options.iter().position(|o| *o == value).or(Some(0));
                let combo = ui.add(
                    block,
                    ComboBox::new(options.iter().copied(), at),
                    Layout::default(),
                );
                Input::Choice(combo, options)
            }
            Control::Date => {
                let line = ui.add(block, Container::new(), row_layout());
                let set = parse_date(value);
                let on = ui.add(line, Checkbox::new("Set", set.is_some()), Layout::default());
                let date = ui.add(
                    line,
                    DateEdit::new(set.unwrap_or_else(CivilDate::today)),
                    Layout::default(),
                );
                ui.set_disabled(date, set.is_none());
                Input::Date { on, date }
            }
            Control::MonthYear => {
                let line = ui.add(block, Container::new(), row_layout());
                let set = parse_month_year(value);
                let today = CivilDate::today();
                let on = ui.add(line, Checkbox::new("Set", set.is_some()), Layout::default());
                let (m0, y0) = set.unwrap_or((today.month(), today.year()));
                let month = ui.add(
                    line,
                    ComboBox::new(
                        (1..=12u8).map(|n| locale::month_name(n, false)),
                        Some(usize::from(m0.saturating_sub(1))),
                    ),
                    Layout::default(),
                );
                let year = ui.add(
                    line,
                    SpinBox::new(YEAR_MIN, YEAR_MAX, f64::from(y0)).step(1.0),
                    Layout::default(),
                );
                ui.set_disabled(month, set.is_none());
                ui.set_disabled(year, set.is_none());
                Input::Month { on, month, year }
            }
            _ => {
                let mut t = if field.protected {
                    TextInput::password()
                } else {
                    TextInput::new()
                };
                t = t.with_value(value);
                Input::Text(ui.add(block, t, Layout::default()))
            }
        };
        self.editor.kind_rows.push(KindRow { field, input });
    }

    fn editor_kind_value(&self, ui: &Ui, row: &KindRow) -> String {
        match &row.input {
            Input::Text(t) => text_of(ui, *t),
            Input::Multi(a) => ui.get(*a).map(TextArea::text).unwrap_or_default(),
            Input::Choice(c, options) => ui
                .get(*c)
                .and_then(ComboBox::value)
                .and_then(|i| options.get(i))
                .map(|o| (*o).to_string())
                .unwrap_or_default(),
            Input::Date { on, date } => {
                if !ui.get(*on).is_some_and(Checkbox::value) {
                    return String::new();
                }
                ui.get(*date).map_or_else(String::new, |d| {
                    let d = d.value();
                    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
                })
            }
            Input::Month { on, month, year } => {
                if !ui.get(*on).is_some_and(Checkbox::value) {
                    return String::new();
                }
                let m = ui
                    .get(*month)
                    .and_then(ComboBox::value)
                    .map_or(1, |i| i + 1);
                let y = ui.get(*year).map_or(0.0, SpinBox::value) as i32;
                format!("{m:02}/{y:04}")
            }
        }
    }

    fn editor_collect(&self, ui: &Ui, keep_empty_kind_fields: bool) -> Carry {
        let urls = self
            .editor
            .url_rows
            .iter()
            .map(|r| text_of(ui, r.input).trim().to_string())
            .filter(|u| !u.is_empty())
            .collect();
        let mut custom = Vec::new();
        for row in &self.editor.kind_rows {
            let text = self.editor_kind_value(ui, row);
            if keep_empty_kind_fields || !text.is_empty() {
                custom.push((row.field.name.to_string(), row.field.value(text)));
            }
        }
        custom.extend(self.editor_custom_values(ui));
        Carry { urls, custom }
    }

    fn editor_custom_values(&self, ui: &Ui) -> Vec<(String, Value)> {
        self.editor
            .custom_rows
            .iter()
            .map(|row| {
                let hidden = ui.get(row.hidden).is_some_and(Switch::value);
                (
                    text_of(ui, row.name).trim().to_string(),
                    stored(hidden, text_of(ui, row.value)),
                )
            })
            .collect()
    }

    fn editor_layout(&mut self, ui: &mut Ui, kind: Kind, mut carry: Carry) {
        self.editor.current = kind;
        let at = Kind::ALL.iter().position(|k| *k == kind);
        ui.update(self.editor.kind, |c| c.set_value(at));
        let sections: [(&Section, &str); 5] = [
            (&self.editor.username_box, USERNAME),
            (&self.editor.password_box, PASSWORD),
            (&self.editor.url_box, URL),
            (&self.editor.otp_box, OTP),
            (&self.editor.notes_box, NOTES),
        ];
        for (section, name) in sections {
            let found = kind.field(name);
            ui.set_hidden(section.root, found.is_none());
            if let Some(f) = found {
                ui.update(section.caption, |l| l.set_text(f.label));
            }
        }
        clear(ui, self.editor.kind_fields);
        self.editor.kind_rows.clear();
        let extra = kind
            .fields()
            .iter()
            .any(|f| f.is_stored_as_field() && !f.is_standard());
        ui.set_hidden(self.editor.kind_fields, !extra);
        for field in kind.fields() {
            if !field.is_stored_as_field() || field.is_standard() {
                continue;
            }
            let value = carry
                .custom
                .iter()
                .position(|(n, _)| n == field.name)
                .map(|i| carry.custom.remove(i).1);
            let text = value.as_ref().map_or("", Value::as_str).to_string();
            self.editor_kind_row(ui, field, &text);
        }
        clear(ui, self.editor.urls);
        self.editor.url_rows.clear();
        let mut urls = carry.urls;
        if urls.is_empty() {
            urls.push(String::new());
        }
        for u in &urls {
            self.editor_url_row(ui, u);
        }
        clear(ui, self.editor.custom);
        self.editor.custom_rows.clear();
        for (name, value) in &carry.custom {
            self.editor_custom_row(ui, name, value);
        }
    }

    fn editor_files(&mut self, ui: &mut Ui) {
        clear(ui, self.editor.files);
        for item in &mut self.editor.file_items {
            let row = ui.add(self.editor.files, Container::new(), row_layout());
            let size = item.size.map_or_else(String::new, |s| {
                format!(" ({})", rot_core::fmt::bytes(s as u64))
            });
            ui.add(
                row,
                Label::new(format!("{}{size}", item.name)),
                Layout::default().grow(1.0),
            );
            item.remove = Some(icon_button(ui, row, ICON_REMOVE, "Remove attachment"));
        }
    }

    pub(crate) fn editor_fill(&mut self, ui: &mut Ui, d: EntryDraft) {
        if !self.editor_active() {
            return;
        }
        self.editor_groups(ui);
        ui.scroll_to_top(self.editor.scroll);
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
            t.set_value(d.password.expose()) | t.set_shown(false)
        });
        ui.update(self.editor.notes, |t| t.set_text(&d.notes));
        ui.update(self.editor.favourite, |c| c.set_value(d.favourite));
        ui.update(self.editor.subdomains, |c| c.set_value(d.subdomains));
        self.editor.autotype.fill(ui, &d.auto_type);
        self.editor_set_preset(ui, d.preset.clone());
        ui.update(self.editor.tags, |t| t.set_value(d.tags.clone()));
        let mut urls: Vec<String> = Vec::new();
        if !d.url.is_empty() {
            urls.push(d.url.clone());
        }
        let mut custom = Vec::new();
        for (name, value) in &d.custom {
            if passkey::ATTRIBUTES.contains(&name.as_str()) {
                continue;
            }
            if is_extra_url(name) {
                urls.push(value.as_str().to_string());
            } else {
                custom.push((name.clone(), value.clone()));
            }
        }
        self.editor_layout(ui, d.kind, Carry { urls, custom });
        self.editor.removed.clear();
        if let Mode::Edit(id) = self.editor.mode {
            self.editor.file_items = self
                .detail_attachments(id)
                .into_iter()
                .map(|(name, size)| FileItem {
                    name,
                    size: Some(size),
                    path: None,
                    remove: None,
                })
                .collect();
        }
        self.editor_files(ui);
        self.editor_set_otp(ui, d.otp.clone());
        let (date, h, m, _) = match d.expires {
            Some(t) => locale::unix_to_local(t),
            None => (CivilDate::today().add_days(EXPIRY_DAYS), 12, 0, 0),
        };
        ui.update(self.editor.expires, |c| c.set_value(d.expires.is_some()));
        ui.update(self.editor.date, |w| w.set_value(date));
        ui.update(self.editor.time, |w| w.set_value(h, m, 0));
        ui.set_disabled(self.editor.date, d.expires.is_none());
        ui.set_disabled(self.editor.time, d.expires.is_none());
        ui.set_hidden(self.editor.date_note, d.expires.is_none());
        ui.set_hidden(self.editor.error, true);
        ui.set_disabled(self.editor.save, false);
        self.editor.base = d;
        self.editor.saving = false;
        self.editor.asking = false;
        self.editor_date_note(ui);
        self.editor.snapshot = self.editor_state(ui);
        self.editor_rate(ui);
        self.vault_set_enabled(ui, false);
        self.pane(ui, Pane::Editor);
        ui.set_focus(Some(self.editor.title.id()));
    }

    pub(crate) fn editor_set_otp(&mut self, ui: &mut Ui, otp: Option<Secret>) {
        let otp = otp.filter(|s| !s.is_empty());
        let status = otp.as_ref().map_or_else(
            || "Not set".to_string(),
            |s| totp_setup::summary(s.expose()),
        );
        ui.update(self.editor.otp_status, |l| l.set_text(status));
        ui.set_hidden(self.editor.otp_clear, otp.is_none());
        self.editor.otp = otp;
    }

    pub(crate) fn editor_hide(&mut self, ui: &mut Ui) {
        self.editor.mode = Mode::Closed;
        self.editor.saving = false;
        self.editor.base = EntryDraft::default();
        self.editor.otp = None;
        self.editor.autotype.clear(ui);
        self.editor_set_preset(ui, None);
        self.editor.file_items.clear();
        self.editor.removed.clear();
        self.editor.kind_rows.clear();
        self.editor.custom_rows.clear();
        self.editor.url_rows.clear();
        for c in [
            self.editor.kind_fields,
            self.editor.custom,
            self.editor.urls,
            self.editor.files,
        ] {
            clear(ui, c);
        }
        ui.update(self.editor.password, |t| t.set_value(""));
        ui.update(self.editor.notes, |t| t.set_text(""));
        ui.update(self.editor.title, |t| t.set_value(""));
        ui.update(self.editor.username, |t| t.set_value(""));
        ui.update(self.editor.tags, |t| t.set_value(Vec::new()));
        ui.set_hidden(self.editor.root, true);
        self.vault_set_enabled(ui, true);
    }

    fn editor_state(&self, ui: &Ui) -> String {
        let carry = self.editor_collect(ui, true);
        let e = &self.editor;
        let pick = |id: Id<ComboBox>| ui.get(id).and_then(ComboBox::value).unwrap_or_default();
        let mut parts = vec![
            e.current.label().to_string(),
            text_of(ui, e.title),
            text_of(ui, e.username),
            text_of(ui, e.password),
            ui.get(e.notes).map(TextArea::text).unwrap_or_default(),
            ui.get(e.favourite).is_some_and(Checkbox::value).to_string(),
            ui.get(e.subdomains)
                .is_some_and(Checkbox::value)
                .to_string(),
            pick(e.folder).to_string(),
            ui.get(e.expires).is_some_and(Checkbox::value).to_string(),
            ui.get(e.date)
                .map(|d| d.value().to_string())
                .unwrap_or_default(),
            format!("{:?}", ui.get(e.time).map(TimeEdit::value)),
            e.otp
                .as_ref()
                .map(|s| s.expose().to_string())
                .unwrap_or_default(),
            e.preset.clone().unwrap_or_default(),
            format!("{:?}", e.autotype.collect(ui)),
            ui.get(e.tags)
                .map(|t| format!("{:?}|{}", t.value(), t.pending()))
                .unwrap_or_default(),
            carry.urls.join("\u{1e}"),
        ];
        parts.extend(
            carry
                .custom
                .iter()
                .map(|(n, v)| format!("{n}={}", v.as_str())),
        );
        parts.extend(e.file_items.iter().map(|f| f.name.clone()));
        parts.extend(e.removed.iter().cloned());
        parts.join("\u{1f}")
    }

    pub(crate) fn editor_cancel(&mut self, ui: &mut Ui) {
        if !self.editor_active() || self.editor.asking {
            return;
        }
        if self.editor_state(ui) == self.editor.snapshot {
            self.editor_discard(ui);
            return;
        }
        let spec = MessageDialog::confirm(
            "Discard changes?",
            "This item has changes that have not been saved.",
            "Discard",
        )
        .destructive()
        .cancel_label("Keep editing")
        .spec();
        self.editor.asking = true;
        self.open(ui, spec, Pending::DiscardEditor);
    }

    pub(crate) fn editor_discard_answered(&mut self, ui: &mut Ui, discard: bool) {
        self.editor.asking = false;
        if discard {
            self.editor_discard(ui);
        }
    }

    fn editor_discard(&mut self, ui: &mut Ui) {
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

    pub(crate) fn editor_fill_password(&mut self, ui: &mut Ui, text: &str, preset: Option<&str>) {
        if !self.editor_active() {
            return;
        }
        ui.update(self.editor.password, |t| {
            t.set_value(text) | t.set_shown(true)
        });
        if let Some(name) = preset.filter(|p| !p.is_empty()) {
            self.editor_set_preset(ui, Some(name.to_string()));
        }
        self.editor_rate(ui);
    }

    fn editor_set_preset(&mut self, ui: &mut Ui, preset: Option<String>) {
        ui.set_hidden(self.editor.regenerate, preset.is_none());
        self.editor.preset = preset;
    }

    fn editor_regenerate(&mut self, ui: &mut Ui) {
        let Some(name) = self.editor.preset.clone() else {
            return;
        };
        let presets = rot_vault::generate::presets_from_config(&self.config.generator.presets);
        let Some(preset) = presets.iter().find(|p| p.name == name) else {
            self.say(ui, format!("The preset {name} no longer exists."));
            return;
        };
        match rot_vault::generate::generate(&preset.recipe) {
            Ok(g) => self.editor_fill_password(ui, g.secret.expose(), Some(&name)),
            Err(e) => self.problem(ui, e),
        }
    }

    fn editor_date_note(&mut self, ui: &mut Ui) {
        let Some(date) = ui.get(self.editor.date).map(DateEdit::value) else {
            return;
        };
        let text = locale::format_date(date, DateStyle::Long);
        ui.update(self.editor.date_note, |l| l.set_text(text));
    }

    fn editor_rate(&mut self, ui: &mut Ui) {
        let password = text_of(ui, self.editor.password);
        let title = text_of(ui, self.editor.title);
        let user = text_of(ui, self.editor.username);
        self.editor
            .meter
            .show(ui, &password, &[title.as_str(), user.as_str()]);
    }

    pub(crate) fn editor_files_picked(&mut self, ui: &mut Ui, r: &DialogResult) {
        if r.is(FILE_OK) {
            self.editor_add_files(ui, r.paths());
        }
    }

    pub(crate) fn editor_add_files(&mut self, ui: &mut Ui, paths: Vec<PathBuf>) {
        if !self.editor_active() {
            return;
        }
        for path in paths {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.editor.file_items.push(FileItem {
                name,
                size: None,
                path: Some(path),
                remove: None,
            });
        }
        self.editor_files(ui);
    }

    fn editor_custom_names(&self, ui: &Ui, kind_names: &[&str]) -> Result<(), String> {
        let mut seen: Vec<String> = kind_names.iter().map(|n| (*n).to_string()).collect();
        for row in &self.editor.custom_rows {
            let name = text_of(ui, row.name).trim().to_string();
            let value = text_of(ui, row.value);
            if name.is_empty() {
                if value.is_empty() {
                    continue;
                }
                return Err("Give every custom field a name.".to_string());
            }
            if STANDARD_FIELDS.contains(&name.as_str())
                || is_extra_url(&name)
                || passkey::ATTRIBUTES.contains(&name.as_str())
            {
                return Err(format!("{name} is reserved. Choose another field name."));
            }
            if seen.contains(&name) {
                return Err(format!("There are two fields called {name}."));
            }
            seen.push(name);
        }
        Ok(())
    }

    pub(crate) fn editor_save(&mut self, ui: &mut Ui) {
        if !self.editor_active() || self.editor.saving {
            return;
        }
        let title = text_of(ui, self.editor.title).trim().to_string();
        if title.is_empty() {
            self.editor_error(ui, "Give the item a title.");
            return;
        }
        let kind = self.editor.current;
        let kind_names: Vec<&str> = kind
            .fields()
            .iter()
            .filter(|f| f.is_stored_as_field())
            .map(|f| f.name)
            .collect();
        if let Err(e) = self.editor_custom_names(ui, &kind_names) {
            self.editor_error(ui, &e);
            return;
        }
        let carry = self.editor_collect(ui, true);
        let mut draft = self.editor.base.clone();
        draft.kind = kind;
        draft.title = title;
        draft.username = text_of(ui, self.editor.username);
        draft.password = Secret::new(text_of(ui, self.editor.password));
        let mut urls = carry.urls.into_iter();
        draft.url = urls.next().unwrap_or_default();
        draft.custom = carry
            .custom
            .into_iter()
            .filter(|(n, v)| !(n.is_empty() && v.as_str().is_empty()))
            .collect();
        for (n, url) in urls.enumerate() {
            draft.custom.push((extra_url_name(n), Value::Plain(url)));
        }
        draft.custom.extend(
            self.editor
                .base
                .custom
                .iter()
                .filter(|(n, _)| passkey::ATTRIBUTES.contains(&n.as_str()))
                .cloned(),
        );
        draft.otp = self.editor.otp.clone();
        draft.notes = ui
            .get(self.editor.notes)
            .map(TextArea::text)
            .unwrap_or_default();
        draft.favourite = ui.get(self.editor.favourite).is_some_and(Checkbox::value);
        draft.subdomains = ui.get(self.editor.subdomains).is_some_and(Checkbox::value);
        draft.auto_type = self.editor.autotype.collect(ui);
        draft.preset = self.editor.preset.clone();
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
                (Some(d), Some((h, m, _))) => locale::local_to_unix_at(d, h, m, 0),
                _ => None,
            }
        } else {
            None
        };
        if expires && draft.expires.is_none() {
            self.editor_error(ui, "That expiry date does not exist.");
            return;
        }
        kind.protect(&mut draft);
        let group = ui
            .get(self.editor.folder)
            .and_then(ComboBox::value)
            .and_then(|i| self.editor.groups.get(i))
            .cloned()
            .unwrap_or_default();
        let attach: Vec<PathBuf> = self
            .editor
            .file_items
            .iter()
            .filter_map(|f| f.path.clone())
            .collect();
        let (edits, select) = match self.editor.mode.clone() {
            Mode::Closed => return,
            Mode::New => (vec![Edit::Create { group, draft }], None),
            Mode::Edit(id) => {
                let mut edits = vec![Edit::Update { id, draft }];
                for name in &self.editor.removed {
                    edits.push(Edit::RemoveAttachment {
                        id,
                        name: name.clone(),
                    });
                }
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
        self.vault_send(
            ui,
            Req::Apply {
                edits,
                select,
                attach,
            },
        );
    }

    fn editor_error(&mut self, ui: &mut Ui, text: &str) {
        ui.update(self.editor.error, |l| l.set_text(text));
        ui.set_hidden(self.editor.error, false);
    }

    fn editor_swap_custom(&mut self, ui: &mut Ui, i: usize, j: usize) {
        let mut rows = self.editor_custom_values(ui);
        rows.swap(i, j);
        clear(ui, self.editor.custom);
        self.editor.custom_rows.clear();
        for (name, value) in &rows {
            self.editor_custom_row(ui, name, value);
        }
    }

    fn editor_click(&mut self, ui: &mut Ui, w: WidgetId) -> bool {
        if self.editor.autotype.click(ui, w) {
            return true;
        }
        let e = &self.editor;
        if w == e.save.id() {
            self.editor_save(ui);
        } else if w == e.cancel.id() {
            self.editor_cancel(ui);
        } else if w == e.generate.id() {
            self.generator(ui, Fill::Editor);
        } else if w == e.regenerate.id() {
            self.editor_regenerate(ui);
        } else if w == e.add_url.id() {
            self.editor_url_row(ui, "");
        } else if w == e.add_field.id() {
            self.editor_custom_row(ui, "", &Value::Plain(String::new()));
        } else if w == e.add_files.id() {
            let d = FileDialog::open().title("Attach files").multiple(true);
            let id = ui.open_file_dialog(d);
            self.tag(id, Pending::EditorFiles);
        } else if w == e.otp_set.id() {
            let current = self.editor.otp.clone();
            self.totp_setup_open(ui, current.as_ref());
        } else if w == e.otp_clear.id() {
            self.editor_set_otp(ui, None);
        } else if let Some(i) = e.url_rows.iter().position(|r| r.remove.id() == w) {
            let row = self.editor.url_rows.remove(i);
            ui.remove(row.row);
            self.editor_sync_urls(ui);
        } else if let Some(i) = e.custom_rows.iter().position(|r| r.remove.id() == w) {
            let row = self.editor.custom_rows.remove(i);
            ui.remove(row.row);
        } else if let Some(i) = e.custom_rows.iter().position(|r| r.up.id() == w) {
            if i > 0 {
                self.editor_swap_custom(ui, i, i - 1);
            }
        } else if let Some(i) = e.custom_rows.iter().position(|r| r.down.id() == w) {
            if i + 1 < self.editor.custom_rows.len() {
                self.editor_swap_custom(ui, i, i + 1);
            }
        } else if let Some(i) = e
            .file_items
            .iter()
            .position(|f| f.remove.is_some_and(|b| b.id() == w))
        {
            let item = self.editor.file_items.remove(i);
            if item.path.is_none() {
                self.editor.removed.push(item.name);
            }
            self.editor_files(ui);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn editor_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        if !self.editor_active() {
            return Some(e);
        }
        match e {
            Event::Clicked(w) if self.editor_click(ui, w) => None,
            Event::SelectionChanged(w, i) if w == self.editor.kind.id() => {
                if let Some(kind) = Kind::ALL.get(i).copied() {
                    let carry = self.editor_collect(ui, false);
                    self.editor_layout(ui, kind, carry);
                    ui.scroll_to_top(self.editor.scroll);
                }
                None
            }
            Event::Toggled(w, on) if w == self.editor.expires.id() => {
                ui.set_disabled(self.editor.date, !on);
                ui.set_disabled(self.editor.time, !on);
                ui.set_hidden(self.editor.date_note, !on);
                None
            }
            Event::Changed(w) if w == self.editor.date.id() => {
                self.editor_date_note(ui);
                None
            }
            Event::Toggled(w, on) => {
                if let Some(v) = self
                    .editor
                    .custom_rows
                    .iter()
                    .find(|r| r.hidden.id() == w)
                    .map(|r| r.value)
                {
                    ui.update(v, |t| t.set_shown(!on));
                    return None;
                }
                for row in &self.editor.kind_rows {
                    match &row.input {
                        Input::Date { on: c, date } if c.id() == w => {
                            ui.set_disabled(*date, !on);
                            return None;
                        }
                        Input::Month { on: c, month, year } if c.id() == w => {
                            ui.set_disabled(*month, !on);
                            ui.set_disabled(*year, !on);
                            return None;
                        }
                        _ => {}
                    }
                }
                Some(Event::Toggled(w, on))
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
