use rot_ui::StatusReport;
use std::time::{Duration, Instant};

use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, ButtonStyle, Container, Event, Id, Label, Layout, Ring, Space, Span, TextRole,
    Tone, Ui, WidgetId,
};
use rot_vault::Uuid;
use rot_vault::edit::Edit;
use rot_vault::otp::TotpCode;
use rot_vault::view::{EXTRA_URL_PREFIX, EntryDetail, PASSWORD};

use super::attachments::FileRow;
use super::vault_page::{Phase, heading, set_heading};
use super::{Local, Secrets};
use crate::worker::{Req, Then};

const MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";
const WARN_SECONDS: i64 = 5;
const ICON_COPY: &str = "edit-copy-symbolic;edit-copy";
const ICON_SHOW: &str = "view-reveal-symbolic;password-show-on;view-reveal";
const ICON_OPEN: &str = "web-browser-symbolic;external-link-symbolic;send-to-symbolic";
const ICON_FAVOURITE: &str = "starred-symbolic;starred;emblem-favorite";
const ICON_PLAIN: &str = "non-starred-symbolic;non-starred";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pane {
    #[default]
    Empty,
    Detail,
    Editor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Username,
    Password,
    Totp,
    Url(String),
    Notes,
    Plain(String),
    Hidden(String),
}

struct RowSpec<'a> {
    caption: &'a str,
    text: &'a str,
    kind: Kind,
    mono: bool,
    reveal: bool,
    open: bool,
    ring: bool,
}

impl<'a> RowSpec<'a> {
    fn new(caption: &'a str, text: &'a str, kind: Kind) -> RowSpec<'a> {
        RowSpec {
            caption,
            text,
            kind,
            mono: false,
            reveal: false,
            open: false,
            ring: false,
        }
    }

    fn secret(mut self) -> RowSpec<'a> {
        self.mono = true;
        self.reveal = true;
        self
    }

    fn opens(mut self) -> RowSpec<'a> {
        self.open = true;
        self
    }

    fn counting(mut self) -> RowSpec<'a> {
        self.mono = true;
        self.ring = true;
        self
    }
}

struct FieldRow {
    kind: Kind,
    value: Id<Label>,
    copy: Id<Button>,
    reveal: Option<Id<Button>>,
    open: Option<Id<Button>>,
    ring: Option<Id<Ring>>,
    shown: bool,
}

pub struct Detail {
    empty: Id<Label>,
    root: Id<Container>,
    title: Id<Label>,
    fav: Id<Button>,
    edit: Id<Button>,
    meta: Id<Label>,
    badges: Id<Container>,
    rows: Id<Container>,
    footer: Id<Container>,
    files: Vec<FileRow>,
    history: Option<Id<Button>>,
    current: Option<EntryDetail>,
    fields: Vec<FieldRow>,
    code: String,
    reveal_token: u64,
    totp_token: u64,
}

impl Detail {
    pub fn build(ui: &mut Ui, parent: Id<Container>) -> Detail {
        let empty = ui.add(
            parent,
            Label::new("Select an item to see its details.").tone(Tone::Muted),
            Layout::default().grow(1.0).align_self(Align::Center),
        );
        let root = ui.add(
            parent,
            Container::new(),
            Layout::column().align(Align::Stretch),
        );
        let scroll = ui.add(root, Container::new(), Layout::scroll());
        let footer = ui.add(
            root,
            Container::new(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Md)
                .align(Align::Center)
                .shrink(0.0),
        );
        ui.set_hidden(footer, true);
        let body = ui.add(
            scroll,
            Container::new(),
            Layout::column()
                .gap(Space::Md)
                .pad(Space::Md)
                .align(Align::Stretch),
        );
        let head = ui.add(
            body,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let title = ui.add(head, heading(""), Layout::default().grow(1.0));
        let fav = ui.add(
            head,
            Button::icon(ICON_PLAIN)
                .style(ButtonStyle::Compact)
                .tooltip("Favourite"),
            Layout::default(),
        );
        let edit = ui.add(
            head,
            Button::new("Edit").tooltip("Edit this item"),
            Layout::default(),
        );
        let meta = ui.add(
            body,
            Label::new("").tone(Tone::Muted).wrap(true),
            Layout::default(),
        );
        let badges = ui.add(body, Container::new(), Layout::row().gap(Space::Sm).wrap());
        let rows = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Md).align(Align::Stretch),
        );
        ui.set_hidden(root, true);
        Detail {
            empty,
            root,
            title,
            fav,
            edit,
            meta,
            badges,
            rows,
            footer,
            files: Vec::new(),
            history: None,
            current: None,
            fields: Vec::new(),
            code: String::new(),
            reveal_token: 0,
            totp_token: 0,
        }
    }
}

fn group_code(code: &str) -> String {
    let n = code.chars().count();
    if n < 4 {
        return code.to_string();
    }
    let half = n.div_ceil(2);
    let (a, b): (String, String) = (
        code.chars().take(half).collect(),
        code.chars().skip(half).collect(),
    );
    format!("{a} {b}")
}

fn open_target(url: &str) -> String {
    if url.contains("://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

impl Secrets {
    fn mono_spans(&self, ui: &Ui, text: &str) -> Vec<Span> {
        let family = ui
            .theme()
            .role_style(TextRole::Mono)
            .families
            .first()
            .cloned();
        vec![Span {
            family,
            ..Span::new(0..text.len())
        }]
    }

    pub(crate) fn pane(&mut self, ui: &mut Ui, which: Pane) {
        ui.set_hidden(self.detail.empty, which != Pane::Empty);
        ui.set_hidden(self.detail.root, which != Pane::Detail);
        self.editor_show(ui, which == Pane::Editor);
    }

    fn detail_reset(&mut self, ui: &mut Ui) {
        self.detail.reveal_token += 1;
        self.detail.totp_token += 1;
        self.detail.current = None;
        self.detail.fields.clear();
        self.detail.files.clear();
        self.detail.history = None;
        self.detail.code.clear();
        ui.set_hidden(self.detail.footer, true);
        for parent in [self.detail.rows, self.detail.badges, self.detail.footer] {
            for child in ui.children(parent).to_vec() {
                ui.remove(child);
            }
        }
    }

    pub(crate) fn detail_clear(&mut self, ui: &mut Ui) {
        self.detail_reset(ui);
        ui.update(self.detail.empty, |l| {
            l.set_text("Select an item to see its details.")
        });
        if !self.editor_active() {
            self.pane(ui, Pane::Empty);
        }
    }

    pub(crate) fn detail_loading(&mut self, ui: &mut Ui) {
        self.detail_reset(ui);
        ui.update(self.detail.empty, |l| l.set_text("Opening\u{2026}"));
        if !self.editor_active() {
            self.pane(ui, Pane::Empty);
        }
    }

    fn field_row(&mut self, ui: &mut Ui, spec: RowSpec<'_>) {
        let RowSpec {
            caption,
            text,
            kind,
            mono,
            reveal,
            open,
            ring,
        } = spec;
        let block = ui.add(
            self.detail.rows,
            Container::new(),
            Layout::column().gap(Space::Xs).align(Align::Stretch),
        );
        ui.add(
            block,
            Label::new(caption).tone(Tone::Muted),
            Layout::default(),
        );
        let line = ui.add(
            block,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let mut label = Label::new(text).wrap(true);
        if mono {
            label = label.spans(self.mono_spans(ui, text));
        }
        let value = ui.add(line, label, Layout::default().grow(1.0));
        let ring = ring.then(|| ui.add(line, Ring::new(), Layout::default()));
        let reveal_id = (matches!(kind, Kind::Password | Kind::Hidden(_)) && reveal).then(|| {
            ui.add(
                line,
                Button::icon(ICON_SHOW)
                    .style(ButtonStyle::Compact)
                    .tooltip(format!("Show or hide the {}", caption.to_lowercase())),
                Layout::default(),
            )
        });
        let open_id = open.then(|| {
            ui.add(
                line,
                Button::icon(ICON_OPEN)
                    .style(ButtonStyle::Compact)
                    .tooltip("Open in the browser"),
                Layout::default(),
            )
        });
        let copy = ui.add(
            line,
            Button::icon(ICON_COPY)
                .style(ButtonStyle::Compact)
                .tooltip(format!("Copy the {}", caption.to_lowercase())),
            Layout::default(),
        );
        self.detail.fields.push(FieldRow {
            kind,
            value,
            copy,
            reveal: reveal_id,
            open: open_id,
            ring,
            shown: false,
        });
    }

    pub(crate) fn detail_show(&mut self, ui: &mut Ui, d: EntryDetail) {
        self.detail_reset(ui);
        let s = &d.summary;
        ui.update(self.detail.title, |l| set_heading(l, &s.title));
        let icon = if s.favourite {
            ICON_FAVOURITE
        } else {
            ICON_PLAIN
        };
        ui.update(self.detail.fav, |b| b.set_icon(icon));
        let mut meta = format!(
            "{} \u{b7} Changed {}",
            if s.group.is_empty() {
                "Top level".to_string()
            } else {
                s.group.join(" / ")
            },
            rot_core::fmt::ago(s.modified, rot_core::fmt::now())
        );
        if let Some(t) = s.expires {
            meta.push_str(&format!(" \u{b7} Expires {}", rot_core::fmt::date(t)));
        }
        ui.update(self.detail.meta, |l| l.set_text(meta));
        let f = s.flags;
        for (on, text, tone) in [
            (f.pwned, "Found in a known data breach", Tone::Urgent),
            (f.expired, "Expired", Tone::Urgent),
            (f.weak, "Weak password", Tone::Warning),
            (f.reused, "Used by other items", Tone::Warning),
            (f.old, "Not changed in a long time", Tone::Warning),
            (f.expiring, "Expires soon", Tone::Warning),
            (
                f.insecure,
                "The site address is not encrypted (http)",
                Tone::Warning,
            ),
            (
                f.no_2fa,
                "The site offers two-factor sign-in, but no one-time code is stored",
                Tone::Warning,
            ),
        ] {
            if on {
                ui.add(
                    self.detail.badges,
                    Label::new(text).tone(tone),
                    Layout::default(),
                );
            }
        }
        if !s.username.is_empty() {
            let name = s.username.clone();
            self.field_row(ui, RowSpec::new("Username", &name, Kind::Username));
        }
        if d.has_password {
            self.field_row(ui, RowSpec::new("Password", MASK, Kind::Password).secret());
        }
        if s.has_totp {
            self.field_row(
                ui,
                RowSpec::new("One-time password", "\u{2014}", Kind::Totp).counting(),
            );
        }
        let urls = s.urls.clone();
        for url in &urls {
            self.field_row(
                ui,
                RowSpec::new("Website", url, Kind::Url(url.clone())).opens(),
            );
        }
        if let Some(p) = &d.passkey {
            let text = if p.username.is_empty() {
                p.relying_party.clone()
            } else {
                format!("{} \u{b7} {}", p.relying_party, p.username)
            };
            self.field_row(
                ui,
                RowSpec::new("Passkey", &text, Kind::Plain("Passkey".into())),
            );
        }
        if !d.notes.is_empty() {
            let notes = d.notes.clone();
            self.field_row(ui, RowSpec::new("Notes", &notes, Kind::Notes));
        }
        for field in d
            .fields
            .iter()
            .filter(|f| !f.name.starts_with(EXTRA_URL_PREFIX))
        {
            let spec = match &field.value {
                Some(v) => RowSpec::new(&field.name, v, Kind::Plain(field.name.clone())),
                None => RowSpec::new(&field.name, MASK, Kind::Hidden(field.name.clone())).secret(),
            };
            self.field_row(ui, spec);
        }
        if !s.tags.is_empty() {
            let tags = s.tags.join(", ");
            ui.add(
                self.detail.rows,
                Label::new(format!("Tags: {tags}"))
                    .tone(Tone::Muted)
                    .wrap(true),
                Layout::default(),
            );
        }
        let files = d.attachment_list.clone();
        self.attachments_show(ui, &files);
        ui.set_hidden(self.detail.footer, d.history.is_empty());
        if !d.history.is_empty() {
            let b = ui.add(
                self.detail.footer,
                Button::new(format!("History ({})", d.history.len()))
                    .style(ButtonStyle::Compact)
                    .tooltip("Show earlier versions of this item"),
                Layout::default().shrink(0.0),
            );
            self.detail.history = Some(b);
        }
        let id = s.id;
        let has_totp = s.has_totp;
        self.detail.current = Some(d);
        if !self.editor_active() {
            self.pane(ui, Pane::Detail);
        }
        if has_totp {
            self.vault_send(ui, Req::Totp(id));
        }
    }

    fn field_named(&self, name: &str) -> Option<usize> {
        self.detail.fields.iter().position(|f| match &f.kind {
            Kind::Password => name == PASSWORD,
            Kind::Hidden(n) => n == name,
            _ => false,
        })
    }

    pub(crate) fn detail_current(&self) -> Option<&EntryDetail> {
        self.detail.current.as_ref()
    }

    pub(crate) fn detail_rows(&self) -> Id<Container> {
        self.detail.rows
    }

    pub(crate) fn detail_files(&self) -> &[FileRow] {
        &self.detail.files
    }

    pub(crate) fn detail_files_mut(&mut self) -> &mut Vec<FileRow> {
        &mut self.detail.files
    }

    pub(crate) fn detail_id(&self) -> Option<Uuid> {
        self.current_id()
    }

    pub(crate) fn detail_attachments(&self, id: Uuid) -> Vec<(String, usize)> {
        self.detail
            .current
            .as_ref()
            .filter(|d| d.summary.id == id)
            .map(|d| {
                d.attachment_list
                    .iter()
                    .map(|a| (a.name.clone(), a.size))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn detail_has_current(&self) -> bool {
        self.detail.current.is_some()
    }

    pub(crate) fn detail_summary(&self) -> Option<(Uuid, Vec<String>, String)> {
        let s = &self.detail.current.as_ref()?.summary;
        Some((s.id, s.group.clone(), s.title.clone()))
    }

    fn current_id(&self) -> Option<Uuid> {
        self.detail.current.as_ref().map(|d| d.summary.id)
    }

    pub(crate) fn detail_revealed(
        &mut self,
        ui: &mut Ui,
        id: Uuid,
        field: &str,
        then: Then,
        secret: Option<Secret>,
    ) {
        if self.current_id() != Some(id) {
            return;
        }
        let Some(secret) = secret else {
            self.problem(ui, "That field is empty.");
            return;
        };
        match then {
            Then::Copy => {
                let what = if field == PASSWORD {
                    "the password".to_string()
                } else {
                    field.to_string()
                };
                self.copy_secret_text(ui, secret.expose(), &what);
            }
            Then::Show => {
                let Some(i) = self.field_named(field) else {
                    return;
                };
                let spans = self.mono_spans(ui, secret.expose());
                let Some(row) = self.detail.fields.get_mut(i) else {
                    return;
                };
                row.shown = true;
                let value = row.value;
                ui.update(value, |l| l.set_text(secret.expose()) | l.set_spans(&spans));
                self.detail.reveal_token += 1;
                let secs = u64::from(self.config.secrets.reveal_seconds);
                if secs > 0
                    && let Some(w) = &self.waker
                {
                    w.send_after(
                        Duration::from_secs(secs),
                        Local::HideField(self.detail.reveal_token),
                    );
                }
            }
        }
    }

    fn detail_mask_all(&mut self, ui: &mut Ui) {
        let spans = self.mono_spans(ui, MASK);
        let shown: Vec<Id<Label>> = self
            .detail
            .fields
            .iter_mut()
            .filter(|f| f.shown)
            .map(|f| {
                f.shown = false;
                f.value
            })
            .collect();
        for v in shown {
            ui.update(v, |l| l.set_text(MASK) | l.set_spans(&spans));
        }
    }

    pub(crate) fn detail_hide(&mut self, ui: &mut Ui, token: u64) {
        if token == self.detail.reveal_token {
            self.detail_mask_all(ui);
        }
    }

    pub(crate) fn detail_totp(&mut self, ui: &mut Ui, id: Uuid, code: Option<TotpCode>) {
        if self.current_id() != Some(id) {
            return;
        }
        let Some(code) = code else { return };
        let Some(row) = self.detail.fields.iter().find(|f| f.kind == Kind::Totp) else {
            return;
        };
        let (value, ring) = (row.value, row.ring);
        let shown = group_code(&code.code);
        let spans = self.mono_spans(ui, &shown);
        ui.update(value, |l| l.set_text(shown.clone()) | l.set_spans(&spans));
        self.detail.code = code.code;
        let left = (code.valid_until - rot_core::fmt::now()).max(0);
        let remaining = Duration::from_secs(u64::try_from(left).unwrap_or(0));
        if let Some(ring) = ring {
            ui.update(ring, |r| {
                r.set_period(Duration::from_secs(u64::from(code.period)))
                    | r.set_deadline(Instant::now() + remaining)
                    | r.set_tone(if left <= WARN_SECONDS {
                        Tone::Warning
                    } else {
                        Tone::Accent
                    })
            });
        }
        self.detail.totp_token += 1;
        let token = self.detail.totp_token;
        if let Some(w) = &self.waker {
            if left > WARN_SECONDS {
                w.send_after(
                    remaining.saturating_sub(Duration::from_secs(WARN_SECONDS.unsigned_abs())),
                    Local::TotpWarn(token),
                );
            }
            w.send_after(remaining, Local::TotpDue(token));
        }
    }

    pub(crate) fn detail_totp_warn(&mut self, ui: &mut Ui, token: u64) {
        if token != self.detail.totp_token {
            return;
        }
        if let Some(ring) = self
            .detail
            .fields
            .iter()
            .find(|f| f.kind == Kind::Totp)
            .and_then(|f| f.ring)
        {
            ui.update(ring, |r| r.set_tone(Tone::Warning));
        }
    }

    pub(crate) fn detail_totp_due(&mut self, ui: &mut Ui, token: u64) {
        if token != self.detail.totp_token || self.vault.phase != Phase::Open {
            return;
        }
        if let Some(id) = self.current_id() {
            self.vault_send(ui, Req::Totp(id));
        }
    }

    pub(crate) fn detail_copy_password(&mut self, ui: &mut Ui) {
        match self.vault.selected {
            Some(id) if self.current_id() == Some(id) => self.vault_send(
                ui,
                Req::Reveal {
                    id,
                    field: PASSWORD.to_string(),
                    then: Then::Copy,
                },
            ),
            _ => self.say(ui, "Select an item first."),
        }
    }

    pub(crate) fn detail_copy_username(&mut self, ui: &mut Ui) {
        let name = self
            .detail
            .current
            .as_ref()
            .map(|d| d.summary.username.clone())
            .filter(|n| !n.is_empty());
        match name {
            Some(n) => self.copy_plain(ui, n, "the username"),
            None => self.say(ui, "This item has no username."),
        }
    }

    pub(crate) fn detail_copy_totp(&mut self, ui: &mut Ui) {
        if self.detail.code.is_empty() {
            self.say(ui, "This item has no one-time password.");
            return;
        }
        let code = zeroize::Zeroizing::new(self.detail.code.clone());
        self.copy_secret_text(ui, &code, "the one-time code");
    }

    pub(crate) fn detail_open_url(&mut self, ui: &mut Ui) {
        let url = self
            .detail
            .current
            .as_ref()
            .and_then(|d| d.summary.urls.first().cloned());
        match url {
            Some(u) => {
                if let Err(e) = rot_desktop::launch::open_uri(&open_target(&u)) {
                    self.problem(ui, format!("Cannot open the website: {e}"));
                }
            }
            None => self.say(ui, "This item has no website."),
        }
    }

    pub(crate) fn detail_toggle_password(&mut self, ui: &mut Ui) {
        let Some(i) = self.field_named(PASSWORD) else {
            return;
        };
        self.detail_toggle_row(ui, i);
    }

    fn detail_toggle_row(&mut self, ui: &mut Ui, i: usize) {
        let Some(row) = self.detail.fields.get(i) else {
            return;
        };
        if row.shown {
            self.detail_mask_all(ui);
            return;
        }
        let field = match &row.kind {
            Kind::Password => PASSWORD.to_string(),
            Kind::Hidden(n) => n.clone(),
            _ => return,
        };
        if let Some(id) = self.current_id() {
            self.vault_send(
                ui,
                Req::Reveal {
                    id,
                    field,
                    then: Then::Show,
                },
            );
        }
    }

    pub(crate) fn detail_toggle_favourite(&mut self, ui: &mut Ui) {
        let Some(d) = &self.detail.current else {
            self.say(ui, "Select an item first.");
            return;
        };
        let (id, on) = (d.summary.id, !d.summary.favourite);
        self.vault_send(ui, Req::apply(vec![Edit::Favourite { id, on }], Some(id)));
    }

    fn detail_row_click(&mut self, ui: &mut Ui, w: WidgetId) -> bool {
        let Some(i) = self.detail.fields.iter().position(|f| {
            f.copy.id() == w
                || f.reveal.is_some_and(|b| b.id() == w)
                || f.open.is_some_and(|b| b.id() == w)
        }) else {
            return false;
        };
        let Some(row) = self.detail.fields.get(i) else {
            return true;
        };
        if row.reveal.is_some_and(|b| b.id() == w) {
            self.detail_toggle_row(ui, i);
            return true;
        }
        let (kind, is_open) = (row.kind.clone(), row.open.is_some_and(|b| b.id() == w));
        let text = ui
            .get(row.value)
            .map(|l| l.text().to_string())
            .unwrap_or_default();
        let id = self.current_id();
        match kind {
            Kind::Password => self.detail_copy_password(ui),
            Kind::Hidden(name) => {
                if let Some(id) = id {
                    self.vault_send(
                        ui,
                        Req::Reveal {
                            id,
                            field: name,
                            then: Then::Copy,
                        },
                    );
                }
            }
            Kind::Totp => self.detail_copy_totp(ui),
            Kind::Url(url) if is_open => {
                if let Err(e) = rot_desktop::launch::open_uri(&open_target(&url)) {
                    self.problem(ui, format!("Cannot open the website: {e}"));
                }
            }
            Kind::Url(url) => self.copy_plain(ui, url, "the website"),
            Kind::Username => self.copy_plain(ui, text, "the username"),
            Kind::Notes => self.copy_plain(ui, text, "the notes"),
            Kind::Plain(name) => self.copy_plain(ui, text, &name),
        }
        true
    }

    pub(crate) fn detail_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        match e {
            Event::Clicked(w) if w == self.detail.fav.id() => {
                self.detail_toggle_favourite(ui);
                None
            }
            Event::Clicked(w) if w == self.detail.edit.id() => {
                self.editor_edit(ui);
                None
            }
            Event::Clicked(w) if self.detail.history.is_some_and(|b| b.id() == w) => {
                self.history_open(ui);
                None
            }
            Event::Clicked(w) if self.attachments_click(ui, w) => None,
            Event::Clicked(w) if self.detail_row_click(ui, w) => None,
            other => Some(other),
        }
    }
}
