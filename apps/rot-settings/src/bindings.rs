use std::str::FromStr;

use rot_core::chord::Chord;
use rot_ui::{
    Button, ButtonRole, Cell, Column, ColumnWidth, ComboBox, Container, DialogButton, DialogId,
    DialogLogic, DialogResult, DialogSpec, DialogWidth, Event, Finish, Id, KeyCapture, Label,
    Layout, LogicOut, Message, Scope, SearchField, Shortcuts, Space, SpinBox, Table, TableModel,
    TextInput, Tone, Track, Ui, Value, Waker, WidgetId,
};
use rot_wm::action::{Action, ArgKind, KeyCombo, MAX_TAGS};
use toml::Value as Toml;

use crate::store::{self, Env, Layers, Saved, Target};

const CLOSE: u32 = 0;
const SAVE: u32 = 1;
const CHORD: &str = "chord";
const ACTION: &str = "action";
const NONE: &str = "none";
const TABLE: &str = "bindings";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    chord: String,
    action: String,
    custom: bool,
}

struct Model {
    rows: Vec<Row>,
}

fn shown_chord(wm: &str) -> String {
    KeyCombo::from_str(wm)
        .ok()
        .and_then(|k| k.to_chord())
        .map_or_else(|| wm.to_string(), |c| c.to_string())
}

impl TableModel for Model {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(r) = self.rows.get(row) else {
            return Cell::text("");
        };
        Cell::text(match column {
            0 => shown_chord(&r.chord),
            1 => r.action.clone(),
            _ => if r.custom { "Custom" } else { "Default" }.to_string(),
        })
    }
}

fn effective(layers: &Layers) -> Vec<Row> {
    let merged = layers.merged();
    let Some(t) = merged.get(TABLE).and_then(Toml::as_table) else {
        return Vec::new();
    };
    let mut rows: Vec<Row> = t
        .iter()
        .filter_map(|(k, v)| {
            let action = v.as_str()?.trim().to_string();
            (action != NONE).then(|| Row {
                chord: k.clone(),
                custom: layers.user(&format!("{TABLE}.{k}")).is_some(),
                action,
            })
        })
        .collect();
    rows.sort_by(|a, b| a.action.cmp(&b.action).then_with(|| a.chord.cmp(&b.chord)));
    rows
}

pub fn dialog(env: Env, waker: Option<Waker>) -> DialogSpec {
    let logic = Bindings {
        env,
        waker,
        all: Vec::new(),
        table: None,
        filter: None,
        status: None,
        buttons: None,
        editing: None,
    };
    DialogSpec::with_logic("Keyboard shortcuts", Box::new(logic))
        .width(DialogWidth::Wide)
        .modal(false)
        .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}

struct Buttons {
    add: Id<Button>,
    edit: Id<Button>,
    remove: Id<Button>,
    restore: Id<Button>,
}

struct Done {
    note: Option<String>,
    rows: Result<Vec<Row>, String>,
}

struct Bindings {
    env: Env,
    waker: Option<Waker>,
    all: Vec<Row>,
    table: Option<Id<Table<Model>>>,
    filter: Option<Id<SearchField>>,
    status: Option<Id<Label>>,
    buttons: Option<Buttons>,
    editing: Option<(DialogId, Option<Row>)>,
}

impl Bindings {
    fn say(&self, ui: &mut Ui, text: Option<String>) {
        let Some(l) = self.status else { return };
        let text = text.unwrap_or_default();
        ui.set_hidden(l, text.is_empty());
        ui.update(l, |w| w.set_text(text));
    }

    fn query(&self, ui: &Ui) -> String {
        self.filter
            .and_then(|f| ui.get(f))
            .map(|f| f.value().to_lowercase())
            .unwrap_or_default()
    }

    fn reload(&self) {
        self.work(|_| Ok(Saved::unchanged()));
    }

    fn show(&mut self, ui: &mut Ui) {
        let q = self.query(ui);
        let rows: Vec<Row> = self
            .all
            .iter()
            .filter(|r| {
                q.split_whitespace().all(|w| {
                    r.action.to_lowercase().contains(w)
                        || shown_chord(&r.chord).to_lowercase().contains(w)
                })
            })
            .cloned()
            .collect();
        if let Some(t) = self.table {
            ui.update(t, |w| {
                w.update(|m| m.rows = rows);
                w.refresh()
            });
        }
    }

    fn selected(&self, ui: &Ui) -> Option<Row> {
        let t = self.table?;
        let i = ui.get(t)?.cursor_row()?;
        ui.get(t)?.model().rows.get(i).cloned()
    }

    fn taken(&self, except: Option<&Row>) -> Shortcuts {
        let mut sc = Shortcuts::default();
        for r in self.all.iter().filter(|r| Some(*r) != except) {
            if let Some(c) = KeyCombo::from_str(&r.chord).ok().and_then(|k| k.to_chord()) {
                let _ = sc.bind(&r.action, &c.to_string(), Scope::Global);
            }
        }
        sc
    }

    fn open_edit(&mut self, ui: &mut Ui, row: Option<Row>) {
        let logic = EditLogic {
            taken: self.taken(row.as_ref()),
            row: row.clone(),
            chord: None,
            verb: None,
            args: None,
            note: None,
        };
        let title = if row.is_some() {
            "Change shortcut"
        } else {
            "Add shortcut"
        };
        let spec = DialogSpec::with_logic(title, Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(CLOSE, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(SAVE, "Save", ButtonRole::Primary));
        self.editing = Some((ui.open_dialog(spec), row));
    }

    fn work(&self, run: impl FnOnce(&Env) -> Result<Saved, String> + Send + 'static) {
        let Some(w) = &self.waker else { return };
        let env = self.env.clone();
        let spawned = w.spawn_job("shortcuts", move || {
            let note = match run(&env) {
                Ok(saved) => saved
                    .applied
                    .err()
                    .map(|e| format!("Saved, but the compositor did not reload: {e}")),
                Err(e) => Some(e),
            };
            Done {
                note,
                rows: Layers::load(&env, Target::WM).map(|l| effective(&l)),
            }
        });
        if let Err(e) = spawned {
            eprintln!("rot-settings: cannot start a worker thread: {e}");
        }
    }

    fn remove_row(env: &Env, row: &Row) -> Result<Saved, String> {
        let key = format!("{TABLE}.{}", row.chord);
        let layers = Layers::load(env, Target::WM)?;
        if layers.base(&key).is_some() {
            store::write(env, Target::WM, &key, &Toml::String(NONE.into()))
        } else {
            store::reset(env, Target::WM, &key)
        }
    }

    fn saved(&mut self, old: Option<Row>, r: &DialogResult) {
        let (Some(chord), Some(action)) = (r.text(CHORD), r.text(ACTION)) else {
            return;
        };
        let (chord, action) = (chord.to_string(), action.to_string());
        self.work(move |env| {
            if let Some(old) = &old
                && old.chord != chord
            {
                Bindings::remove_row(env, old)?;
            }
            store::write(
                env,
                Target::WM,
                &format!("{TABLE}.{chord}"),
                &Toml::String(action),
            )
        });
    }
}

impl DialogLogic for Bindings {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let filter = ui.add(
            body,
            SearchField::new().placeholder("Filter shortcuts"),
            Layout::default(),
        );
        let columns = vec![
            Column::new("Shortcut").width(ColumnWidth::Fr(1.0)),
            Column::new("Action").width(ColumnWidth::Fr(2.0)),
            Column::new("Source").width(ColumnWidth::Fr(1.0)),
        ];
        let table = ui.add(
            body,
            Table::new(columns, Model { rows: Vec::new() }).visible_rows(12),
            Layout::default().grow(1.0),
        );
        let row = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
        let add = ui.add(row, Button::new("Add"), Layout::default());
        let edit = ui.add(row, Button::new("Change"), Layout::default());
        let remove = ui.add(row, Button::new("Remove"), Layout::default());
        let restore = ui.add(row, Button::new("Restore defaults"), Layout::default());
        let status = ui.add(
            body,
            Label::new("").wrap(true).tone(Tone::Warning),
            Layout::default(),
        );
        ui.set_hidden(status, true);
        self.filter = Some(filter);
        self.table = Some(table);
        self.status = Some(status);
        self.buttons = Some(Buttons {
            add,
            edit,
            remove,
            restore,
        });
        ui.set_focus(Some(filter.id()));
        self.reload();
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::Changed(id) if Some(*id) == self.filter.map(|f| f.id()) => {
                self.show(ui);
                LogicOut::Handled
            }
            Event::Activated(id, _) if Some(*id) == self.table.map(|t| t.id()) => {
                if let Some(r) = self.selected(ui) {
                    self.open_edit(ui, Some(r));
                }
                LogicOut::Handled
            }
            Event::Clicked(id) => {
                let Some(b) = &self.buttons else {
                    return LogicOut::Pass;
                };
                let id = *id;
                if id == b.add.id() {
                    self.open_edit(ui, None);
                } else if id == b.edit.id() {
                    if let Some(r) = self.selected(ui) {
                        self.open_edit(ui, Some(r));
                    }
                } else if id == b.remove.id() {
                    if let Some(r) = self.selected(ui) {
                        self.work(move |env| Bindings::remove_row(env, &r));
                    }
                } else if id == b.restore.id() {
                    self.work(|env| store::reset(env, Target::WM, TABLE));
                } else {
                    return LogicOut::Pass;
                }
                LogicOut::Handled
            }
            Event::DialogClosed(did, r) => {
                let Some((d, old)) = self.editing.take_if(|(d, _)| d == did) else {
                    return LogicOut::Pass;
                };
                let _ = d;
                if r.is(SAVE) {
                    self.saved(old, r);
                }
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, _ui: &mut Ui, _button: u32) -> Finish {
        Finish::Close(Vec::new())
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) -> Option<Message> {
        let done = *msg.downcast::<Done>().ok()?;
        match done.rows {
            Ok(rows) => self.all = rows,
            Err(e) => self.say(ui, Some(e)),
        }
        if done.note.is_some() {
            self.say(ui, done.note);
        }
        self.show(ui);
        None
    }
}

struct EditLogic {
    row: Option<Row>,
    taken: Shortcuts,
    chord: Option<Id<KeyCapture>>,
    verb: Option<Id<ComboBox>>,
    args: Option<Args>,
    note: Option<Id<Label>>,
}

const SPAN: f64 = 100_000.0;
const STEP_LIMIT: f64 = 32.0;
const DELTA_STEP: f64 = 0.05;

struct Args {
    label: Id<Label>,
    text: Id<TextInput>,
    choice: Id<ComboBox>,
    ids: std::cell::RefCell<Vec<String>>,
    tag: Id<SpinBox>,
    step: Id<SpinBox>,
    delta: Id<SpinBox>,
    pair: Id<Container>,
    x: Id<SpinBox>,
    y: Id<SpinBox>,
}

impl Args {
    fn add(ui: &mut Ui, grid: Id<Container>, now: &str) -> Args {
        let grow = Layout::default().grow(1.0);
        let label = ui.add(grid, Label::new("Argument"), Layout::default());
        let cell = ui.add(
            grid,
            Container::new(),
            Layout::column().gap(Space::Xs).grow(1.0),
        );
        let num: f64 = now.trim().parse().unwrap_or(0.0);
        let text = ui.add(cell, TextInput::new().with_value(now.to_string()), grow);
        let choice = ui.add(cell, ComboBox::new(Vec::<String>::new(), None), grow);
        let tag = ui.add(
            cell,
            SpinBox::new(1.0, f64::from(MAX_TAGS), num.max(1.0))
                .step(1.0)
                .decimals(0),
            grow,
        );
        let step = ui.add(
            cell,
            SpinBox::new(-STEP_LIMIT, STEP_LIMIT, num)
                .step(1.0)
                .decimals(0),
            grow,
        );
        let delta = ui.add(
            cell,
            SpinBox::new(-1.0, 1.0, num).step(DELTA_STEP).decimals(2),
            grow,
        );
        let pair = ui.add(cell, Container::new(), Layout::row().gap(Space::Sm));
        let mut it = now
            .split_whitespace()
            .map(|w| w.parse::<f64>().unwrap_or(0.0));
        let (px, py) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
        let x = ui.add(
            pair,
            SpinBox::new(-SPAN, SPAN, px).step(1.0).decimals(0),
            grow,
        );
        let y = ui.add(
            pair,
            SpinBox::new(-SPAN, SPAN, py).step(1.0).decimals(0),
            grow,
        );
        Args {
            label,
            text,
            choice,
            ids: std::cell::RefCell::new(Vec::new()),
            tag,
            step,
            delta,
            pair,
            x,
            y,
        }
    }

    fn show(&self, ui: &mut Ui, verb: &str, now: &str) {
        let kind = Action::arg_kind(verb);
        let shows = |k: &[ArgKind]| {
            k.iter()
                .any(|x| std::mem::discriminant(x) == std::mem::discriminant(&kind))
        };
        ui.set_hidden(self.label, kind == ArgKind::None);
        ui.set_hidden(
            self.text,
            !shows(&[ArgKind::Command, ArgKind::Name, ArgKind::WindowId]),
        );
        ui.set_hidden(
            self.choice,
            !shows(&[ArgKind::Choice(&[]), ArgKind::Output]),
        );
        ui.set_hidden(self.tag, kind != ArgKind::Tag);
        ui.set_hidden(self.step, kind != ArgKind::Step);
        ui.set_hidden(self.delta, kind != ArgKind::Delta);
        ui.set_hidden(self.pair, kind != ArgKind::Pair);
        let ids: Vec<String> = match kind {
            ArgKind::Choice(c) => c.iter().map(|s| (*s).to_string()).collect(),
            ArgKind::Output => ["next", "prev"]
                .iter()
                .map(|s| (*s).to_string())
                .chain(
                    rot_desktop::sources::options(rot_core::schema::Source::Output)
                        .into_iter()
                        .map(|(id, _)| id),
                )
                .collect(),
            _ => Vec::new(),
        };
        let at = ids.iter().position(|i| i == now.trim());
        ui.update(self.choice, |w| {
            w.set_items(ids.clone());
            w.set_value(at)
        });
        *self.ids.borrow_mut() = ids;
    }

    fn value(&self, ui: &Ui, verb: &str) -> String {
        let num = |id: Id<SpinBox>| ui.get(id).map_or(0.0, SpinBox::value);
        match Action::arg_kind(verb) {
            ArgKind::None => String::new(),
            ArgKind::Command | ArgKind::Name | ArgKind::WindowId => ui
                .get(self.text)
                .map(|t| t.value().trim().to_string())
                .unwrap_or_default(),
            ArgKind::Choice(_) | ArgKind::Output => ui
                .get(self.choice)
                .and_then(ComboBox::value)
                .and_then(|i| self.ids.borrow().get(i).cloned())
                .unwrap_or_default(),
            ArgKind::Tag => format!("{:.0}", num(self.tag)),
            ArgKind::Step => format!("{:+.0}", num(self.step)),
            ArgKind::Delta => format!("{:+.2}", num(self.delta)),
            ArgKind::Pair => format!("{:.0} {:.0}", num(self.x), num(self.y)),
        }
    }
}

fn verb_of(ui: &Ui, verb: Option<Id<ComboBox>>) -> Option<&'static str> {
    verb.and_then(|v| ui.get(v))
        .and_then(ComboBox::value)
        .and_then(|i| Action::VERBS.get(i))
        .copied()
}

impl EditLogic {
    fn say(&self, ui: &mut Ui, text: &str) {
        if let Some(n) = self.note {
            ui.set_hidden(n, text.is_empty());
            ui.update(n, |w| w.set_text(text.to_string()));
        }
    }

    fn read(&self, ui: &Ui) -> Result<(String, String), String> {
        let ui_chord = self
            .chord
            .and_then(|c| ui.get(c))
            .map(|c| c.value().to_string())
            .unwrap_or_default();
        if ui_chord.is_empty() {
            return Err("Press the key combination first.".into());
        }
        let combo = Chord::parse(&ui_chord)
            .ok()
            .and_then(|c| KeyCombo::from_chord(&c))
            .ok_or_else(|| format!("{ui_chord} cannot be used as a compositor shortcut."))?;
        let verb = verb_of(ui, self.verb).ok_or("Choose an action.")?;
        let arg = self
            .args
            .as_ref()
            .map(|a| a.value(ui, verb))
            .unwrap_or_default();
        let action = if arg.is_empty() {
            (*verb).to_string()
        } else {
            format!("{verb} {arg}")
        };
        Action::from_str(&action)?;
        Ok((combo.to_string(), action))
    }
}

impl DialogLogic for EditLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let m = ui.theme().metrics;
        let grid = ui.add(
            body,
            Container::new(),
            Layout::grid_cols(&[Track::Px(m.form_label_w), Track::Fr(1.0)]).gap(Space::Sm),
        );
        let (shortcut, action) = match &self.row {
            Some(r) => (shown_chord(&r.chord), r.action.clone()),
            None => (String::new(), String::new()),
        };
        let (verb_now, arg_now) = match action.split_once(char::is_whitespace) {
            Some((v, a)) => (v.to_string(), a.trim().to_string()),
            None => (action.clone(), String::new()),
        };
        let grow = Layout::default().grow(1.0);
        ui.add(grid, Label::new("Shortcut"), Layout::default());
        let chord = ui.add(
            grid,
            KeyCapture::new(shortcut)
                .command(action.clone())
                .registry(self.taken.clone()),
            grow,
        );
        ui.add(grid, Label::new("Action"), Layout::default());
        let at = Action::VERBS.iter().position(|v| *v == verb_now);
        let verb = ui.add(
            grid,
            ComboBox::new(Action::VERBS.iter().map(|v| (*v).to_string()), at),
            grow,
        );
        let args = Args::add(ui, grid, &arg_now);
        args.show(ui, &verb_now, &arg_now);
        let note = ui.add(
            body,
            Label::new("").wrap(true).tone(Tone::Warning),
            Layout::default(),
        );
        ui.set_hidden(note, true);
        self.chord = Some(chord);
        self.verb = Some(verb);
        self.args = Some(args);
        self.note = Some(note);
        ui.set_focus(Some(chord.id()));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        if let Event::SelectionChanged(id, _) = e
            && Some(*id) == self.verb.map(|v| v.id())
        {
            if let (Some(args), Some(verb)) = (&self.args, verb_of(ui, self.verb)) {
                args.show(ui, verb, "");
            }
            return LogicOut::Handled;
        }
        if let Event::Changed(id) = e
            && Some(*id) == self.chord.map(|c| c.id())
        {
            let conflict = self
                .chord
                .and_then(|c| ui.get(c))
                .and_then(|c| c.conflict().map(str::to_string))
                .unwrap_or_default();
            self.say(ui, &conflict);
            return LogicOut::Handled;
        }
        LogicOut::Pass
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != SAVE {
            return Finish::Close(Vec::new());
        }
        match self.read(ui) {
            Ok((chord, action)) => Finish::Close(vec![
                (CHORD.to_string(), Value::Text(chord)),
                (ACTION.to_string(), Value::Text(action)),
            ]),
            Err(e) => {
                self.say(ui, &e);
                Finish::Stay
            }
        }
    }
}
