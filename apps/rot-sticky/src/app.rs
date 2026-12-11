use crate::cmd::Command;
use std::time::Duration;

use rot_core::config::{LayerTexts, Loaded};
use rot_sys::lock::Lock;
use rot_ui::standard::{Component, MenuSpec, problem_line, standard_menu_bar};
use rot_ui::{
    About, BUTTON_LEFT, BUTTON_RIGHT, DialogId, DialogResult, Event, FileDialog, Host, Id, Label,
    Layout, List, ListRow, MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, Message, MessageDialog,
    Metrics, MultiApp, Paper, Point, PointerEvent, SearchField, Space, StatusBar, StatusReport,
    SurfaceId, TextArea, TextRole, Tokens, ToolStrip, Ui, Waker, WidgetId, WindowSize, WindowSpec,
    about_dialog,
};

use crate::config::Config;
use crate::instance::{self, Request};
use crate::note::{self, TAG_GRIP, TAG_STRIP, View};
use crate::store::{Deleted, Export, Note, NoteId, Store, Unreadable};

const SAVE_DELAY: Duration = Duration::from_millis(400);

const SAFE_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

pub const ABOUT: About = rot_ui::about!("Sticky", "org.rot.Sticky");

const APP_ID: &str = "org.rot.Sticky";

struct Flush;

struct Terminate;

struct LinkFailed(String);

enum Tag {
    Link(String),
}

struct Entry {
    note: Note,
    view: Option<View>,
    dirty: bool,
}

#[derive(Clone, Copy)]
enum Row {
    Note(NoteId),
    Unreadable(usize),
}

struct ListWin {
    surface: SurfaceId,
    menu: Id<MenuBar>,
    search: Id<SearchField>,
    list: Id<List>,
    trash_title: Id<Label>,
    trash: Id<List>,
    status: Id<StatusBar>,
    rows: Vec<Row>,
}

impl StatusReport for ListWin {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

struct Pending {
    dialog: DialogId,
    surface: SurfaceId,
    note: NoteId,
    kind: Export,
}

pub struct Sticky {
    cfg: Config,
    component: Component,
    tokens: Tokens,
    store: Option<Store>,
    entries: Vec<Entry>,
    unreadable: Vec<Unreadable>,
    deleted: Vec<Deleted>,
    undo: Vec<NoteId>,
    list: Option<ListWin>,
    exports: Vec<Pending>,
    waker: Option<Waker>,
    first: Request,
    owner: Lock,
}

fn note_menu(note: &Note, bar: bool) -> Menu {
    let papers = Paper::ALL
        .into_iter()
        .map(|p| {
            MenuItem::new(p.label(), format!("paper_{}", p.as_str())).checkable(p == note.paper)
        })
        .collect();
    Menu::new(vec![
        MenuItem::new("New note", Command::NewNote),
        MenuItem::new("Show all notes", Command::NotesList),
        MenuItem::separator(),
        MenuItem::submenu("Paper", Menu::new(papers)),
        MenuItem::new("Translucent", Command::TranslucentNote).checkable(note.translucent),
        MenuItem::new("Formatting bar", Command::FormatBar).checkable(bar),
        MenuItem::separator(),
        MenuItem::new("Export as text\u{2026}", Command::ExportText),
        MenuItem::new("Export as rich text\u{2026}", Command::ExportRich),
        MenuItem::separator(),
        MenuItem::new("Delete note", Command::DeleteNote),
        MenuItem::new("Undo delete", Command::UndoDelete),
        MenuItem::separator(),
        MenuItem::new("Preferences", Command::Preferences),
        MenuItem::new("Quit", Command::Quit),
    ])
}

fn scheme(url: &str) -> String {
    url.split_once(':')
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default()
}

impl Sticky {
    pub fn new(
        loaded: Loaded<Config>,
        component: Component,
        tokens: &Tokens,
        first: Request,
        owner: Lock,
    ) -> Sticky {
        let s = Sticky {
            cfg: loaded.value,
            component,
            tokens: tokens.clone(),
            store: None,
            entries: Vec::new(),
            unreadable: Vec::new(),
            deleted: Vec::new(),
            undo: Vec::new(),
            list: None,
            exports: Vec::new(),
            waker: None,
            first,
            owner,
        };
        if let Some(p) = problem_line(&loaded.problems) {
            s.report_quiet(&p);
        }
        s
    }

    fn report_quiet(&self, msg: &str) {
        eprintln!("rot-sticky: {msg}");
    }

    fn report(&self, host: &mut Host<'_>, msg: impl Into<String>) {
        let msg = msg.into();
        match &self.list {
            Some(l) => {
                if let Some(ui) = host.ui(l.surface) {
                    l.problem(ui, msg);
                }
            }
            None => self.report_quiet(&msg),
        }
    }

    fn say(&self, host: &mut Host<'_>, msg: &str) {
        if let Some(l) = &self.list
            && let Some(ui) = host.ui(l.surface)
        {
            l.say(ui, msg);
        }
    }

    fn metrics(&self) -> Metrics {
        Metrics::from_tokens(&self.tokens)
    }

    fn index_of(&self, s: SurfaceId) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.view.as_ref().is_some_and(|v| v.surface == s))
    }

    fn index_by_id(&self, id: NoteId) -> Option<usize> {
        self.entries.iter().position(|e| e.note.id == id)
    }

    fn bind(&self, host: &mut Host<'_>, surface: SurfaceId) {
        let Some(ui) = host.ui(surface) else { return };
        let mut problems = self
            .component
            .unhandled(&rot_ui::standard::Commands::of::<Command>().and::<rot_ui::FormatCommand>());
        problems.extend(self.component.bind(ui, &self.cfg.keys));
        if let Some(p) = problem_line(&problems) {
            self.report(host, p);
        }
    }

    fn open(&mut self, host: &mut Host<'_>, i: usize) {
        let m = self.metrics();
        let Some(entry) = self.entries.get(i) else {
            return;
        };
        if entry.view.is_some() {
            return;
        }
        let (ui, parts) = note::build(&self.tokens, &entry.note);
        let spec = note::window(&m, &entry.note, APP_ID);
        let surface = match host.open(spec, None, ui) {
            Ok(s) => s,
            Err(e) => {
                self.report(host, format!("cannot open a note: {e:#}"));
                return;
            }
        };
        let view = parts.into_view(surface);
        if let Some(ui) = host.ui(surface) {
            note::style(ui, &view, entry.note.paper, entry.note.translucent);
        }
        if let Some(e) = self.entries.get_mut(i) {
            e.view = Some(view);
        }
        self.bind(host, surface);
    }

    fn open_all(&mut self, host: &mut Host<'_>) {
        for i in 0..self.entries.len() {
            self.open(host, i);
        }
    }

    fn mark(&mut self, i: usize) {
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        if !e.dirty {
            e.dirty = true;
            if let Some(w) = &self.waker {
                w.send_after(SAVE_DELAY, Flush);
            }
        }
    }

    fn save_dirty(&mut self) -> Vec<String> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        let mut errors = Vec::new();
        for e in self.entries.iter_mut().filter(|e| e.dirty) {
            e.dirty = false;
            if let Err(err) = store.save(&e.note) {
                errors.push(err.to_string());
            }
        }
        errors
    }

    fn flush(&mut self, host: &mut Host<'_>) {
        for err in self.save_dirty() {
            self.report(host, err);
        }
    }

    fn adopt(&mut self, host: &mut Host<'_>, note: Note) {
        self.entries.push(Entry {
            note,
            view: None,
            dirty: false,
        });
        self.open(host, self.entries.len().saturating_sub(1));
    }

    fn new_note(&mut self, host: &mut Host<'_>) {
        let id = self
            .store
            .as_ref()
            .map_or_else(NoteId::fresh, Store::fresh_id);
        let s = &self.cfg.sticky;
        self.adopt(host, Note::new(id, s.paper, s.translucent));
        self.mark(self.entries.len().saturating_sub(1));
        self.flush(host);
        self.refill(host);
    }

    fn reload_deleted(&mut self, host: &mut Host<'_>) {
        let Some(store) = &self.store else { return };
        match store.deleted() {
            Ok(d) => self.deleted = d,
            Err(e) => self.report(host, e.to_string()),
        }
    }

    fn delete(&mut self, host: &mut Host<'_>, i: usize) {
        self.flush(host);
        if i >= self.entries.len() {
            return;
        }
        let e = self.entries.remove(i);
        if let Some(v) = &e.view {
            host.close(v.surface);
        }
        let Some(store) = &self.store else { return };
        match store.trash(e.note.id) {
            Ok(()) => {
                self.undo.push(e.note.id);
                self.say(host, "Note moved to Recently deleted.");
            }
            Err(err) => self.report(host, err.to_string()),
        }
        self.reload_deleted(host);
        self.refill(host);
    }

    fn restore(&mut self, host: &mut Host<'_>, id: NoteId) {
        self.undo.retain(|u| *u != id);
        let Some(store) = &self.store else { return };
        match store.restore(id) {
            Ok(note) => self.adopt(host, note),
            Err(err) => self.report(host, err.to_string()),
        }
        self.reload_deleted(host);
        self.refill(host);
    }

    fn undo_delete(&mut self, host: &mut Host<'_>) {
        match self.undo.pop() {
            Some(id) => self.restore(host, id),
            None => self.say(host, "Nothing to undo."),
        }
    }

    fn recover(&mut self, host: &mut Host<'_>, k: usize) {
        let Some(store) = &self.store else { return };
        let Some(bad) = self.unreadable.get(k) else {
            return;
        };
        match store.recover(bad) {
            Ok(note) => {
                let name = bad.path.display().to_string();
                self.unreadable.remove(k);
                self.adopt(host, note);
                self.say(
                    host,
                    &format!("Recovered as a new note; the original is kept as {name}.unreadable."),
                );
            }
            Err(err) => self.report(host, err.to_string()),
        }
        self.refill(host);
    }

    fn restyle(&self, host: &mut Host<'_>, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let Some(v) = &e.view else { return };
        if let Some(ui) = host.ui(v.surface) {
            note::style(ui, v, e.note.paper, e.note.translucent);
        }
    }

    fn change(&mut self, host: &mut Host<'_>, i: usize, f: impl FnOnce(&mut Note)) {
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        f(&mut e.note);
        self.restyle(host, i);
        self.mark(i);
        self.refill(host);
    }

    fn export(&mut self, host: &mut Host<'_>, i: usize, kind: Export) {
        let Some(e) = self.entries.get(i) else { return };
        let Some(v) = &e.view else { return };
        let title = e.note.title();
        let stem = if title.is_empty() { "Note" } else { &title };
        let name: String = stem
            .chars()
            .map(|c| if c == '/' { '-' } else { c })
            .collect();
        let dialog = FileDialog::save(format!("{name}.{}", kind.extension()));
        let (surface, note) = (v.surface, e.note.id);
        if let Some(ui) = host.ui(surface) {
            let dialog = ui.open_file_dialog(dialog);
            self.exports.push(Pending {
                dialog,
                surface,
                note,
                kind,
            });
        }
    }

    fn exported(
        &mut self,
        host: &mut Host<'_>,
        surface: SurfaceId,
        id: DialogId,
        r: &DialogResult,
    ) -> bool {
        let Some(k) = self
            .exports
            .iter()
            .position(|p| p.dialog == id && p.surface == surface)
        else {
            return false;
        };
        let p = self.exports.swap_remove(k);
        let Some(path) = r.paths().into_iter().next() else {
            return true;
        };
        let Some(i) = self.index_by_id(p.note) else {
            return true;
        };
        if let Some(e) = self.entries.get(i)
            && let Err(err) = p.kind.write(&e.note, &path)
        {
            self.report(host, err.to_string());
        }
        true
    }

    fn link(&mut self, host: &mut Host<'_>, surface: SurfaceId, url: String) {
        if SAFE_SCHEMES.contains(&scheme(&url).as_str()) {
            self.launch(url);
            return;
        }
        let spec = MessageDialog::confirm(
            "Open link",
            "This link does not open a web page or an email. Open it anyway?",
            "Open",
        )
        .change(url.clone())
        .spec();
        if let Some(ui) = host.ui(surface) {
            ui.open_dialog_tagged(spec, Tag::Link(url));
        }
    }

    fn launch(&self, url: String) {
        let Some(w) = &self.waker else { return };
        let job = w.spawn_job("rot-sticky-open", move || {
            LinkFailed(
                rot_desktop::launch::open_uri(&url)
                    .err()
                    .map(|e| format!("{e:#}"))
                    .unwrap_or_default(),
            )
        });
        if let Err(e) = job {
            self.report_quiet(&format!("cannot open the link: {e}"));
        }
    }

    fn open_list(&mut self, host: &mut Host<'_>) {
        if self.list.is_some() {
            return;
        }
        let mut ui = Ui::new(&self.tokens);
        let root = ui.root();
        ui.set_layout(root, Layout::column());
        let menu = ui.add(
            root,
            standard_menu_bar(MenuSpec {
                file: vec![
                    MenuItem::new("New note", Command::NewNote),
                    MenuItem::new("Undo delete", Command::UndoDelete),
                ],
                close: Some("Close"),
                ..MenuSpec::default()
            }),
            Layout::default(),
        );
        let strip = ToolStrip::new(&mut ui, root);
        let search = strip.search(&mut ui, "Search notes");
        let list = ui.add(
            root,
            List::new(Vec::new()).activate_on_click(true),
            Layout::default().grow(1.0),
        );
        let trash_title = ui.add(
            root,
            Label::new("Recently deleted"),
            Layout::default().pad_xy(Space::Md, Space::Sm),
        );
        ui.set_look(
            trash_title,
            rot_ui::LookOverride {
                text: Some(TextRole::Caption),
                ..rot_ui::LookOverride::default()
            },
        );
        let trash = ui.add(
            root,
            List::new(Vec::new())
                .activate_on_click(true)
                .visible_rows(4),
            Layout::default(),
        );
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.set_focus(Some(search.into()));
        let spec = WindowSpec::sized(&ui, "Notes", APP_ID, WindowSize::Compact);
        match host.open(spec, None, ui) {
            Ok(surface) => {
                self.list = Some(ListWin {
                    surface,
                    menu,
                    search,
                    list,
                    trash_title,
                    trash,
                    status,
                    rows: Vec::new(),
                });
                self.bind(host, surface);
                self.reload_deleted(host);
                self.refill(host);
            }
            Err(e) => self.report_quiet(&format!("cannot open the notes list: {e:#}")),
        }
    }

    fn refill(&mut self, host: &mut Host<'_>) {
        let Some(l) = &mut self.list else { return };
        let Some(ui) = host.ui(l.surface) else { return };
        let query = ui
            .get(l.search)
            .map(|s| s.value().trim().to_lowercase())
            .unwrap_or_default();
        let mut rows = Vec::new();
        l.rows.clear();
        for e in &self.entries {
            if !query.is_empty() && !e.note.body.text.to_lowercase().contains(&query) {
                continue;
            }
            let title = e.note.title();
            let text = if title.is_empty() {
                "Empty note".to_string()
            } else {
                title
            };
            rows.push(ListRow::new(text).detail(e.note.paper.label()));
            l.rows.push(Row::Note(e.note.id));
        }
        for (k, bad) in self.unreadable.iter().enumerate() {
            let name = bad
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            rows.push(
                ListRow::new(format!("Unreadable note {name}"))
                    .icon("dialog-warning")
                    .caption(format!("{}. Open to recover its text.", bad.error)),
            );
            l.rows.push(Row::Unreadable(k));
        }
        ui.update(l.list, |w| w.set_rows(rows));
        let now = rot_core::fmt::now();
        let trash: Vec<ListRow> = self
            .deleted
            .iter()
            .map(|d| {
                let title = if d.title.is_empty() {
                    "Empty note"
                } else {
                    &d.title
                };
                ListRow::new(title).detail(rot_core::fmt::ago(d.when, now))
            })
            .collect();
        let none = trash.is_empty();
        ui.set_hidden(l.trash_title, none);
        ui.set_hidden(l.trash, none);
        ui.update(l.trash, |w| w.set_rows(trash));
    }

    fn raise(&mut self, host: &mut Host<'_>, id: NoteId) {
        let Some(i) = self.index_by_id(id) else {
            return;
        };
        if let Some(v) = self.entries.get_mut(i).and_then(|e| e.view.take()) {
            host.close(v.surface);
        }
        self.open(host, i);
    }

    fn request(&mut self, host: &mut Host<'_>, r: Request, remote: bool) {
        match r {
            Request::New => self.new_note(host),
            Request::List => self.open_list(host),
            Request::Show if self.entries.is_empty() => self.new_note(host),
            Request::Show if remote => self.open_list(host),
            Request::Show | Request::Login => {}
        }
    }

    fn quit(&mut self, host: &mut Host<'_>) {
        self.flush(host);
        host.quit();
    }

    fn command(&mut self, host: &mut Host<'_>, surface: SurfaceId, c: &str) {
        let Some(cmd) = Command::parse(c) else {
            return;
        };
        let at = self.index_of(surface);
        if let Some(p) = cmd.paper() {
            if let Some(i) = at {
                self.change(host, i, |n| n.paper = p);
            }
            return;
        }
        match (cmd, at) {
            (Command::NewNote, _) => self.new_note(host),
            (Command::NotesList, _) => self.open_list(host),
            (Command::UndoDelete, _) => self.undo_delete(host),
            (Command::Quit, _) => self.quit(host),
            (Command::Close, None) => {
                if let Some(l) = self.list.take() {
                    host.close(l.surface);
                }
            }
            (Command::Close, Some(i)) => {
                self.flush(host);
                if let Some(v) = self.entries.get_mut(i).and_then(|e| e.view.take()) {
                    host.close(v.surface);
                }
            }
            (Command::DeleteNote, Some(i)) => self.delete(host, i),
            (Command::TranslucentNote, Some(i)) => {
                self.change(host, i, |n| n.translucent = !n.translucent);
            }
            (Command::FormatBar, Some(i)) => {
                if let Some(v) = self.entries.get_mut(i).and_then(|e| e.view.as_mut())
                    && let Some(ui) = host.ui(v.surface)
                {
                    let shown = !v.bar_shown;
                    v.set_bar(ui, shown);
                }
            }
            (Command::ExportText, Some(i)) => self.export(host, i, Export::Text),
            (Command::ExportRich, Some(i)) => self.export(host, i, Export::Rich),
            (Command::Preferences, _) => {
                let err = host
                    .ui(surface)
                    .and_then(|ui| self.component.open_preferences(ui, None));
                if let Some(e) = err {
                    self.report(host, e);
                }
            }
            (Command::About, _) => {
                if let Some(ui) = host.ui(surface) {
                    ui.open_dialog(about_dialog(&ABOUT));
                }
            }
            (Command::Help, _) => {
                if let Some(l) = &self.list
                    && l.surface == surface
                    && let Some(ui) = host.ui(surface)
                {
                    self.component.handle_help(ui, l.menu, &ABOUT, c);
                }
            }
            _ => {}
        }
    }

    fn pointer(&mut self, host: &mut Host<'_>, surface: SurfaceId, tag: u64, ev: PointerEvent) {
        let Some(i) = self.index_of(surface) else {
            return;
        };
        let PointerEvent::Press { button, x, y, .. } = ev else {
            return;
        };
        match (tag, button) {
            (TAG_STRIP, BUTTON_LEFT) => host.begin_move(surface),
            (TAG_GRIP, BUTTON_LEFT) => host.begin_resize(surface),
            (TAG_STRIP, BUTTON_RIGHT) => {
                let Some(e) = self.entries.get(i) else { return };
                let bar = e.view.as_ref().is_some_and(|v| v.bar_shown);
                let menu = note_menu(&e.note, bar);
                if let Some(ui) = host.ui(surface) {
                    ui.open_menu_at(Point { x, y }, menu, false);
                }
            }
            _ => {}
        }
    }

    fn note_event(&mut self, host: &mut Host<'_>, surface: SurfaceId, i: usize, e: &Event) -> bool {
        let Some(v) = self.entries.get(i).and_then(|en| en.view.as_ref()) else {
            return false;
        };
        let (text, bar) = (v.text, v.bar);
        let Some(ui) = host.ui(surface) else {
            return false;
        };
        let link = ui.get(text).and_then(|t: &TextArea| t.link_at(t.caret()));
        if let Some(f) = bar.event(ui, e, link.as_deref()) {
            ui.update(text, |t| t.format(f));
            ui.set_focus(Some(text.into()));
            self.body_changed(host, surface, i);
            return true;
        }
        match e {
            Event::Changed(w) if v.owns(*w) => {
                self.body_changed(host, surface, i);
                true
            }
            Event::SelectionChanged(w, _) if v.owns(*w) => {
                v.sync_bar(ui);
                true
            }
            Event::LinkActivated(w, url) if v.owns(*w) => {
                self.link(host, surface, url.clone());
                true
            }
            _ => false,
        }
    }

    fn body_changed(&mut self, host: &mut Host<'_>, surface: SurfaceId, i: usize) {
        let Some(ui) = host.ui(surface) else { return };
        let Some(en) = self.entries.get_mut(i) else {
            return;
        };
        let Some(v) = &en.view else { return };
        v.sync_bar(ui);
        let Some(body) = ui.get(v.text).map(TextArea::rich_text) else {
            return;
        };
        if body == en.note.body {
            return;
        }
        en.note.body = body;
        self.mark(i);
        self.refill(host);
    }

    fn list_event(&mut self, host: &mut Host<'_>, e: &Event) -> bool {
        let Some(l) = &self.list else { return false };
        match *e {
            Event::Changed(w) if w == WidgetId::from(l.search) => {
                self.refill(host);
                true
            }
            Event::Activated(w, row) if w == WidgetId::from(l.list) => {
                match l.rows.get(row).copied() {
                    Some(Row::Note(id)) => self.raise(host, id),
                    Some(Row::Unreadable(k)) => self.recover(host, k),
                    None => {}
                }
                true
            }
            Event::Activated(w, row) if w == WidgetId::from(l.trash) => {
                if let Some(id) = self.deleted.get(row).map(|d| d.id) {
                    self.restore(host, id);
                }
                true
            }
            _ => false,
        }
    }

    fn dialog_closed(
        &mut self,
        host: &mut Host<'_>,
        surface: SurfaceId,
        id: DialogId,
        r: &DialogResult,
    ) {
        if self.exported(host, surface, id, r) {
            return;
        }
        let tag = host
            .ui(surface)
            .and_then(|ui| ui.take_dialog_tag::<Tag>(id));
        if let Some(Tag::Link(url)) = tag
            && r.is(MESSAGE_CONFIRM)
        {
            self.launch(url);
        }
    }
}

impl MultiApp for Sticky {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        if let Err(e) = instance::serve(&self.owner, waker.clone()) {
            self.report_quiet(&format!("{e:#}"));
            host.quit();
            return;
        }
        let w = waker.clone();
        if let Err(e) = rot_sys::signal::on_terminate(move || {
            w.send(Terminate);
        }) {
            self.report_quiet(&format!("cannot watch for shutdown: {e}"));
        }
        self.waker = Some(waker);
        match Store::open() {
            Ok(store) => {
                for err in store.expire() {
                    self.report_quiet(&err.to_string());
                }
                match store.load_all() {
                    Ok(loaded) => {
                        self.entries = loaded
                            .notes
                            .into_iter()
                            .map(|note| Entry {
                                note,
                                view: None,
                                dirty: false,
                            })
                            .collect();
                        self.unreadable = loaded.unreadable;
                    }
                    Err(e) => self.report_quiet(&e.to_string()),
                }
                self.store = Some(store);
            }
            Err(e) => self.report_quiet(&e.to_string()),
        }
        self.open_all(host);
        if !self.unreadable.is_empty() {
            self.open_list(host);
            let n = rot_core::fmt::count(self.unreadable.len(), "note", "notes");
            self.report(
                host,
                format!("{n} could not be read and are listed here; the files are left untouched."),
            );
        }
        self.request(host, self.first, false);
    }

    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        if let Some(i) = self.index_of(surface)
            && self.note_event(host, surface, i, &e)
        {
            return;
        }
        if self.list.as_ref().is_some_and(|l| l.surface == surface) && self.list_event(host, &e) {
            return;
        }
        match e {
            Event::Command(c) => self.command(host, surface, &c),
            Event::Pointer(_, tag, ev) => self.pointer(host, surface, tag, ev),
            Event::DialogClosed(id, r) => self.dialog_closed(host, surface, id, &r),
            _ => {}
        }
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        let msg = match msg.downcast::<Request>() {
            Ok(r) => return self.request(host, *r, true),
            Err(m) => m,
        };
        let msg = match msg.downcast::<LinkFailed>() {
            Ok(f) if f.0.is_empty() => return,
            Ok(f) => return self.report(host, f.0),
            Err(m) => m,
        };
        if msg.is::<Flush>() {
            self.flush(host);
        } else if msg.is::<Terminate>() {
            self.quit(host);
        }
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        if self.list.as_ref().is_some_and(|l| l.surface == surface) {
            self.list = None;
            return;
        }
        if let Some(e) = self.index_of(surface).and_then(|i| self.entries.get_mut(i)) {
            e.view = None;
        }
        self.flush(host);
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        for i in 0..self.entries.len() {
            self.restyle(host, i);
        }
    }

    fn config_changed(&mut self, host: &mut Host<'_>, texts: LayerTexts) {
        if !self.component.owns(&texts) {
            return;
        }
        let loaded = self.component.reload::<Config>(&texts);
        self.cfg = loaded.value;
        if let Some(p) = problem_line(&loaded.problems) {
            self.report(host, p);
        }
        let surfaces: Vec<SurfaceId> = self
            .entries
            .iter()
            .filter_map(|e| e.view.as_ref().map(|v| v.surface))
            .chain(self.list.as_ref().map(|l| l.surface))
            .collect();
        for s in surfaces {
            self.bind(host, s);
        }
    }
}

impl Drop for Sticky {
    fn drop(&mut self) {
        for err in self.save_dirty() {
            self.report_quiet(&err);
        }
    }
}
