//! rot-launch: application launcher on a layer-shell overlay, and a
//! dmenu-compatible chooser (`--dmenu`).

mod config;
mod fuzzy;
mod history;

use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::rc::Rc;
use std::time::Instant;

use anyhow::Result;
use rot_base::stats;
use rot_ui::{
    Align, App, Edge, Event, Extent, Id, Key, KeyPress, KeyboardMode, Layer, LayerSpec, Layout,
    List, ListRow, LookOverride, Space, TextInput, Ui, WindowSpec,
};

use crate::fuzzy::Candidate;

const USAGE: &str = "\
Usage: rot-launch [--dmenu] [--prompt TEXT] [--rows N]

Find and start applications (desktop entries) by typing part of their name.

  --dmenu         Read choices from standard input, one per line; print the
                  chosen line. Exit 1 if nothing was chosen.
  --prompt TEXT   Placeholder text of the search field.
  --rows N        Result rows shown at once (default from launch.toml).
  --bench         Measure start-up without opening a window, then exit.
  -h, --help      Show this help.

Keys: type to filter, Up/Down/Tab/Shift+Tab select, Enter starts, Esc closes.
Configuration: ~/.config/rot/launch.toml (see /usr/share/rot/launch.toml).";

#[derive(Default)]
struct Args {
    dmenu: bool,
    prompt: Option<String>,
    rows: Option<usize>,
    bench: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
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

// ROT-GAP(launch-actions): no desktop actions (`[Desktop Action …]`
// groups) are offered.
/// One choice: shown text, secondary text, what to do when chosen.
struct Item {
    name: String,
    detail: Option<String>,
    entry: Option<rot_desktop::Entry>,
}

enum Outcome {
    None,
    Chosen(usize),
}

struct Launcher {
    input: Id<TextInput>,
    list: Id<List>,
    cands: Vec<Candidate>,
    uses: Vec<u32>,
    items: Rc<Vec<Item>>,
    shown: Vec<usize>,
    dmenu: bool,
    outcome: Rc<RefCell<Outcome>>,
}

impl Launcher {
    /// How often candidate `i` was launched.
    fn uses_of(&self, i: usize) -> u32 {
        self.uses.get(i).copied().unwrap_or(0)
    }

    fn filter(&mut self, ui: &mut Ui) {
        let q = ui
            .get(self.input)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        self.shown = if q.trim().is_empty() {
            let mut v: Vec<usize> = (0..self.cands.len()).collect();
            if !self.dmenu {
                // Most used first; entries are already sorted by name.
                v.sort_by_key(|i| std::cmp::Reverse(self.uses_of(*i)));
            }
            v
        } else {
            fuzzy::rank(&q, &self.cands, |i| self.uses_of(i))
        };
        let rows = self
            .shown
            .iter()
            .filter_map(|i| self.items.get(*i))
            .map(|it| {
                let mut r = ListRow::new(it.name.clone());
                if let Some(d) = &it.detail {
                    r = r.detail(d.clone());
                }
                if let Some(icon) = it.entry.as_ref().and_then(|e| e.icon.clone()) {
                    r = r.icon(icon);
                }
                r
            })
            .collect();
        ui.update(self.list, |l| l.set_rows(rows));
    }

    fn choose(&mut self, ui: &mut Ui, row: Option<usize>) {
        let row = row.or_else(|| ui.get(self.list).and_then(List::value));
        if let Some(i) = row.and_then(|r| self.shown.get(r)) {
            *self.outcome.borrow_mut() = Outcome::Chosen(*i);
            ui.quit();
        } else if self.dmenu {
            // dmenu: Enter with no match returns the typed text.
            ui.quit();
        }
    }
}

impl App for Launcher {
    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        if k.mods.ctrl || k.mods.alt {
            return false;
        }
        let page = 8;
        let delta = match k.key {
            Key::Up => -1,
            Key::Down => 1,
            Key::Tab if k.mods.shift => -1,
            Key::Tab => 1,
            Key::PageUp => -page,
            Key::PageDown => page,
            Key::Enter => {
                self.choose(ui, None);
                return true;
            }
            _ => return false,
        };
        ui.update(self.list, |l| {
            let n = l.len() as isize;
            let before = l.value();
            if n > 0 && k.key == Key::Tab {
                // Tab wraps around; arrows stop at the ends.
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
}

fn run(args: Args) -> Result<i32> {
    let t0 = Instant::now();
    // An invalid launch.toml: start with the defaults and say why (the
    // launcher has no status bar, so as a notification).
    let (cfg, problem) = rot_ui::load_config(config::load, None);
    if let Some(p) = problem {
        rot_desktop::notify::problem(
            "rot-launch",
            "launch.toml is invalid; using the defaults",
            &p,
        );
    }
    let rows = args.rows.unwrap_or(cfg.launcher.rows);
    let hist_path = history::path().ok();
    let t_cfg = t0.elapsed();

    // Desktop entries are read on a second thread while fonts load here.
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
        let items = entries
            .into_iter()
            .map(|e| Item {
                name: e.name.clone(),
                detail: e.generic_name.clone(),
                entry: Some(e),
            })
            .collect();
        (items, hist)
    });

    let tokens = rot_ui::theme::load_tokens_or_builtin();
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let mut ui = Ui::new(&tokens);
    let t_ui = t0.elapsed();
    let (items, hist) = scan
        .join()
        .map_err(|_| anyhow::anyhow!("reading desktop entries failed"))?;
    let t_scan = t0.elapsed();

    let root = ui.root();
    ui.set_layout(
        root,
        Layout::column()
            .pad(Space::Sm)
            .gap(Space::Sm)
            .align(Align::Stretch),
    );
    let accent = tokens.colors.focused;
    ui.set_look(
        root,
        LookOverride {
            edge: Some(Edge::Border),
            border: Some(accent),
            ..LookOverride::default()
        },
    );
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
    let cands: Vec<Candidate> = items
        .iter()
        .map(|it| match &it.entry {
            Some(e) => Candidate::new(
                &e.name,
                e.generic_name
                    .iter()
                    .cloned()
                    .chain(e.keywords.iter().cloned())
                    .chain(Some(e.program().to_string())),
            ),
            None => Candidate::new(&it.name, []),
        })
        .collect();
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
        uses,
        items: Rc::clone(&items),
        shown: Vec::new(),
        dmenu,
        outcome: Rc::clone(&outcome),
    };
    app.filter(&mut ui);

    if args.bench {
        return bench(&mut ui, &items, t_cfg, t_ui, t_scan, t0);
    }
    rot_ui::check_display()?;
    let l = &cfg.launcher;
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
                max: l.max_width,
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
        },
    );
    let typed = Rc::new(RefCell::new(String::new()));
    rot_ui::run(
        spec,
        ui,
        TrackText {
            inner: app,
            typed: Rc::clone(&typed),
        },
    )?;

    let chosen = match *outcome.borrow() {
        Outcome::Chosen(i) => Some(i),
        Outcome::None => None,
    };
    if dmenu {
        let out = match chosen {
            Some(i) => items.get(i).map(|it| it.name.clone()).unwrap_or_default(),
            None if !typed.borrow().is_empty() => typed.borrow().clone(),
            None => return Ok(1),
        };
        let mut so = std::io::stdout().lock();
        writeln!(so, "{out}")?;
        return Ok(0);
    }
    let Some(i) = chosen else { return Ok(0) };
    let Some(e) = items.get(i).and_then(|it| it.entry.as_ref()) else {
        return Ok(0);
    };
    rot_desktop::launch::launch_entry(e, &[])?;
    if let Some(p) = &hist_path {
        let mut h = hist;
        h.bump(&e.id);
        if let Err(err) = h.save(p, l.history_size) {
            eprintln!("rot-launch: saving {}: {err:#}", p.display());
        }
    }
    Ok(0)
}

/// Remembers the typed text for dmenu's "Enter without a match".
struct TrackText {
    inner: Launcher,
    typed: Rc<RefCell<String>>,
}

impl App for TrackText {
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
        // Enter on an empty match list: the dmenu caller gets the text.
        if self.inner.dmenu && matches!(e, Event::Cancel | Event::CloseRequested) {
            self.typed.borrow_mut().clear();
        }
        self.inner.event(ui, e);
    }
}

/// `--bench`: everything up to the first frame, painted off-screen.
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
