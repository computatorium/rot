#![forbid(unsafe_code)]
mod cmd;
mod config;
mod extras;
mod history;
mod rank;

use crate::cmd::Command;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use anyhow::Result;
use rot_base::stats;
use rot_ui::{
    Align, App, Edge, Event, Extent, Id, Key, KeyPress, KeyboardMode, Layer, LayerSpec, Layout,
    List, ListRow, LookOverride, Space, TextInput, Ui, WindowSpec,
};

use crate::extras::{Act, Extra, Extras, Mode};
use crate::rank::Ranker;
use rot_core::config::Loaded;
use rot_ui::standard::{self, Component};

const USAGE: &str = "\
Usage: rot-launch [--dmenu] [--prompt TEXT] [--rows N]

Find and start applications (desktop entries) by typing part of their name.

  --dmenu         Read choices from standard input, one per line; print the
                  chosen line. Exit 1 if nothing was chosen.
  --prompt TEXT   Placeholder text of the search field.
  --rows N        Result rows shown at once (default from launch.toml).
  --preferences [KEY]  Open the preferences, at KEY.
  --bench         Measure start-up without opening a window, then exit.
  -V, --version   Show the version.
  -h, --help      Show this help.

Type to filter. A line with digits and operators shows its answer first, and Enter
copies it; =EXPR forces a calculation. Text that matches an open window lists it
too; Enter switches to it, and \"w TEXT\" lists only windows. >COMMAND runs a shell
command, >>COMMAND runs it in a terminal. A line that starts with / or ~ lists
matching files and folders; Enter opens one.

Keys: type to filter, Up/Down/Tab/Shift+Tab select, Right/Left show or hide an
application's actions, Enter starts, Esc closes.
Every key is rebindable in the preferences or in ~/.config/rot/launch.toml [keys].";

#[derive(Default)]
struct Args {
    dmenu: bool,
    prompt: Option<String>,
    rows: Option<usize>,
    bench: bool,
    preferences: Option<Option<String>>,
}

fn parse_args() -> Result<Args, String> {
    let argv = standard::argv(std::env::args_os().skip(1));
    let mut a = Args {
        preferences: argv.preferences.clone(),
        ..Args::default()
    };
    let mut it = argv.text().into_iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--dmenu" => a.dmenu = true,
            "--bench" => a.bench = true,
            "--prompt" | "-p" => a.prompt = Some(it.next().ok_or("--prompt needs a value")?),
            "--rows" | "-l" => {
                let v = it.next().ok_or("--rows needs a number")?;
                let n: usize = v
                    .parse()
                    .map_err(|_| format!("--rows: {v:?} is not a number"))?;
                if !(1..=50).contains(&n) {
                    return Err(format!("--rows: {n} is outside 1..=50"));
                }
                a.rows = Some(n);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            o => return Err(format!("unknown argument {o:?}")),
        }
    }
    Ok(a)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("rot-launch: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    match run(args) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("rot-launch: {e:#}");
            std::process::exit(1);
        }
    }
}

struct Item {
    name: String,
    detail: Option<String>,
    entry: Option<rot_desktop::Entry>,
}

enum Outcome {
    None,
    Chosen(usize),
    Action(usize, usize),
    Act(Act),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Item(usize),
    Action(usize, usize),
    Extra(usize),
}

impl Row {
    fn item(self) -> Option<usize> {
        match self {
            Row::Item(i) | Row::Action(i, _) => Some(i),
            Row::Extra(_) => None,
        }
    }
}

struct Launcher {
    input: Id<TextInput>,
    list: Id<List>,
    cands: Ranker,
    marks: HashMap<usize, Vec<Range<usize>>>,
    uses: Vec<u32>,
    items: Rc<Vec<Item>>,
    action_cands: Ranker,
    action_keys: Vec<(usize, usize)>,
    action_marks: HashMap<(usize, usize), Vec<Range<usize>>>,
    leads: bool,
    expanded: Option<usize>,
    shown: Vec<Row>,
    extras: Extras,
    waker: Option<rot_ui::Waker>,
    paths: PathsView,
    extra_rows: Vec<Extra>,
    dmenu: bool,
    rows: usize,
    outcome: Rc<RefCell<Outcome>>,
}

#[derive(Default)]
struct PathsView {
    wanted: Option<String>,
    shown: Vec<Extra>,
}

struct PathsFound {
    query: String,
    rows: Vec<Extra>,
}

impl Launcher {
    fn find_paths(&mut self, q: &str) -> Vec<Extra> {
        if self.paths.wanted.as_deref() != Some(q) {
            self.paths.wanted = Some(q.to_string());
            if let Some(w) = &self.waker {
                let query = q.to_string();
                if let Err(e) = w.spawn_job("launch-paths", move || PathsFound {
                    rows: extras::paths(&query),
                    query,
                }) {
                    eprintln!("rot-launch: cannot list files: {e}");
                }
            }
        }
        self.paths.shown.clone()
    }

    fn paths_found(&mut self, ui: &mut Ui, found: PathsFound) {
        if self.paths.wanted.as_deref() != Some(found.query.as_str()) {
            return;
        }
        self.paths.shown = found.rows;
        self.filter(ui);
    }

    fn uses_of(&self, i: usize) -> u32 {
        self.uses.get(i).copied().unwrap_or(0)
    }

    fn filter(&mut self, ui: &mut Ui) {
        let q = ui
            .get(self.input)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        let (extra_rows, apps) = self.modal(&q);
        self.extra_rows = extra_rows;
        self.marks.clear();
        self.action_marks.clear();
        let entries: Vec<usize> = if !apps {
            Vec::new()
        } else if q.trim().is_empty() {
            let mut v: Vec<usize> = (0..self.cands.len()).collect();
            if !self.dmenu {
                v.sort_by_key(|i| std::cmp::Reverse(self.uses_of(*i)));
            }
            v
        } else {
            let ranked = self.cands.rank(&q, |i| self.uses_of(i));
            let order = ranked.iter().map(|r| r.item).collect();
            self.marks = ranked.into_iter().map(|r| (r.item, r.marks)).collect();
            order
        };
        let mut shown: Vec<Row> = (0..self.extra_rows.len())
            .filter(|_| self.leads)
            .map(Row::Extra)
            .collect();
        for i in &entries {
            shown.push(Row::Item(*i));
            if self.expanded == Some(*i) {
                let n = self.actions_of(*i);
                shown.extend((0..n).map(|a| Row::Action(*i, a)));
            }
        }
        if apps && !q.trim().is_empty() && !self.dmenu {
            for r in self.action_cands.rank(&q, |_| 0) {
                let Some((i, a)) = self.action_keys.get(r.item) else {
                    continue;
                };
                let row = Row::Action(*i, *a);
                if !shown.contains(&row) {
                    shown.push(row);
                    self.action_marks.insert((*i, *a), r.marks);
                }
            }
        }
        if !self.leads {
            shown.extend((0..self.extra_rows.len()).map(Row::Extra));
        }
        self.shown = shown;
        let rows = self
            .shown
            .iter()
            .filter_map(|r| self.list_row(*r))
            .collect();
        ui.update(self.list, |l| l.set_rows(rows));
    }

    fn modal(&mut self, q: &str) -> (Vec<Extra>, bool) {
        if self.dmenu {
            self.leads = false;
            return (Vec::new(), true);
        }
        self.leads = true;
        let mode = extras::mode(q);
        if !matches!(mode, Mode::Path(_)) {
            self.paths = PathsView::default();
        }
        match mode {
            Mode::Calc(expr) => (self.extras.calc(expr), false),
            Mode::Command { rest, terminal } => (self.extras.command(rest, terminal), false),
            Mode::Windows(rest) => (self.extras.all_windows(rest), false),
            Mode::Path(path) => (self.find_paths(path), false),
            Mode::Apps(text) => {
                let mut rows = self.extras.inline_calc(text);
                if rows.is_empty() {
                    self.leads = false;
                    rows = self.extras.inline_windows(text);
                }
                (rows, true)
            }
        }
    }

    fn actions_of(&self, item: usize) -> usize {
        self.items
            .get(item)
            .and_then(|it| it.entry.as_ref())
            .map_or(0, |e| e.actions.len())
    }

    fn list_row(&self, row: Row) -> Option<ListRow> {
        if let Row::Extra(i) = row {
            let x = self.extra_rows.get(i)?;
            let mut r = ListRow::new(x.name.clone()).marks(x.marks.clone());
            if let Some(d) = &x.detail {
                r = r.detail(d.clone());
            }
            if let Some(icon) = x.icon.clone() {
                r = r.icon(icon);
            }
            return Some(r);
        }
        let it = self.items.get(row.item()?)?;
        let entry = it.entry.as_ref();
        Some(match row {
            Row::Item(_) => {
                let mut r = ListRow::new(it.name.clone());
                if let Some(m) = self.marks.get(&row.item()?) {
                    r = r.marks(m.clone());
                }
                if let Some(d) = &it.detail {
                    r = r.detail(d.clone());
                }
                if let Some(icon) = entry.and_then(|e| e.icon.clone()) {
                    r = r.icon(icon);
                }
                r
            }
            Row::Extra(_) => return None,
            Row::Action(_, a) => {
                let e = entry?;
                let act = e.actions.get(a)?;
                let mut r = ListRow::new(act.name.clone()).detail(e.name.clone());
                if let Some(m) = self.action_marks.get(&(row.item()?, a)) {
                    r = r.marks(m.clone());
                }
                if let Some(icon) = act.icon.clone().or_else(|| e.icon.clone()) {
                    r = r.icon(icon);
                }
                r
            }
        })
    }

    fn selected_row(&self, ui: &Ui) -> Option<usize> {
        ui.get(self.list).and_then(List::value)
    }

    fn expand(&mut self, ui: &mut Ui, open: bool) -> bool {
        let at = self.selected_row(ui);
        let Some(row) = at.and_then(|r| self.shown.get(r).copied()) else {
            return false;
        };
        let target = match (open, row) {
            (true, Row::Item(i)) if self.expanded != Some(i) && self.actions_of(i) > 0 => Some(i),
            (false, r) if r.item().is_some() && self.expanded == r.item() => None,
            _ => return false,
        };
        self.expanded = target;
        self.filter(ui);
        let keep = Row::Item(row.item().unwrap_or_default());
        if let Some(pos) = self.shown.iter().position(|r| *r == keep) {
            ui.update(self.list, |l| l.set_value(Some(pos)));
        }
        true
    }

    fn caret_at_end(&self, ui: &Ui) -> bool {
        ui.get(self.input)
            .is_none_or(|t| t.edit().caret() == t.value().len())
    }

    fn choose(&mut self, ui: &mut Ui, row: Option<usize>) {
        let row = row.or_else(|| self.selected_row(ui));
        if let Some(r) = row.and_then(|r| self.shown.get(r)) {
            *self.outcome.borrow_mut() = match *r {
                Row::Item(i) => Outcome::Chosen(i),
                Row::Action(i, a) => Outcome::Action(i, a),
                Row::Extra(i) => match self.extra_rows.get(i) {
                    Some(x) => Outcome::Act(x.act.clone()),
                    None => Outcome::None,
                },
            };
            ui.quit();
        } else if self.dmenu {
            ui.quit();
        }
    }
}

impl App for Launcher {
    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        let page = self.rows as isize;
        let Some(cmd) = ui.shortcuts().triggered::<Command>(k) else {
            return false;
        };
        let (delta, wrap) = match cmd {
            Command::SelectPrev => (-1, k.key == Key::Tab),
            Command::SelectNext => (1, k.key == Key::Tab),
            Command::PageUp => (-page, false),
            Command::PageDown => (page, false),
            Command::Accept => {
                self.choose(ui, None);
                return true;
            }
            Command::ActionsShow => {
                return !self.dmenu && self.caret_at_end(ui) && self.expand(ui, true);
            }
            Command::ActionsHide => return !self.dmenu && self.expand(ui, false),
        };
        ui.update(self.list, |l| {
            let n = l.len() as isize;
            let before = l.value();
            if n > 0 && wrap {
                let cur = before.unwrap_or(0) as isize;
                l.set_value(Some(((cur + delta).rem_euclid(n)) as usize));
            } else {
                l.move_selection(delta);
            }
            l.value() != before
        });
        true
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::Changed(w) if w == self.input => self.filter(ui),
            Event::Submitted(_) => self.choose(ui, None),
            Event::Activated(w, row) if w == self.list => self.choose(ui, Some(row)),
            Event::Cancel | Event::CloseRequested => ui.quit(),
            _ => {}
        }
    }

    fn start(&mut self, _ui: &mut Ui, waker: rot_ui::Waker) {
        self.waker = Some(waker);
    }

    fn message(&mut self, ui: &mut Ui, msg: rot_ui::Message) {
        if let Ok(found) = msg.downcast::<PathsFound>() {
            self.paths_found(ui, *found);
        }
    }
}

struct Assembled {
    app: Launcher,
    items: Rc<Vec<Item>>,
    outcome: Rc<RefCell<Outcome>>,
}

fn assemble(
    ui: &mut Ui,
    args: &Args,
    loaded: Loaded<config::Config>,
    component: &Component,
    items: Vec<Item>,
    hist: &history::History,
    windows: Vec<extras::Window>,
) -> Assembled {
    let dmenu = args.dmenu;
    let cfg = loaded.value;
    let rows = args.rows.unwrap_or(cfg.launcher.rows);
    let problems = [
        standard::problem_line(&loaded.problems),
        standard::problem_line(&component.unhandled(&rot_ui::standard::Commands::of::<Command>())),
        standard::problem_line(&component.bind(ui, &cfg.keys)),
    ];
    for p in problems.iter().flatten() {
        rot_desktop::notify::problem("rot-launch", "launch.toml has problems", p);
    }
    let root = ui.root();
    ui.set_layout(
        root,
        Layout::column()
            .pad(Space::Sm)
            .gap(Space::Sm)
            .align(Align::Stretch),
    );
    ui.set_themed_look(root, |t| LookOverride {
        edge: Some(Edge::Border),
        border: Some(t.tokens.colors.focused),
        ..LookOverride::default()
    });
    let prompt = args.prompt.clone().unwrap_or_else(|| {
        if dmenu {
            String::new()
        } else {
            "Run application".into()
        }
    });
    let input = ui.add(
        root,
        TextInput::new().placeholder(prompt),
        Layout::default(),
    );
    let list = ui.add(
        root,
        List::new(Vec::new())
            .visible_rows(rows)
            .activate_on_click(true)
            .focusable(false),
        Layout::default(),
    );
    ui.set_focus(Some(input.id()));
    let mut cands = Ranker::default();
    for it in &items {
        match &it.entry {
            Some(e) => cands.add(
                &it.name,
                e.generic_name
                    .iter()
                    .map(String::as_str)
                    .chain(e.keywords.iter().map(String::as_str))
                    .chain(Some(e.program())),
            ),
            None => cands.add(&it.name, []),
        }
    }
    let mut action_cands = Ranker::default();
    let mut action_keys = Vec::new();
    for (i, e) in items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| it.entry.as_ref().map(|e| (i, e)))
    {
        for (a, act) in e.actions.iter().enumerate() {
            action_cands.add(&act.name, [e.name.as_str()]);
            action_keys.push((i, a));
        }
    }
    let uses: Vec<u32> = items
        .iter()
        .map(|it| it.entry.as_ref().map_or(0, |e| hist.count(&e.id)))
        .collect();
    let items = Rc::new(items);
    let outcome = Rc::new(RefCell::new(Outcome::None));
    let mut app = Launcher {
        input,
        list,
        cands,
        marks: HashMap::new(),
        uses,
        items: Rc::clone(&items),
        action_cands,
        action_keys,
        action_marks: HashMap::new(),
        expanded: None,
        shown: Vec::new(),
        extras: Extras::new(windows),
        waker: None,
        paths: PathsView::default(),
        extra_rows: Vec::new(),
        leads: false,
        dmenu,
        rows,
        outcome: Rc::clone(&outcome),
    };
    app.filter(ui);
    Assembled {
        app,
        items,
        outcome,
    }
}

fn run(args: Args) -> Result<i32> {
    let t0 = Instant::now();

    let read = standard::Config::<config::Config>::start(config::SCHEMA, config::MIGRATIONS)?;
    if let Some(focus) = args.preferences.clone() {
        rot_ui::check_display()?;
        rot_ui::run(read, |ui, _, component| {
            let m = ui.theme().metrics;
            (
                WindowSpec::toplevel(
                    "Launcher preferences",
                    "org.rot.Launch",
                    m.dialog_normal as u32,
                    m.dialog_narrow as u32,
                ),
                PrefsHost::build(ui, component, focus),
            )
        })?;
        return Ok(0);
    }
    let hist_path = history::path().ok();

    let dmenu = args.dmenu;
    let scan_hist = hist_path.clone();
    let scan = std::thread::spawn(move || {
        if dmenu {
            let lines: Vec<String> = std::io::stdin()
                .lock()
                .lines()
                .map_while(Result::ok)
                .filter(|l| !l.is_empty())
                .collect();
            return (
                lines
                    .into_iter()
                    .map(|l| Item {
                        name: l,
                        detail: None,
                        entry: None,
                    })
                    .collect::<Vec<_>>(),
                history::History::default(),
                Vec::new(),
            );
        }
        let files = rot_desktop::find_files(&rot_desktop::app_dirs());
        let entries = rot_desktop::load_all(
            files,
            &rot_desktop::locale_keys(&rot_desktop::env_locale()),
            &rot_desktop::current_desktops(),
        );
        let hist = scan_hist
            .as_deref()
            .map(history::History::load)
            .unwrap_or_default();
        let windows = extras::windows_now();
        let items = entries
            .into_iter()
            .map(|e| Item {
                name: e.name.clone(),
                detail: e.generic_name.clone(),
                entry: Some(e),
            })
            .collect();
        (items, hist, windows)
    });

    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let dmenu = args.dmenu;
    if args.bench {
        let (loaded, component) = read.wait();
        let t_cfg = t0.elapsed();
        let tokens = rot_ui::theme::load_tokens_or_builtin();
        let mut ui = Ui::new(&tokens);
        let t_ui = t0.elapsed();
        let (items, hist, windows) = scan
            .join()
            .map_err(|_| anyhow::anyhow!("reading desktop entries failed"))?;
        let t_scan = t0.elapsed();
        let made = assemble(&mut ui, &args, loaded, &component, items, &hist, windows);
        return bench(&mut ui, &made.items, t_cfg, t_ui, t_scan, t0);
    }
    rot_ui::check_display()?;
    let typed = Rc::new(RefCell::new(String::new()));
    let kept: Rc<RefCell<Option<Kept>>> = Rc::new(RefCell::new(None));
    let (slot, typed_in) = (Rc::clone(&kept), Rc::clone(&typed));
    rot_ui::run(read, |ui, loaded, component| {
        let (items, hist, windows) = scan.join().unwrap_or_default();
        let l = loaded.value.launcher.clone();
        let made = assemble(ui, &args, loaded, &component, items, &hist, windows);
        let spec = WindowSpec::layer(
            "Run application",
            LayerSpec {
                namespace: "rot-launch".into(),
                layer: Layer::Overlay,
                anchor: rot_ui::Anchor {
                    top: true,
                    ..Default::default()
                },
                width: Extent::Output {
                    fraction: l.width_fraction,
                    min: l.min_width,
                    max: l.max_width.max(l.min_width),
                },
                height: Extent::Content { max: 4000 },
                margin_top: Extent::Output {
                    fraction: 1.0 / 6.0,
                    min: 0,
                    max: 100_000,
                },
                margin_right: 0,
                margin_bottom: 0,
                margin_left: 0,
                keyboard: KeyboardMode::Exclusive,
                exclusive_zone: -1,
                opaque: true,
            },
        );
        *slot.borrow_mut() = Some(Kept {
            items: made.items,
            outcome: made.outcome,
            hist,
            history_size: l.history_size,
        });
        (
            spec,
            TrackText {
                inner: made.app,
                typed: typed_in,
            },
        )
    })?;

    let Some(kept) = kept.borrow_mut().take() else {
        return Ok(0);
    };
    let (chosen, action) = match &*kept.outcome.borrow() {
        Outcome::Chosen(i) => (Some(*i), None),
        Outcome::Action(i, a) => (Some(*i), Some(*a)),
        Outcome::Act(a) => {
            extras::perform(a)?;
            return Ok(0);
        }
        Outcome::None => (None, None),
    };
    if dmenu {
        let out = match chosen {
            Some(i) => kept
                .items
                .get(i)
                .map(|it| it.name.clone())
                .unwrap_or_default(),
            None if !typed.borrow().is_empty() => typed.borrow().clone(),
            None => return Ok(1),
        };
        let mut so = std::io::stdout().lock();
        writeln!(so, "{out}")?;
        return Ok(0);
    }
    let Some(i) = chosen else { return Ok(0) };
    let Some(e) = kept.items.get(i).and_then(|it| it.entry.as_ref()) else {
        return Ok(0);
    };
    match action.and_then(|a| e.actions.get(a)) {
        Some(a) => rot_desktop::launch::launch_action(e, &a.id, &[])?,
        None => rot_desktop::launch::launch_entry(e, &[])?,
    }
    if let Some(p) = &hist_path {
        let mut h = kept.hist;
        h.bump(&e.id);
        if let Err(err) = h.save(p, kept.history_size) {
            eprintln!("rot-launch: saving {}: {err:#}", p.display());
        }
    }
    Ok(0)
}

struct Kept {
    items: Rc<Vec<Item>>,
    outcome: Rc<RefCell<Outcome>>,
    hist: history::History,
    history_size: usize,
}

struct PrefsHost {
    component: Component,
    focus: Option<String>,
}

impl PrefsHost {
    fn build(ui: &mut Ui, component: Component, focus: Option<String>) -> PrefsHost {
        let root = ui.root();
        ui.set_layout(root, Layout::column().pad(Space::Md));
        PrefsHost { component, focus }
    }
}

impl App for PrefsHost {
    fn start(&mut self, ui: &mut Ui, _waker: rot_ui::Waker) {
        if let Some(e) = self.component.open_preferences(ui, self.focus.as_deref()) {
            eprintln!("rot-launch: {e}");
            ui.quit();
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        if matches!(e, Event::DialogClosed(..) | Event::CloseRequested) {
            ui.quit();
        }
    }
}

struct TrackText {
    inner: Launcher,
    typed: Rc<RefCell<String>>,
}

impl App for TrackText {
    fn start(&mut self, ui: &mut Ui, waker: rot_ui::Waker) {
        self.inner.start(ui, waker);
    }

    fn message(&mut self, ui: &mut Ui, msg: rot_ui::Message) {
        self.inner.message(ui, msg);
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        self.inner.key(ui, k)
    }
    fn event(&mut self, ui: &mut Ui, e: Event) {
        if matches!(e, Event::Changed(_) | Event::Submitted(_)) {
            *self.typed.borrow_mut() = ui
                .get(self.inner.input)
                .map(|t| t.value().to_string())
                .unwrap_or_default();
        }

        if self.inner.dmenu && matches!(e, Event::Cancel | Event::CloseRequested) {
            self.typed.borrow_mut().clear();
        }
        self.inner.event(ui, e);
    }
}

fn bench(
    ui: &mut Ui,
    items: &[Item],
    t_cfg: std::time::Duration,
    t_ui: std::time::Duration,
    t_scan: std::time::Duration,
    t0: Instant,
) -> Result<i32> {
    let w = 600.0;
    let (_, h) = ui.preferred_size(Some(w));
    ui.resize(w, h.ceil(), 1.0);
    let (bw, bh) = ui.buffer_size();
    let mut buf = vec![0u8; (bw * bh * 4) as usize];
    let damage = ui.take_damage();
    let mut p = rot_ui::Painter::new(&mut buf, bw, bh, rot_ui::PixelOrder::Bgra);
    ui.paint(&mut p, damage.rects());
    let total = t0.elapsed();
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    println!("entries        {}", items.len());
    println!("counters       {}", stats::snapshot().report());
    println!("config         {:7.2} ms", ms(t_cfg));
    println!("fonts+theme    {:7.2} ms (cumulative)", ms(t_ui));
    println!(
        "entries ready  {:7.2} ms (cumulative, parallel with fonts)",
        ms(t_scan)
    );
    println!(
        "first frame    {:7.2} ms (cumulative, {bw}x{bh} off-screen)",
        ms(total)
    );
    Ok(0)
}
