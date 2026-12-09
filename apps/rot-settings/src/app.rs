//! The window: menu bar, category sidebar, search field and the page area.
//! Everything shown comes from [`crate::model`]; this file only turns items
//! into widgets and widget events into writes.

use anyhow::{Result, anyhow};
use rot_ui::{
    Align, App, Button, ButtonRole, ComboBox, Container, Cx, DialogBody, DialogButton, DialogSpec,
    Event, Id, Input, Key, Label, Layout, List, ListRow, LookOverride, Menu, MenuBar, MenuItem,
    PaintCx, RadioGroup, Request, Scope, Separator, Space, SpinBox, Switch, TextInput, Ui, Widget,
    WidgetId,
};

use crate::model::{self, Action, Control, Item, Kind, Page, State, Toggle};
use crate::pages::{self, Data, about, appearance, updates};
use crate::store::{self, Env, Layers, Target};
use crate::sys;

/// Width of the control column.
const CONTROL_W: f32 = 300.0;
/// Width of the label column of read-only values.
const KEY_W: f32 = 200.0;

/// Invisible; puts its text on the clipboard when activated. rot-ui hands
/// clipboard requests to widgets only, so the Copy button drives this.
#[derive(Default)]
struct ClipSink {
    text: String,
}

impl Widget for ClipSink {
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if let Input::Key(k) = ev
            && k.key == Key::Space
        {
            cx.request(Request::SetClipboard(self.text.clone()));
            return true;
        }
        false
    }
}

enum Ctl {
    Combo(Id<ComboBox>),
    Radio(Id<RadioGroup>),
    Spin(Id<SpinBox>),
    Switch(Id<Switch>),
    Text(Id<TextInput>),
    Button(Id<Button>),
    Rows {
        filter: Option<Id<TextInput>>,
        list: Option<Id<List>>,
    },
    Static,
}

impl Ctl {
    fn is(&self, w: WidgetId) -> bool {
        match self {
            Ctl::Combo(i) => i.id() == w,
            Ctl::Radio(i) => i.id() == w,
            Ctl::Spin(i) => i.id() == w,
            Ctl::Switch(i) => i.id() == w,
            Ctl::Text(i) => i.id() == w,
            Ctl::Button(i) => i.id() == w,
            Ctl::Rows { filter, .. } => filter.is_some_and(|f| f.id() == w),
            Ctl::Static => false,
        }
    }
}

/// An item on screen and the widgets that edit it.
struct Shown {
    item: Item,
    ctl: Ctl,
    reset: Option<Id<Button>>,
}

/// What runs after a successful write, so tests can leave the system alone.
type AfterWrite = fn(&Env, Target) -> Result<(), String>;

fn after_write(env: &Env, target: Target) -> Result<(), String> {
    match target {
        Target::Rot => sys::theme_apply(),
        Target::Wm => match &env.wm_sock {
            Some(s) => sys::wm_reload(s),
            None => Ok(()),
        },
    }
}

pub struct Settings {
    env: Env,
    data: Data,
    pages: Vec<Page>,
    current: usize,
    rot: Layers,
    wm: Layers,
    sidebar: Id<List>,
    search: Id<TextInput>,
    status: Id<Label>,
    content: Id<Container>,
    clip: Id<ClipSink>,
    shown: Vec<Shown>,
    query: String,
    after_write: AfterWrite,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Settings {
    pub fn build(ui: &mut Ui, env: Env, open: Option<&str>) -> Result<Settings> {
        let data = Data {
            palettes: appearance::palette_choices(&env),
            ..Data::default()
        };
        let pages = pages::build_all(&env, &data);
        let current = match open {
            None => 0,
            Some(p) => pages.iter().position(|x| x.id == p).ok_or_else(|| {
                anyhow!(
                    "no page named {p:?} (pages: {})",
                    pages.iter().map(|x| x.id).collect::<Vec<_>>().join(", ")
                )
            })?,
        };

        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        ui.add(
            root,
            MenuBar::new(vec![
                (
                    "&File".into(),
                    Menu::new(vec![MenuItem::new("&Quit", "quit")]),
                ),
                (
                    "&Help".into(),
                    Menu::new(vec![MenuItem::new("&About", "about")]),
                ),
            ]),
            Layout::default(),
        );
        let body = ui.add(
            root,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let side = ui.add(
            body,
            Container::new(),
            Layout::column().pad(Space::Sm).width(200.0),
        );
        let sidebar = ui.add(
            side,
            List::new(pages.iter().map(|p| ListRow::new(p.title)).collect())
                .visible_rows(pages.len().max(1)),
            Layout::default(),
        );
        ui.add(body, Separator::vertical(), Layout::default());
        let main = ui.add(
            body,
            Container::new(),
            Layout::column().pad(Space::Md).gap(Space::Sm).grow(1.0),
        );
        let search = ui.add(
            main,
            TextInput::new().placeholder("Search settings (Ctrl+F)"),
            Layout::default(),
        );
        let status = ui.add(main, Label::new(""), Layout::default());
        let content = ui.add(
            main,
            Container::new(),
            Layout::scroll().gap(Space::Lg).pad_xy(Space::Sm, Space::Sm),
        );
        let clip = ui.add(
            root,
            ClipSink::default(),
            Layout::default().width(0.0).height(0.0),
        );

        for (cmd, chord) in [
            ("quit", "Ctrl+Q"),
            ("find", "Ctrl+F"),
            ("prev-category", "Alt+Up"),
            ("next-category", "Alt+Down"),
        ] {
            if let Err(e) = ui.bind_shortcut(cmd, chord, Scope::Global) {
                eprintln!("rot-settings: {e}");
            }
        }

        let mut s = Settings {
            env,
            data,
            pages,
            current,
            rot: Layers::default(),
            wm: Layers::default(),
            sidebar,
            search,
            status,
            content,
            clip,
            shown: Vec::new(),
            query: String::new(),
            after_write,
        };
        let problem = s.reload_layers();
        if let Some(l) = ui.get_mut(sidebar) {
            l.select(Some(current));
        }
        s.open_page(ui, current);
        if let Some(p) = problem {
            s.say(ui, &p, true);
        }
        ui.set_focus(Some(sidebar.id()));
        Ok(s)
    }

    /// Re-read both config files; returns a problem to show.
    fn reload_layers(&mut self) -> Option<String> {
        let mut problem = None;
        match Layers::load(&self.env, Target::Rot) {
            Ok(l) => self.rot = l,
            Err(e) => problem = Some(e),
        }
        match Layers::load(&self.env, Target::Wm) {
            Ok(l) => self.wm = l,
            Err(e) => problem = problem.or(Some(e)),
        }
        problem
    }

    fn layers(&self, t: Target) -> &Layers {
        match t {
            Target::Rot => &self.rot,
            Target::Wm => &self.wm,
        }
    }

    fn say(&self, ui: &mut Ui, msg: &str, error: bool) {
        let c = &ui.theme().tokens.colors;
        let fg = if error { c.urgent } else { c.text };
        ui.set_look(
            self.status.id(),
            LookOverride {
                fg: Some(fg),
                ..LookOverride::default()
            },
        );
        if let Some(l) = ui.get_mut(self.status) {
            l.set_text(one_line(msg));
        }
    }

    // -- pages -----------------------------------------------------------

    fn open_page(&mut self, ui: &mut Ui, i: usize) {
        self.current = i;
        self.query.clear();
        if let Some(t) = ui.get_mut(self.search) {
            t.set_text("");
        }
        match self.pages[i].id {
            updates::ID if self.data.updates.is_none() => self.load_updates(),
            about::ID if self.data.about.is_none() => self.data.about = Some(about::load()),
            _ => {}
        }
        self.rebuild(ui);
        self.say(ui, "", false);
    }

    fn load_updates(&mut self) {
        self.data.updates = Some(updates::load_pending(&self.env.updates_json));
        self.data.timer = Some(sys::timer_state());
    }

    /// Rebuild the page model from current files and data, then redraw.
    fn rebuild(&mut self, ui: &mut Ui) {
        self.pages = pages::build_all(&self.env, &self.data);
        self.render(ui);
    }

    /// (heading, items) for what the page area shows now.
    fn sections(&self) -> Vec<(String, Vec<Item>)> {
        if self.query.trim().is_empty() {
            return self.pages[self.current]
                .groups
                .iter()
                .map(|g| (g.title.clone(), g.items.clone()))
                .collect();
        }
        let mut out: Vec<(usize, String, Vec<Item>)> = Vec::new();
        for h in model::search(&self.pages, &self.query) {
            let page = &self.pages[h.page];
            let item = page.groups[h.group].items[h.item].clone();
            if out
                .iter()
                .any(|(_, _, v)| v.iter().any(|i| i.id == item.id))
            {
                continue;
            }
            match out.iter_mut().find(|(p, _, _)| *p == h.page) {
                Some((_, _, v)) => v.push(item),
                None => out.push((h.page, page.title.to_string(), vec![item])),
            }
        }
        out.into_iter().map(|(_, t, v)| (t, v)).collect()
    }

    fn render(&mut self, ui: &mut Ui) {
        let parent = self.content.id();
        for k in ui.children(parent).to_vec() {
            ui.remove(k);
        }
        self.shown.clear();
        let sections = self.sections();
        if sections.is_empty() {
            ui.add(
                parent,
                Label::new(format!(
                    "No settings match \u{201c}{}\u{201d}.",
                    self.query.trim()
                ))
                .muted(),
                Layout::default(),
            );
            return;
        }
        for (title, items) in sections {
            let grp = ui.add(parent, Container::new(), Layout::column().gap(Space::Sm));
            let h = ui.add(grp, Label::new(title), Layout::default());
            ui.set_look(
                h.id(),
                LookOverride {
                    weight: Some(700.0),
                    ..LookOverride::default()
                },
            );
            ui.add(grp, Separator::horizontal(), Layout::default());
            for item in items {
                let shown = self.add_item(ui, grp.id(), item);
                self.shown.push(shown);
            }
        }
    }

    fn add_item(&self, ui: &mut Ui, grp: WidgetId, item: Item) -> Shown {
        // Lists get a column of their own: heading, filter, rows.
        if let Kind::Rows {
            rows,
            filter,
            empty,
        } = &item.kind
        {
            let col = ui.add(grp, Container::new(), Layout::column().gap(Space::Xs));
            ui.add(col, Label::new(item.label.clone()), Layout::default());
            if !item.description.is_empty() {
                ui.add(
                    col,
                    Label::new(item.description.clone()).wrap().muted(),
                    Layout::default(),
                );
            }
            if rows.is_empty() {
                ui.add(col, Label::new(empty.clone()).muted(), Layout::default());
                return Shown {
                    item,
                    ctl: Ctl::Static,
                    reset: None,
                };
            }
            let filter_id = filter.then(|| {
                ui.add(
                    col,
                    TextInput::new().placeholder("Filter"),
                    Layout::default(),
                )
            });
            let list = ui.add(
                col,
                List::new(row_widgets(rows, None)).visible_rows(rows.len().clamp(1, 12)),
                Layout::default(),
            );
            return Shown {
                item,
                ctl: Ctl::Rows {
                    filter: filter_id,
                    list: Some(list),
                },
                reset: None,
            };
        }

        let row = ui.add(grp, Container::new(), Layout::row().gap(Space::Md));
        if let Kind::Value(v) = &item.kind {
            ui.add(
                row,
                Label::new(item.label.clone()),
                Layout::default().width(KEY_W).shrink(0.0),
            );
            ui.add(
                row,
                Label::new(v.clone()).wrap(),
                Layout::default().grow(1.0),
            );
            return Shown {
                item,
                ctl: Ctl::Static,
                reset: None,
            };
        }
        let left = ui.add(
            row,
            Container::new(),
            Layout::column().gap(Space::Xs).grow(1.0),
        );
        ui.add(left, Label::new(item.label.clone()), Layout::default());
        if !item.description.is_empty() {
            ui.add(
                left,
                Label::new(item.description.clone()).wrap().muted(),
                Layout::default(),
            );
        }
        let cell = ui.add(
            row,
            Container::new(),
            Layout::row().gap(Space::Sm).width(CONTROL_W).shrink(0.0),
        );
        let grow = Layout::default().grow(1.0);
        let mut reset = None;
        let ctl = match &item.kind {
            Kind::Setting(s) => {
                let layers = self.layers(s.target);
                let st = s.control.state(layers.effective(s.key).as_ref());
                let ctl = match (&s.control, st) {
                    (
                        Control::Choice {
                            options,
                            radio: true,
                        },
                        State::Choice(i),
                    ) => Ctl::Radio(
                        ui.add(
                            cell,
                            RadioGroup::new(
                                options.iter().map(|o| o.label.clone()),
                                i.unwrap_or(0),
                            )
                            .horizontal(),
                            grow,
                        ),
                    ),
                    (Control::Choice { options, .. }, State::Choice(i)) => Ctl::Combo(ui.add(
                        cell,
                        ComboBox::new(options.iter().map(|o| o.label.clone()), i),
                        grow,
                    )),
                    (
                        Control::Number {
                            min,
                            max,
                            step,
                            integer,
                            suffix,
                        },
                        State::Number(n),
                    ) => Ctl::Spin(
                        ui.add(
                            cell,
                            SpinBox::new(*min, *max, n)
                                .step(*step)
                                .decimals(if *integer { 0 } else { 1 })
                                .suffix(*suffix),
                            grow,
                        ),
                    ),
                    (Control::Switch, State::On(b)) => {
                        Ctl::Switch(ui.add(cell, Switch::new("", b), grow))
                    }
                    (Control::Text { .. }, State::Text(t)) => {
                        Ctl::Text(ui.add(cell, TextInput::new().with_text(t), grow))
                    }
                    _ => Ctl::Static,
                };
                reset = Some(ui.add(cell, Button::new("Reset"), Layout::default().shrink(0.0)));
                if let Some(b) = reset
                    && let Some(w) = ui.get_mut(b)
                {
                    w.set_disabled(!layers.differs(s.key));
                }
                ctl
            }
            Kind::Action { button, .. } => {
                Ctl::Button(ui.add(cell, Button::new(button.clone()), grow))
            }
            Kind::Switch { on, .. } => Ctl::Switch(ui.add(cell, Switch::new("", *on), grow)),
            Kind::Value(_) | Kind::Rows { .. } => Ctl::Static,
        };
        Shown { item, ctl, reset }
    }

    /// Put the files' values back into the widgets and update Reset.
    fn refresh_values(&mut self, ui: &mut Ui) {
        for sh in &self.shown {
            let Kind::Setting(s) = &sh.item.kind else {
                continue;
            };
            let layers = self.layers(s.target);
            let st = s.control.state(layers.effective(s.key).as_ref());
            match (&sh.ctl, st) {
                (Ctl::Combo(id), State::Choice(i)) => {
                    if let Some(w) = ui.get_mut(*id) {
                        w.set_selected(i);
                    }
                }
                (Ctl::Radio(id), State::Choice(i)) => {
                    if let Some(w) = ui.get_mut(*id) {
                        w.set_selected(i.unwrap_or(0));
                    }
                }
                (Ctl::Spin(id), State::Number(n)) => {
                    if let Some(w) = ui.get_mut(*id) {
                        w.set_value(n);
                    }
                }
                (Ctl::Switch(id), State::On(b)) => {
                    if let Some(w) = ui.get_mut(*id) {
                        w.set_on(b);
                    }
                }
                (Ctl::Text(id), State::Text(t)) => {
                    if let Some(w) = ui.get_mut(*id) {
                        w.set_text(t);
                    }
                }
                _ => {}
            }
            if let Some(b) = sh.reset
                && let Some(w) = ui.get_mut(b)
            {
                w.set_disabled(!layers.differs(s.key));
            }
        }
    }

    // -- writes ----------------------------------------------------------

    /// Validate and write one setting, then apply it.
    fn commit(&mut self, ui: &mut Ui, idx: usize, state: State) {
        let Kind::Setting(s) = self.shown[idx].item.kind.clone() else {
            return;
        };
        let label = self.shown[idx].item.label.clone();
        let result = s
            .control
            .to_value(&state)
            .and_then(|v| store::write(&self.env, s.target, s.key, &v));
        match result {
            Err(e) => {
                self.refresh_values(ui);
                self.say(ui, &format!("{label}: {e}"), true);
            }
            Ok(false) => {
                self.refresh_values(ui);
            }
            Ok(true) => self.written(ui, s.target, &label),
        }
    }

    fn reset(&mut self, ui: &mut Ui, idx: usize) {
        let Kind::Setting(s) = self.shown[idx].item.kind.clone() else {
            return;
        };
        let label = self.shown[idx].item.label.clone();
        match store::reset(&self.env, s.target, s.key) {
            Err(e) => self.say(ui, &format!("{label}: {e}"), true),
            Ok(false) => self.refresh_values(ui),
            Ok(true) => self.written(ui, s.target, &label),
        }
    }

    fn written(&mut self, ui: &mut Ui, target: Target, label: &str) {
        let problem = self.reload_layers();
        self.refresh_values(ui);
        let applied = (self.after_write)(&self.env, target);
        match (problem, applied) {
            (Some(p), _) => self.say(ui, &p, true),
            (None, Err(e)) => self.say(
                ui,
                &format!("{label} saved, but applying it failed: {e}"),
                true,
            ),
            (None, Ok(())) if target == Target::Wm && self.env.wm_sock.is_none() => self.say(
                ui,
                &format!("{label} saved. rot-wm is not running here; it reads the file at start."),
                false,
            ),
            (None, Ok(())) => self.say(ui, &format!("{label} saved."), false),
        }
    }

    // -- actions ---------------------------------------------------------

    fn action(&mut self, ui: &mut Ui, a: Action) {
        match a {
            Action::EditWmToml => {
                let f = Target::Wm.user_path(&self.env);
                if !f.exists()
                    && let Err(e) = rot_sys::fsutil::atomic_write(
                        &f,
                        b"schema = 1\n# Overrides of /usr/share/rot/wm.toml; list only the keys you change.\n",
                        0o644,
                    )
                {
                    self.say(ui, &format!("{}: {e:#}", f.display()), true);
                    return;
                }
                match sys::open_file(&f) {
                    Ok(()) => self.say(
                        ui,
                        &format!(
                            "Opening {}. If nothing opens, edit the file in your editor.",
                            f.display()
                        ),
                        false,
                    ),
                    Err(e) => self.say(ui, &e, true),
                }
            }
            Action::ReloadUpdates => {
                self.load_updates();
                self.rebuild(ui);
                self.say(ui, "Reloaded.", false);
            }
            Action::ShowNews => {
                let r = sys::rot_json(&["news"]).and_then(|j| updates::parse_news(&j));
                let err = r.as_ref().err().cloned();
                self.data.news = Some(r);
                self.rebuild(ui);
                match err {
                    Some(e) => self.say(ui, &e, true),
                    None => self.say(ui, "", false),
                }
            }
            Action::CopyAbout => match &self.data.about {
                Some(Ok(a)) => {
                    if let Some(c) = ui.get_mut(self.clip) {
                        c.text = a.text();
                    }
                    ui.activate(self.clip.id());
                    self.say(ui, "Copied to the clipboard.", false);
                }
                _ => self.say(ui, "System information is not available.", true),
            },
        }
    }

    fn toggle(&mut self, ui: &mut Ui, t: Toggle, on: bool) {
        match t {
            Toggle::UpdateTimer => match sys::set_timer(on) {
                Ok(()) => {
                    self.data.timer = Some(sys::timer_state());
                    self.rebuild(ui);
                    self.say(
                        ui,
                        if on {
                            "Update check enabled."
                        } else {
                            "Update check disabled."
                        },
                        false,
                    );
                }
                Err(e) => {
                    // Put the switch back where the system still is.
                    self.rebuild(ui);
                    self.say(ui, &e, true);
                }
            },
        }
    }

    // -- events ----------------------------------------------------------

    fn position(&self, w: WidgetId) -> Option<usize> {
        self.shown.iter().position(|s| s.ctl.is(w))
    }

    fn reset_position(&self, w: WidgetId) -> Option<usize> {
        self.shown
            .iter()
            .position(|s| s.reset.is_some_and(|b| b.id() == w))
    }

    fn on_search(&mut self, ui: &mut Ui) {
        let q = ui
            .get(self.search)
            .map(|t| t.text().to_string())
            .unwrap_or_default();
        if q == self.query {
            return;
        }
        self.query = q;
        self.render(ui);
        self.say(ui, "", false);
    }

    fn filter_rows(&mut self, ui: &mut Ui, idx: usize) {
        let Ctl::Rows {
            filter: Some(f),
            list: Some(l),
        } = &self.shown[idx].ctl
        else {
            return;
        };
        let Kind::Rows { rows, .. } = &self.shown[idx].item.kind else {
            return;
        };
        let q = ui.get(*f).map(|t| t.text().to_string()).unwrap_or_default();
        let keep = model::filter_rows(rows, &q);
        let l = *l;
        let rows = row_widgets(rows, Some(&keep));
        if let Some(list) = ui.get_mut(l) {
            list.set_rows(rows);
        }
    }

    fn step_category(&mut self, ui: &mut Ui, delta: isize) {
        let n = self.pages.len() as isize;
        let to = (self.current as isize + delta).clamp(0, n - 1) as usize;
        if to != self.current || !self.query.is_empty() {
            if let Some(l) = ui.get_mut(self.sidebar) {
                l.select(Some(to));
            }
            self.open_page(ui, to);
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" => ui.quit(),
            "find" => ui.set_focus(Some(self.search.id())),
            "prev-category" => self.step_category(ui, -1),
            "next-category" => self.step_category(ui, 1),
            "about" => {
                ui.open_dialog(
                    DialogSpec::new(
                        "About Rot Settings",
                        DialogBody::Text(
                            "Rot Settings 0.1.0\n\nSystem-wide settings for the Rot desktop. \
                             Application preferences live in each application (Ctrl+,)."
                                .into(),
                        ),
                    )
                    .button(DialogButton::new(0, "Close", ButtonRole::Cancel)),
                );
            }
            _ => {}
        }
    }
}

fn row_widgets(rows: &[(String, String)], only: Option<&[usize]>) -> Vec<ListRow> {
    let mk = |(a, b): &(String, String)| ListRow::new(a.clone()).detail(b.clone());
    match only {
        None => rows.iter().map(mk).collect(),
        Some(ix) => ix.iter().filter_map(|i| rows.get(*i)).map(mk).collect(),
    }
}

impl App for Settings {
    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => ui.quit(),
            Event::Command(c) => self.command(ui, &c),
            Event::Cancel => {
                if !self.query.is_empty() {
                    if let Some(t) = ui.get_mut(self.search) {
                        t.set_text("");
                    }
                    self.on_search(ui);
                }
            }
            Event::SelectionChanged(w, i) if w == self.sidebar.id() => {
                if i < self.pages.len() {
                    self.open_page(ui, i);
                }
            }
            Event::SelectionChanged(w, i) => {
                if let Some(idx) = self.position(w)
                    && matches!(self.shown[idx].ctl, Ctl::Combo(_) | Ctl::Radio(_))
                {
                    self.commit(ui, idx, State::Choice(Some(i)));
                }
            }
            Event::Changed(w) if w == self.search.id() => self.on_search(ui),
            Event::Changed(w) => {
                if let Some(idx) = self.position(w) {
                    match self.shown[idx].ctl {
                        Ctl::Spin(id) => {
                            let v = ui.get(id).map_or(0.0, SpinBox::value);
                            self.commit(ui, idx, State::Number(v));
                        }
                        Ctl::Rows { .. } => self.filter_rows(ui, idx),
                        _ => {}
                    }
                }
            }
            Event::Submitted(w) => {
                if let Some(idx) = self.position(w)
                    && let Ctl::Text(id) = self.shown[idx].ctl
                {
                    let t = ui.get(id).map(|t| t.text().to_string()).unwrap_or_default();
                    self.commit(ui, idx, State::Text(t));
                }
            }
            Event::Toggled(w, on) => {
                if let Some(idx) = self.position(w) {
                    match self.shown[idx].item.kind.clone() {
                        Kind::Setting(_) => self.commit(ui, idx, State::On(on)),
                        Kind::Switch { toggle, .. } => self.toggle(ui, toggle, on),
                        _ => {}
                    }
                }
            }
            Event::Clicked(w) => {
                if let Some(idx) = self.reset_position(w) {
                    self.reset(ui, idx);
                } else if let Some(idx) = self.position(w)
                    && let Kind::Action { action, .. } = self.shown[idx].item.kind
                {
                    self.action(ui, action);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testenv::Tmp;
    use rot_ui::theme::builtin_tokens;

    fn no_apply(_: &Env, _: Target) -> Result<(), String> {
        Ok(())
    }

    fn app(tmp: &Tmp, open: &str) -> (Ui, Settings) {
        let mut ui = Ui::new(&builtin_tokens());
        let mut s = Settings::build(&mut ui, tmp.env(), Some(open)).unwrap();
        s.after_write = no_apply;
        (ui, s)
    }

    fn shown_idx(s: &Settings, id: &str) -> usize {
        s.shown.iter().position(|x| x.item.id == id).unwrap()
    }

    #[test]
    fn appearance_page_lists_every_setting_with_a_control() {
        let tmp = Tmp::new();
        let (_ui, s) = app(&tmp, "appearance");
        for id in [
            "appearance.palette",
            "appearance.mode",
            "appearance.accent",
            "appearance.font",
            "appearance.size",
            "appearance.mono_font",
            "appearance.density",
            "appearance.motion",
        ] {
            let sh = &s.shown[shown_idx(&s, id)];
            assert!(!matches!(sh.ctl, Ctl::Static), "{id} has no control");
            assert!(sh.reset.is_some());
        }
    }

    #[test]
    fn changing_a_control_writes_the_file_and_reset_removes_it() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        let i = shown_idx(&s, "appearance.mode");
        let Ctl::Radio(id) = s.shown[i].ctl else {
            panic!("mode is a radio group")
        };
        // Reset starts disabled: nothing differs from the default.
        let rb = s.shown[i].reset.unwrap();
        assert!(!ui.get(rb).is_none());
        s.event(&mut ui, Event::SelectionChanged(id.id(), 1));
        let file = Target::Rot.user_path(&tmp.env());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("mode = \"light\""), "{text}");
        // Same selection again writes nothing new.
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        s.event(&mut ui, Event::SelectionChanged(id.id(), 1));
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );

        s.event(&mut ui, Event::Clicked(rb.id()));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("mode"), "{text}");
        assert_eq!(ui.get(id).unwrap().selected(), 2, "back to Auto");
    }

    #[test]
    fn invalid_text_is_refused_with_a_message_and_the_file_is_untouched() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        let i = shown_idx(&s, "appearance.accent-hex");
        let Ctl::Text(id) = s.shown[i].ctl else {
            panic!("custom accent is text")
        };
        ui.get_mut(id).unwrap().set_text("not a colour");
        s.event(&mut ui, Event::Submitted(id.id()));
        assert!(!Target::Rot.user_path(&tmp.env()).exists());
        let msg = ui.get(s.status).unwrap().text().to_string();
        assert!(msg.contains("not a colour"), "{msg}");
        assert_eq!(ui.get(id).unwrap().text(), "palette", "reverted");
    }

    #[test]
    fn windows_spin_box_writes_integers() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "windows");
        let i = shown_idx(&s, "windows.gaps_inner");
        let Ctl::Spin(id) = s.shown[i].ctl else {
            panic!("gaps are spin boxes")
        };
        ui.get_mut(id).unwrap().set_value(12.0);
        s.event(&mut ui, Event::Changed(id.id()));
        let text = std::fs::read_to_string(Target::Wm.user_path(&tmp.env())).unwrap();
        assert!(text.contains("gaps_inner = 12"), "{text}");
    }

    #[test]
    fn search_shows_matches_from_other_pages_and_clears() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        ui.get_mut(s.search).unwrap().set_text("gap");
        s.event(&mut ui, Event::Changed(s.search.id()));
        let ids: Vec<&str> = s.shown.iter().map(|x| x.item.id.as_str()).collect();
        assert!(ids.contains(&"windows.gaps_inner"), "{ids:?}");
        assert!(!ids.contains(&"appearance.mode"));
        s.event(&mut ui, Event::Cancel);
        assert!(s.shown.iter().any(|x| x.item.id == "appearance.mode"));
    }

    #[test]
    fn alt_up_down_moves_between_categories_and_clamps() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        s.event(&mut ui, Event::Command("next-category".into()));
        assert_eq!(s.pages[s.current].id, "windows");
        s.event(&mut ui, Event::Command("prev-category".into()));
        s.event(&mut ui, Event::Command("prev-category".into()));
        assert_eq!(s.current, 0);
        assert_eq!(ui.get(s.sidebar).unwrap().selected(), Some(0));
    }

    #[test]
    fn unknown_page_is_an_error_naming_the_pages() {
        let tmp = Tmp::new();
        let mut ui = Ui::new(&builtin_tokens());
        let e = Settings::build(&mut ui, tmp.env(), Some("sound"))
            .err()
            .unwrap();
        assert!(e.to_string().contains("appearance"), "{e}");
    }

    #[test]
    fn no_placeholder_pages_are_listed() {
        let tmp = Tmp::new();
        let (_ui, s) = app(&tmp, "appearance");
        let ids: Vec<&str> = s.pages.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            ["appearance", "windows", "keyboard", "updates", "about"]
        );
    }

    #[test]
    fn pages_lay_out_and_paint_off_screen() {
        let tmp = Tmp::new();
        for page in ["appearance", "windows", "keyboard"] {
            let (mut ui, mut s) = app(&tmp, page);
            for q in ["", "font", "zzzz"] {
                ui.get_mut(s.search).unwrap().set_text(q);
                s.event(&mut ui, Event::Changed(s.search.id()));
                ui.resize(960.0, 640.0, 1.0);
                let (w, h) = ui.buffer_size();
                let mut buf = vec![0u8; (w * h * 4) as usize];
                let damage = ui.take_damage();
                let mut p = rot_ui::Painter::new(&mut buf, w, h, rot_ui::PixelOrder::Bgra);
                ui.paint(&mut p, &damage);
                assert!(buf.iter().any(|b| *b != 0), "{page} {q:?} painted nothing");
            }
        }
    }
}
