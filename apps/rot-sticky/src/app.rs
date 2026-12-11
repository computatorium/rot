use std::time::Duration;

use rot_core::config::{LayerTexts, Loaded};
use rot_ui::standard::{Component, MenuSpec, problem_line, standard_menu_bar};
use rot_ui::{
    About, BUTTON_LEFT, BUTTON_RIGHT, DialogId, DialogResult, Event, FileDialog, Host, Id, Layer,
    Layout, List, ListRow, Menu, MenuBar, MenuItem, Message, Metrics, MultiApp, OutputEvent, Paper,
    Point, PointerEvent, SearchField, StatusBar, StatusReport, SurfaceId, TextArea, Tokens,
    ToolStrip, Ui, Waker, WidgetId, WindowSize, WindowSpec, about_dialog,
};

use crate::config::Config;
use crate::instance::{self, Request};
use crate::note::{self, TAG_GRIP, TAG_STRIP, View};
use crate::store::{Export, Note, NoteId, Place, Store};

const SAVE_DELAY: Duration = Duration::from_millis(400);

pub const ABOUT: About = rot_ui::about!("Sticky", "text-x-generic");

const APP_ID: &str = "org.rot.Sticky";

struct Flush;

struct Reopen;

struct Entry {
    note: Note,
    view: Option<View>,
    dirty: bool,
}

#[derive(Clone, Copy)]
enum Drag {
    Move {
        surface: SurfaceId,
        x: f32,
        y: f32,
    },
    Resize {
        surface: SurfaceId,
        x: f32,
        y: f32,
        w: u32,
        h: u32,
    },
}

struct ListWin {
    surface: SurfaceId,
    menu: Id<MenuBar>,
    search: Id<SearchField>,
    list: Id<List>,
    status: Id<StatusBar>,
    rows: Vec<NoteId>,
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
    list: Option<ListWin>,
    deleted: Vec<NoteId>,
    exports: Vec<Pending>,
    drag: Option<Drag>,
    raised: Option<NoteId>,
    waker: Option<Waker>,
    first: Request,
}

fn paper_command(c: &str) -> Option<Paper> {
    let name = c.strip_prefix("paper_")?;
    Paper::ALL.into_iter().find(|p| p.as_str() == name)
}

fn note_menu(note: &Note, bar: bool) -> Menu {
    let papers = Paper::ALL
        .into_iter()
        .map(|p| {
            MenuItem::new(p.label(), format!("paper_{}", p.as_str())).checkable(p == note.paper)
        })
        .collect();
    Menu::new(vec![
        MenuItem::new("New note", "new_note"),
        MenuItem::new("Show all notes", "notes_list"),
        MenuItem::separator(),
        MenuItem::submenu("Paper", Menu::new(papers)),
        MenuItem::new("Float on top", "float_note").checkable(note.float),
        MenuItem::new("Translucent", "translucent_note").checkable(note.translucent),
        MenuItem::new("Collapse", "collapse_note").checkable(note.collapsed),
        MenuItem::new("Formatting bar", "format_bar").checkable(bar),
        MenuItem::separator(),
        MenuItem::new("Export as text\u{2026}", "export_text"),
        MenuItem::new("Export as rich text\u{2026}", "export_rich"),
        MenuItem::separator(),
        MenuItem::new("Delete note", "delete_note"),
        MenuItem::new("Undo delete", "undo_delete"),
        MenuItem::separator(),
        MenuItem::new("Preferences", "preferences"),
        MenuItem::new("Quit", "quit"),
    ])
}

fn clamp_place(p: Place, size: Option<(i32, i32)>, strip: u32) -> Place {
    let Some((ow, oh)) = size else { return p };
    let w = i32::try_from(p.w).unwrap_or(i32::MAX).min(ow.max(1));
    let strip = i32::try_from(strip).unwrap_or_default();
    Place {
        x: p.x.clamp(0, (ow - w).max(0)),
        y: p.y.clamp(0, (oh - strip).max(0)),
        w: u32::try_from(w).unwrap_or(p.w),
        h: p.h,
    }
}

impl Sticky {
    pub fn new(
        loaded: Loaded<Config>,
        component: Component,
        tokens: &Tokens,
        first: Request,
    ) -> Sticky {
        let s = Sticky {
            cfg: loaded.value,
            component,
            tokens: tokens.clone(),
            store: None,
            entries: Vec::new(),
            list: None,
            deleted: Vec::new(),
            exports: Vec::new(),
            drag: None,
            raised: None,
            waker: None,
            first,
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
        let problems = self.component.bind(ui, &self.cfg.keys);
        if let Some(p) = problem_line(&problems) {
            self.report(host, p);
        }
    }

    fn open(&mut self, host: &mut Host<'_>, i: usize) {
        let m = self.metrics();
        let outputs = host.outputs().to_vec();
        let Some(entry) = self.entries.get(i) else {
            return;
        };
        if entry.view.is_some() {
            return;
        }
        let keyed = |o: &&rot_ui::OutputInfo| o.key().is_some();
        let Some(out) = outputs
            .iter()
            .filter(keyed)
            .find(|o| o.key().is_some_and(|k| entry.note.place_on(k).is_some()))
            .or_else(|| outputs.iter().find(keyed))
        else {
            return;
        };
        let key = out.key().unwrap_or_default().to_string();
        let place = clamp_place(
            entry
                .note
                .place_on(&key)
                .unwrap_or_else(|| note::default_place(&m, i)),
            out.logical_size,
            note::strip_px(&m),
        );
        let (ui, parts) = note::build(&self.tokens, &entry.note);
        let spec = note::window(&m, &entry.note, place);
        let surface = match host.open(spec, Some(out.id), ui) {
            Ok(s) => s,
            Err(e) => {
                self.report(host, format!("cannot open a note: {e:#}"));
                return;
            }
        };
        let view = parts.into_view(surface, key.clone(), place);
        if let Some(ui) = host.ui(surface) {
            note::style(ui, &view, entry.note.paper, entry.note.translucent);
            view.show_state(ui, &entry.note);
        }
        let fresh = entry.note.place_on(&key) != Some(place);
        if let Some(e) = self.entries.get_mut(i) {
            e.note.set_place(&key, place);
            e.view = Some(view);
        }
        if fresh {
            self.mark(i);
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

    fn flush(&mut self, host: &mut Host<'_>) {
        let Some(store) = &self.store else { return };
        let mut errors = Vec::new();
        for e in self.entries.iter_mut().filter(|e| e.dirty) {
            e.dirty = false;
            if let Err(err) = store.save(&e.note) {
                errors.push(err.to_string());
            }
        }
        for err in errors {
            self.report(host, err);
        }
    }

    fn new_note(&mut self, host: &mut Host<'_>) {
        let s = &self.cfg.sticky;
        let note = Note::new(s.paper, s.float, s.translucent);
        self.entries.push(Entry {
            note,
            view: None,
            dirty: false,
        });
        let i = self.entries.len() - 1;
        self.mark(i);
        self.open(host, i);
        self.flush(host);
        self.refill(host);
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
        if self.raised == Some(e.note.id) {
            self.raised = None;
        }
        let Some(store) = &self.store else { return };
        match store.trash(e.note.id) {
            Ok(()) => {
                self.deleted.push(e.note.id);
                self.say(host, "Note deleted.");
            }
            Err(err) => self.report(host, err.to_string()),
        }
        self.refill(host);
    }

    fn undo_delete(&mut self, host: &mut Host<'_>) {
        let Some(id) = self.deleted.pop() else {
            self.say(host, "Nothing to undo.");
            return;
        };
        let Some(store) = &self.store else { return };
        match store.restore(id) {
            Ok(note) => {
                self.entries.push(Entry {
                    note,
                    view: None,
                    dirty: false,
                });
                self.open(host, self.entries.len() - 1);
                self.refill(host);
            }
            Err(err) => self.report(host, err.to_string()),
        }
    }

    fn relayer(&self, host: &mut Host<'_>, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let Some(v) = &e.view else { return };
        let mut spec = note::layer(&self.metrics(), &e.note, v.place);
        if self.raised == Some(e.note.id) {
            spec.layer = Layer::Top;
        }
        host.set_layer(v.surface, spec);
    }

    fn restyle(&self, host: &mut Host<'_>, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let Some(v) = &e.view else { return };
        if let Some(ui) = host.ui(v.surface) {
            note::style(ui, v, e.note.paper, e.note.translucent);
            v.show_state(ui, &e.note);
        }
    }

    fn change(&mut self, host: &mut Host<'_>, i: usize, f: impl FnOnce(&mut Note)) {
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        f(&mut e.note);
        self.restyle(host, i);
        self.relayer(host, i);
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
                    MenuItem::new("New note", "new_note"),
                    MenuItem::new("Undo delete", "undo_delete"),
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
                    status,
                    rows: Vec::new(),
                });
                self.bind(host, surface);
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
            l.rows.push(e.note.id);
        }
        ui.update(l.list, |w| w.set_rows(rows));
    }

    fn raise(&mut self, host: &mut Host<'_>, id: NoteId) {
        let before = self.raised.replace(id);
        if let Some(prev) = before.and_then(|p| self.index_by_id(p)) {
            self.raised = None;
            self.relayer(host, prev);
            self.raised = Some(id);
        }
        let Some(i) = self.index_by_id(id) else {
            return;
        };
        if self.entries.get(i).is_some_and(|e| e.note.collapsed) {
            self.change(host, i, |n| n.collapsed = false);
        }
        self.relayer(host, i);
    }

    fn lower(&mut self, host: &mut Host<'_>) {
        if let Some(i) = self.raised.take().and_then(|id| self.index_by_id(id)) {
            self.relayer(host, i);
        }
    }

    fn request(&mut self, host: &mut Host<'_>, r: Request, remote: bool) {
        match r {
            Request::New => self.new_note(host),
            Request::List => self.open_list(host),
            Request::Show if self.entries.is_empty() => self.new_note(host),
            Request::Show if remote => self.open_list(host),
            Request::Show => {}
        }
    }

    fn command(&mut self, host: &mut Host<'_>, surface: SurfaceId, c: &str) {
        let at = self.index_of(surface);
        if let Some(p) = paper_command(c) {
            if let Some(i) = at {
                self.change(host, i, |n| n.paper = p);
            }
            return;
        }
        match (c, at) {
            ("new_note", _) => self.new_note(host),
            ("notes_list", _) => self.open_list(host),
            ("undo_delete", _) => self.undo_delete(host),
            ("quit", _) => {
                self.flush(host);
                host.quit();
            }
            ("close", None) => {
                if let Some(l) = self.list.take() {
                    host.close(l.surface);
                    self.lower(host);
                }
            }
            ("delete_note", Some(i)) => self.delete(host, i),
            ("collapse_note" | "close", Some(i)) => {
                self.change(host, i, |n| n.collapsed = !n.collapsed)
            }
            ("float_note", Some(i)) => self.change(host, i, |n| n.float = !n.float),
            ("translucent_note", Some(i)) => {
                self.change(host, i, |n| n.translucent = !n.translucent);
            }
            ("format_bar", Some(i)) => {
                if let Some(v) = self.entries.get_mut(i).and_then(|e| e.view.as_mut())
                    && let Some(ui) = host.ui(v.surface)
                {
                    let shown = !v.bar_shown;
                    v.set_bar(ui, shown);
                }
            }
            ("export_text", Some(i)) => self.export(host, i, Export::Text),
            ("export_rich", Some(i)) => self.export(host, i, Export::Rich),
            ("preferences", _) => {
                let err = host
                    .ui(surface)
                    .and_then(|ui| self.component.open_preferences(ui, None));
                if let Some(e) = err {
                    self.report(host, e);
                }
            }
            ("about", _) => {
                if let Some(ui) = host.ui(surface) {
                    ui.open_dialog(about_dialog(&ABOUT));
                }
            }
            ("help", _) => {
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
        match (tag, ev, self.drag) {
            (TAG_STRIP, PointerEvent::Press { button, count, .. }, _)
                if button == BUTTON_LEFT && count >= 2 =>
            {
                self.drag = None;
                self.change(host, i, |n| n.collapsed = !n.collapsed);
            }
            (TAG_STRIP, PointerEvent::Press { button, x, y, .. }, _) if button == BUTTON_LEFT => {
                self.drag = Some(Drag::Move { surface, x, y });
            }
            (TAG_STRIP, PointerEvent::Press { button, x, y, .. }, _) if button == BUTTON_RIGHT => {
                let Some(e) = self.entries.get(i) else { return };
                let bar = e.view.as_ref().is_some_and(|v| v.bar_shown);
                let menu = note_menu(&e.note, bar);
                if let Some(ui) = host.ui(surface) {
                    ui.open_menu_at(Point { x, y }, menu, false);
                }
            }
            (TAG_GRIP, PointerEvent::Press { button, x, y, .. }, _) if button == BUTTON_LEFT => {
                if let Some(v) = self.entries.get(i).and_then(|e| e.view.as_ref()) {
                    self.drag = Some(Drag::Resize {
                        surface,
                        x,
                        y,
                        w: v.place.w,
                        h: v.place.h,
                    });
                }
            }
            (_, PointerEvent::Move { x, y }, Some(d)) => self.dragged(host, i, d, x, y),
            (_, PointerEvent::Release { .. }, Some(_)) => {
                self.drag = None;
                self.mark(i);
            }
            _ => {}
        }
    }

    fn dragged(&mut self, host: &mut Host<'_>, i: usize, d: Drag, x: f32, y: f32) {
        let m = self.metrics();
        let (min_w, min_h) = note::min_size(&m);
        let size = self
            .entries
            .get(i)
            .and_then(|e| e.view.as_ref())
            .and_then(|v| {
                let out = host.output_of(v.surface)?;
                host.output(out)?.logical_size
            });
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        let Some(v) = e.view.as_mut() else { return };
        let mut p = v.place;
        match d {
            Drag::Move {
                surface,
                x: x0,
                y: y0,
            } if surface == v.surface => {
                p.x += rot_base::px(x - x0, 1.0);
                p.y += rot_base::px(y - y0, 1.0);
            }
            Drag::Resize {
                surface,
                x: x0,
                y: y0,
                w,
                h,
            } if surface == v.surface => {
                let grow = |base: u32, by: f32, min: u32| {
                    let v = i64::from(base) + i64::from(rot_base::px(by, 1.0));
                    u32::try_from(v.max(i64::from(min))).unwrap_or(min)
                };
                p.w = grow(w, x - x0, min_w);
                p.h = grow(h, y - y0, min_h);
            }
            _ => return,
        }
        let p = clamp_place(p, size, note::strip_px(&m));
        if p == v.place {
            return;
        }
        v.place = p;
        let key = v.output.clone();
        e.note.set_place(&key, p);
        self.relayer(host, i);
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
        v.show_state(ui, &en.note);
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
                if let Some(id) = l.rows.get(row).copied() {
                    self.raise(host, id);
                }
                true
            }
            _ => false,
        }
    }
}

impl MultiApp for Sticky {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        if let Err(e) = instance::serve(waker.clone()) {
            self.report_quiet(&format!("{e:#}"));
        }
        self.waker = Some(waker);
        match Store::open() {
            Ok(store) => {
                for err in store.empty_trash() {
                    self.report_quiet(&err.to_string());
                }
                let (notes, errors) = store.load_all();
                for err in errors {
                    self.report_quiet(&err.to_string());
                }
                self.entries = notes
                    .into_iter()
                    .map(|note| Entry {
                        note,
                        view: None,
                        dirty: false,
                    })
                    .collect();
                self.store = Some(store);
            }
            Err(e) => self.report_quiet(&e.to_string()),
        }
        self.open_all(host);
        self.request(host, self.first, false);
    }

    fn output(&mut self, host: &mut Host<'_>, ev: OutputEvent) {
        if let OutputEvent::Added(_) | OutputEvent::Removed(_) = ev {
            self.open_all(host);
        }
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
            Event::DialogClosed(id, r) => {
                self.exported(host, surface, id, &r);
            }
            _ => {}
        }
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        let msg = match msg.downcast::<Request>() {
            Ok(r) => return self.request(host, *r, true),
            Err(m) => m,
        };
        if msg.is::<Flush>() {
            self.flush(host);
        } else if msg.is::<Reopen>() {
            self.open_all(host);
        }
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        if self.list.as_ref().is_some_and(|l| l.surface == surface) {
            self.list = None;
            self.lower(host);
            return;
        }
        if let Some(e) = self.index_of(surface).and_then(|i| self.entries.get_mut(i)) {
            e.view = None;
            if let Some(w) = &self.waker {
                w.send(Reopen);
            }
        }
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        for i in 0..self.entries.len() {
            self.restyle(host, i);
            self.relayer(host, i);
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
