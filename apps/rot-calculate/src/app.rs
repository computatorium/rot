use rot_core::config::{LayerTexts, Loaded as ConfigLoaded};
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, Button, ClipData, Container, DialogId, DialogResult, Event, FILE_OK, FileDialog,
    Id, JobFailed, Layout, List, ListRow, Menu, MenuBar, MenuItem, MenuSpec, Message, Separator,
    Space, SplitPane, StatusBar, TEXT_MIMES, TextArea, Tone, Track, Ui, Waker, WidgetId,
    standard_menu_bar,
};

use crate::cmd::Command;
use crate::highlight::Highlight;
use crate::keypad::{self, Act};
use crate::store;
use rot_calculate::config::{Calc, Config, Mode};
use rot_calculate::engine::{Engine, Opts, Outcome};
use rot_calculate::rates::{Fetched, Rates};

enum Cell {
    Blank,
    Note,
    Ok {
        shown: String,
        bases: Option<String>,
    },
    Err(String),
}

pub struct Calculator {
    cfg: Config,
    calc: Calc,
    mode: Mode,
    component: Component,
    engine: Engine,
    rates: Option<Rates>,
    editor: Id<TextArea>,
    history: Id<List>,
    split: Id<SplitPane>,
    status: Id<StatusBar>,
    menu: Id<MenuBar>,
    pads: Vec<(Mode, Id<Container>)>,
    keys: Vec<(WidgetId, Act)>,
    cells: Vec<Cell>,
    lines: Vec<String>,
    entries: Vec<(String, String)>,
    last_count: usize,
    waker: Option<Waker>,
    fetching: bool,
    preferences: Option<Option<String>>,
    export_dialog: Option<DialogId>,
}

const ABOUT: rot_ui::About = rot_ui::about!("Calculate", "org.rot.Calculate");

fn radio(label: &str, command: &str, group: u16, on: bool) -> MenuItem {
    MenuItem::new(label, command).radio(group, on)
}

fn menu_bar(calc: &Calc, mode: Mode) -> MenuBar {
    let item = |label: &str, command: Command| MenuItem::new(label, command);
    let sep = MenuItem::separator;
    let mut view = vec![
        MenuItem::new("Keypad", Command::Keypad).checkable(calc.keypad),
        MenuItem::new("History", Command::History).checkable(calc.history),
        sep(),
    ];
    for &m in Mode::ALL {
        view.push(radio(
            &format!("{} mode", m.label()),
            &format!("mode_{}", m.name()),
            1,
            m == mode,
        ));
    }
    view.push(sep());
    for (label, key) in [
        ("Degrees", "degrees"),
        ("Radians", "radians"),
        ("Gradians", "gradians"),
    ] {
        view.push(radio(label, &format!("angle_{key}"), 2, calc.angle == key));
    }
    view.push(sep());
    for (label, key) in [
        ("Decimal results", "dec"),
        ("Hexadecimal results", "hex"),
        ("Octal results", "oct"),
        ("Binary results", "bin"),
    ] {
        view.push(radio(label, &format!("base_{key}"), 3, calc.base == key));
    }
    view.push(sep());
    for bits in ["8", "16", "32", "64"] {
        view.push(radio(
            &format!("{bits}-bit words"),
            &format!("word_{bits}"),
            4,
            calc.word_size == bits,
        ));
    }
    view.push(MenuItem::new("Signed integers", Command::Signed).checkable(calc.signed));
    view.push(sep());
    for (label, key) in [
        ("Automatic notation", "auto"),
        ("Scientific notation", "scientific"),
        ("Engineering notation", "engineering"),
    ] {
        view.push(radio(
            label,
            &format!("notation_{key}"),
            5,
            calc.notation == key,
        ));
    }
    view.push(sep());
    view.push(item("Clear history", Command::ClearHistory));
    standard_menu_bar(MenuSpec {
        file: vec![
            item("New", Command::New),
            sep(),
            item("Export history\u{2026}", Command::ExportHistory),
        ],
        edit: vec![
            item("Undo", Command::Undo),
            item("Redo", Command::Redo),
            sep(),
            item("Cut", Command::Cut),
            item("Copy", Command::Copy),
            item("Paste", Command::Paste),
            item("Select all", Command::SelectAll),
            sep(),
            item("Copy result", Command::CopyResult),
            MenuItem::submenu(
                "Lines",
                Menu::new(vec![
                    item("Duplicate line", Command::DuplicateLine),
                    item("Delete line", Command::DeleteLine),
                    item("Move line up", Command::MoveLineUp),
                    item("Move line down", Command::MoveLineDown),
                    item("Join lines", Command::JoinLines),
                ]),
            ),
            sep(),
            item("Complete name", Command::Complete),
        ],
        view,
        menus: vec![(
            "Tools".to_string(),
            vec![
                item("Units\u{2026}", Command::Units),
                item("Update exchange rates", Command::UpdateRates),
            ],
        )],
        ..MenuSpec::default()
    })
}

impl Calculator {
    pub fn build(
        ui: &mut Ui,
        loaded: ConfigLoaded<Config>,
        component: Component,
        preferences: Option<Option<String>>,
    ) -> Calculator {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let calc = cfg.calc.clone();
        let mode = Mode::parse(&calc.mode).unwrap_or_default();
        let rates = Rates::load();
        let engine = match Engine::new(calc.opts(mode), calc.precision(), rates.as_ref()) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("rot-calculate: {e}");
                std::process::exit(1);
            }
        };
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(root, menu_bar(&calc, mode), Layout::default());
        ui.add(root, Separator::horizontal(), Layout::default());
        let m = ui.theme().metrics;
        let split = ui.add(
            root,
            SplitPane::side(&m).collapsed(!calc.history),
            Layout::default().grow(1.0),
        );
        let history = ui.add(
            split,
            List::new(Vec::new()).activate_on_click(true),
            Layout::default().grow(1.0),
        );
        let main = ui.add(
            split,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let editor = ui.add(
            main,
            TextArea::new()
                .mono(true)
                .wrap(true)
                .line_numbers(false)
                .highlight_line(false)
                .label("Expressions"),
            Layout::default().grow(1.0),
        );
        let mut pads = Vec::new();
        let mut keys = Vec::new();
        for &pad_mode in Mode::ALL {
            let tracks = [Track::Fr(1.0); keypad::COLUMNS];
            let pad = ui.add(
                main,
                Container::new(),
                Layout::grid_cols(&tracks).gap(Space::Xs).pad(Space::Sm),
            );
            for key in keypad::keys(pad_mode) {
                let b = ui.add(pad, Button::new(key.label), Layout::default());
                keys.push((b.id(), key.act));
            }
            ui.set_hidden(pad, !(calc.keypad && pad_mode == mode));
            pads.push((pad_mode, pad));
        }
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.set_focus(Some(editor.id()));
        let sheet = store::load_sheet();
        ui.update(editor, |t| {
            t.set_text(&sheet);
            t.set_highlighter(Some(Box::new(Highlight)))
        });
        let mut c = Calculator {
            cfg,
            calc,
            mode,
            component,
            engine,
            rates,
            editor,
            history,
            split,
            status,
            menu,
            pads,
            keys,
            cells: Vec::new(),
            lines: Vec::new(),
            entries: store::load_history(),
            last_count: 0,
            waker: None,
            fetching: false,
            preferences,
            export_dialog: None,
        };
        c.bind_keys(ui);
        c.fill_history(ui);
        c.evaluate(ui);
        c.sync_fields(ui);
        if let Some(p) = problem {
            c.problem(ui, p);
        }
        c
    }

    fn with_text<R>(&self, ui: &mut Ui, f: impl FnOnce(&mut TextArea) -> R) -> Option<R> {
        ui.get_mut(self.editor).map(f)
    }

    fn sync_opts(&mut self) {
        let o: Opts = self.calc.opts(self.mode);
        self.engine.digits = o.digits;
        self.engine.opts = o;
    }

    fn rebuild(&mut self, ui: &mut Ui) {
        match Engine::new(
            self.calc.opts(self.mode),
            self.calc.precision(),
            self.rates.as_ref(),
        ) {
            Ok(e) => self.engine = e,
            Err(e) => self.problem(ui, e),
        }
        self.evaluate(ui);
        self.sync_fields(ui);
    }

    fn evaluate(&mut self, ui: &mut Ui) {
        let text = ui.get(self.editor).map(TextArea::text).unwrap_or_default();
        self.engine.reset();
        let mut cells = Vec::new();
        let mut notes = Vec::new();
        let mut lines = Vec::new();
        for (i, line) in text.split('\n').enumerate() {
            lines.push(line.to_string());
            let cell = match self.engine.run(line) {
                Outcome::Empty => Cell::Blank,
                Outcome::Defined(label) => {
                    notes.push((i, label, Tone::Muted));
                    Cell::Note
                }
                Outcome::Error(e) => {
                    notes.push((i, e.clone(), Tone::Urgent));
                    Cell::Err(e)
                }
                Outcome::Value(a) => match self.engine.show(&a) {
                    Ok(shown) => {
                        notes.push((i, shown.clone(), Tone::Normal));
                        let bases = if self.mode == Mode::Programmer {
                            self.engine.bases(&a)
                        } else {
                            None
                        };
                        Cell::Ok { shown, bases }
                    }
                    Err(e) => {
                        notes.push((i, e.clone(), Tone::Urgent));
                        Cell::Err(e)
                    }
                },
            };
            cells.push(cell);
        }
        self.cells = cells;
        self.lines = lines;
        ui.update(self.editor, |t| t.set_annotations(notes));
        self.refresh_status(ui);
    }

    fn caret_line(&self, ui: &Ui) -> usize {
        ui.get(self.editor).map_or(0, |t| t.line_col().0)
    }

    fn refresh_status(&mut self, ui: &mut Ui) {
        let line = self.caret_line(ui);
        match self.cells.get(line) {
            Some(Cell::Err(e)) => {
                let e = e.clone();
                self.problem(ui, e);
            }
            Some(Cell::Ok { bases: Some(b), .. }) => {
                let b = b.clone();
                self.say(ui, b);
            }
            _ => {
                self.clear_status(ui);
            }
        }
    }

    fn sync_fields(&mut self, ui: &mut Ui) {
        let angle = match self.calc.angle.as_str() {
            "radians" => "RAD",
            "gradians" => "GRAD",
            _ => "DEG",
        };
        let mode = if self.mode == Mode::Programmer {
            format!(
                "{} \u{b7} {}-bit {}",
                self.mode.label(),
                self.calc.word_size,
                if self.calc.signed {
                    "signed"
                } else {
                    "unsigned"
                }
            )
        } else {
            format!("{} \u{b7} {angle}", self.mode.label())
        };
        let rates = match &self.rates {
            Some(r) => format!("Exchange rates of {}", r.date),
            None => "No exchange rates".to_string(),
        };
        ui.update(self.status, |s| {
            let a = s.set_field("mode", mode);
            let b = s.set_field("rates", rates);
            a | b
        });
        let (calc, mode) = (self.calc.clone(), self.mode);
        ui.update(self.menu, |m| {
            let mut ch = m.set_checked(Command::Keypad.name(), calc.keypad);
            ch |= m.set_checked(Command::History.name(), calc.history);
            ch |= m.set_checked(Command::Signed.name(), calc.signed);
            for &md in Mode::ALL {
                ch |= m.set_checked(&format!("mode_{}", md.name()), md == mode);
            }
            for k in ["degrees", "radians", "gradians"] {
                ch |= m.set_checked(&format!("angle_{k}"), calc.angle == k);
            }
            for k in ["dec", "hex", "oct", "bin"] {
                ch |= m.set_checked(&format!("base_{k}"), calc.base == k);
            }
            for k in ["8", "16", "32", "64"] {
                ch |= m.set_checked(&format!("word_{k}"), calc.word_size == k);
            }
            for k in ["auto", "scientific", "engineering"] {
                ch |= m.set_checked(&format!("notation_{k}"), calc.notation == k);
            }
            ch
        });
        self.show_pads(ui);
    }

    fn show_pads(&mut self, ui: &mut Ui) {
        for (m, pad) in self.pads.clone() {
            ui.set_hidden(pad, !(self.calc.keypad && m == self.mode));
        }
        let collapsed = !self.calc.history;
        ui.update(self.split, |s| s.set_collapsed(collapsed));
    }

    fn fill_history(&mut self, ui: &mut Ui) {
        self.entries.truncate(self.calc.history_max);
        let rows: Vec<ListRow> = self
            .entries
            .iter()
            .map(|(e, r)| ListRow::new(e.clone()).detail(r.clone()))
            .collect();
        ui.update(self.history, |l| l.set_rows(rows));
    }

    fn commit(&mut self, ui: &mut Ui, line: usize) {
        let (Some(Cell::Ok { shown, .. }), Some(expr)) =
            (self.cells.get(line), self.lines.get(line))
        else {
            return;
        };
        let entry = (expr.trim().to_string(), shown.clone());
        if entry.0.is_empty() || self.entries.first() == Some(&entry) {
            return;
        }
        self.entries.insert(0, entry);
        self.fill_history(ui);
        if let Err(e) = store::save_history(&self.entries) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn edited(&mut self, ui: &mut Ui) {
        self.evaluate(ui);
        let (count, line) = ui
            .get(self.editor)
            .map_or((0, 0), |t| (t.line_count(), t.line_col().0));
        if count == self.last_count + 1 && line > 0 {
            self.commit(ui, line - 1);
        }
        self.last_count = count;
    }

    fn edit(&mut self, ui: &mut Ui, f: impl FnOnce(&mut TextArea) -> bool) {
        if self.with_text(ui, f).unwrap_or(false) {
            self.edited(ui);
        }
    }

    fn insert(&mut self, ui: &mut Ui, s: &str) {
        self.edit(ui, |t| {
            let r = t.selection();
            let at = r.start.min(r.end);
            t.edit(r, s);
            t.select(at + s.len()..at + s.len());
            true
        });
    }

    fn press(&mut self, ui: &mut Ui, act: Act) {
        match act {
            Act::Insert(s) => self.insert(ui, s),
            Act::Clear => self.clear(ui),
            Act::Back => self.edit(ui, |t| {
                let r = t.selection();
                if !r.is_empty() {
                    t.edit(r, "");
                    return true;
                }
                let c = t.caret();
                let w = t
                    .text()
                    .get(..c)
                    .and_then(|s| s.chars().last())
                    .map_or(0, char::len_utf8);
                if w == 0 {
                    return false;
                }
                t.edit(c - w..c, "");
                true
            }),
            Act::Enter => self.edit(ui, |t| {
                let text = t.text();
                let c = t.caret().min(text.len());
                let end = text
                    .get(c..)
                    .and_then(|s| s.find('\n'))
                    .map_or(text.len(), |p| c + p);
                t.edit(end..end, "\n");
                t.select(end + 1..end + 1);
                true
            }),
        }
        ui.set_focus(Some(self.editor.id()));
    }

    fn clear(&mut self, ui: &mut Ui) {
        self.edit(ui, |t| t.set_text(""));
    }

    fn copy_result(&mut self, ui: &mut Ui) {
        let line = self.caret_line(ui);
        match self.cells.get(line) {
            Some(Cell::Ok { shown, .. }) => {
                let s = shown.clone();
                ui.set_clipboard(ClipData::text(s));
                self.say(ui, "Result copied.");
            }
            _ => self.say(ui, "This line has no result."),
        }
    }

    fn copy(&mut self, ui: &mut Ui, cut: bool) {
        let sel = self
            .with_text(ui, |t| (t.selection(), t.selected_text()))
            .filter(|(r, _)| !r.is_empty());
        match sel {
            Some((r, text)) => {
                ui.set_clipboard(ClipData::text(text));
                if cut {
                    self.edit(ui, |t| {
                        t.edit(r, "");
                        true
                    });
                }
            }
            None if !cut => self.copy_result(ui),
            None => {}
        }
    }

    fn complete(&mut self, ui: &mut Ui) {
        let items = self.engine.names();
        let spec = self.with_text(ui, |t| t.complete(items)).flatten();
        match spec {
            Some(s) => ui.open_popup(self.editor, s),
            None => self.say(ui, "No completions."),
        }
    }

    fn update_rates(&mut self, ui: &mut Ui) {
        if self.fetching {
            return;
        }
        let Some(w) = &self.waker else { return };
        match w.spawn_job("calc-rates", Rates::fetch) {
            Ok(()) => {
                self.fetching = true;
                self.say(ui, "Fetching exchange rates\u{2026}");
            }
            Err(e) => self.problem(ui, format!("cannot fetch exchange rates: {e}")),
        }
    }

    fn fetched(&mut self, ui: &mut Ui, f: Fetched) {
        self.fetching = false;
        match f.0 {
            Ok(r) => {
                let date = r.date.clone();
                self.rates = Some(r);
                self.rebuild(ui);
                self.say(ui, format!("Exchange rates of {date}."));
            }
            Err(e) => self.problem(ui, e),
        }
    }

    fn set_mode(&mut self, ui: &mut Ui, mode: Mode) {
        self.mode = mode;
        self.sync_opts();
        self.evaluate(ui);
        self.sync_fields(ui);
    }

    fn setting(&mut self, ui: &mut Ui, c: &str) -> bool {
        let Some((kind, value)) = c.split_once('_') else {
            return false;
        };
        let path = match kind {
            "mode" => "calc.mode",
            "angle" => "calc.angle",
            "base" => "calc.base",
            _ => "",
        };
        if !path.is_empty()
            && let Err(e) = self.component.set(path, value)
        {
            self.problem(ui, format!("{e:#}"));
        }
        match kind {
            "mode" => self.set_mode(ui, Mode::parse(value).unwrap_or_default()),
            "angle" => self.calc.angle = value.into(),
            "base" => self.calc.base = value.into(),
            "word" => self.calc.word_size = value.into(),
            "notation" => self.calc.notation = value.into(),
            _ => return false,
        }
        if kind != "mode" {
            self.sync_opts();
            self.evaluate(ui);
            self.sync_fields(ui);
        }
        true
    }

    fn export_dialog(&mut self, ui: &mut Ui) {
        if self.entries.is_empty() {
            self.say(ui, "The history is empty.");
            return;
        }
        let d = FileDialog::save("history.txt")
            .title("Export history")
            .filter("Text files", &["*.txt"])
            .filter("All files", &["*"]);
        self.export_dialog = Some(ui.open_file_dialog(d));
    }

    fn exported(&mut self, ui: &mut Ui, result: &DialogResult) {
        if !result.is(FILE_OK) {
            return;
        }
        let Some(path) = result.paths().into_iter().next() else {
            return;
        };
        match store::export_history(&path, &self.entries) {
            Ok(()) => self.say(ui, format!("Exported the history to {}.", path.display())),
            Err(e) => self.problem(ui, format!("{e:#}")),
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        if self.handle_standard(ui, c) {
            return;
        }
        match Command::parse(c) {
            Some(cmd) => self.run(ui, cmd),
            None => {
                self.setting(ui, c);
            }
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::Quit | Command::Close => {
                self.save(ui);
                ui.quit();
            }
            Command::New => self.clear(ui),
            Command::ExportHistory => self.export_dialog(ui),
            Command::Refresh => self.evaluate(ui),
            Command::Undo => self.edit(ui, TextArea::undo),
            Command::Redo => self.edit(ui, TextArea::redo),
            Command::Cut => self.copy(ui, true),
            Command::Copy => self.copy(ui, false),
            Command::Paste => ui.paste_as(self.editor, &TEXT_MIMES),
            Command::SelectAll => {
                self.with_text(ui, |t| {
                    let n = t.len();
                    t.select(0..n)
                });
            }
            Command::CopyResult => self.copy_result(ui),
            Command::DuplicateLine => self.edit(ui, TextArea::duplicate_lines),
            Command::DeleteLine => self.edit(ui, TextArea::delete_lines),
            Command::MoveLineUp => self.edit(ui, |t| t.move_lines(false)),
            Command::MoveLineDown => self.edit(ui, |t| t.move_lines(true)),
            Command::JoinLines => self.edit(ui, TextArea::join_lines),
            Command::Complete => self.complete(ui),
            Command::Keypad => {
                self.calc.keypad = !self.calc.keypad;
                self.sync_fields(ui);
            }
            Command::History => {
                self.calc.history = !self.calc.history;
                self.sync_fields(ui);
            }
            Command::Signed => {
                self.calc.signed = !self.calc.signed;
                self.sync_opts();
                self.evaluate(ui);
                self.sync_fields(ui);
            }
            Command::ClearHistory => {
                self.entries.clear();
                self.fill_history(ui);
                if let Err(e) = store::save_history(&self.entries) {
                    self.problem(ui, format!("{e:#}"));
                }
            }
            Command::Units | Command::Find => {
                ui.open_dialog(crate::browser::units_dialog(self.engine.unit_rows()));
            }
            Command::UpdateRates => self.update_rates(ui),
            Command::ModeBasic
            | Command::ModeScientific
            | Command::ModeProgrammer
            | Command::ModeFinancial => {
                self.setting(ui, cmd.name());
            }
        }
    }

    fn save(&mut self, ui: &mut Ui) {
        let text = ui.get(self.editor).map(TextArea::text).unwrap_or_default();
        if let Err(e) = store::save_sheet(&text) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn reuse(&mut self, ui: &mut Ui, row: usize) {
        let Some((expr, _)) = self.entries.get(row).cloned() else {
            return;
        };
        self.edit(ui, |t| {
            let text = t.text();
            let blank_tail = text.is_empty() || text.ends_with('\n');
            let add = if blank_tail {
                expr.clone()
            } else {
                format!("\n{expr}")
            };
            let end = text.len();
            t.edit(end..end, &add);
            t.select(end + add.len()..end + add.len());
            true
        });
        ui.set_focus(Some(self.editor.id()));
    }
}

impl App for Calculator {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Fetched>() {
            Ok(f) => return self.fetched(ui, *f),
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.fetching = false;
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.run(ui, Command::Quit),
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) if self.export_dialog == Some(id) => {
                self.export_dialog = None;
                self.exported(ui, &r);
            }
            Event::Changed(w) if w == self.editor => self.edited(ui),
            Event::SelectionChanged(w, _) if w == self.editor => self.refresh_status(ui),
            Event::Activated(w, row) if w == self.history => self.reuse(ui, row),
            Event::Clicked(w) => {
                if let Some((_, act)) = self.keys.iter().find(|(k, _)| *k == w) {
                    let act = *act;
                    self.press(ui, act);
                }
            }
            _ => {}
        }
    }
}

impl StatusReport for Calculator {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Calculator {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: ABOUT,
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        self.cfg = loaded.value;
        self.calc = self.cfg.calc.clone();
        self.mode = Mode::parse(&self.calc.mode).unwrap_or_default();
        self.bind_keys(ui);
        self.fill_history(ui);
        self.rebuild(ui);
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }
}
