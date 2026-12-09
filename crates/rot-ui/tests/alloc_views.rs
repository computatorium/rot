//! The data views run on the core's caches: a repaint allocates nothing, a
//! scroll shapes only the rows that just appeared, icons never resolve on
//! the UI thread, and a caret move in the text editor allocates nothing.

use std::borrow::Cow;
use std::sync::Mutex;
use std::thread::{self, ThreadId};

use rot_base::CountingAlloc;
use rot_base::stats::{self, Stat};

/// A column the user has dragged to `w` logical px.
fn sized(title: &str, w: f32) -> Column {
    Column {
        width: w,
        user_sized: true,
        ..Column::new(title)
    }
}
use rot_ui::{
    Align, Cell, Column, IconGrid, Key, KeyPress, Layout, Painter, PixelOrder, Table, TableModel,
    TextArea, Ui, theme,
};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

/// 10 000 rows whose text the model owns: a cell borrows it.
struct Names {
    names: Vec<String>,
    sizes: Vec<String>,
}

impl Names {
    fn new(n: usize) -> Names {
        Names {
            names: (0..n).map(|i| format!("row {i}")).collect(),
            sizes: (0..n).map(|i| format!("{} KiB", i % 977)).collect(),
        }
    }
}

impl TableModel for Names {
    fn len(&self) -> usize {
        self.names.len()
    }
    fn key(&self, row: usize) -> u64 {
        row as u64 + 1
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        let row = usize::try_from(key.checked_sub(1)?).ok()?;
        (row < self.names.len()).then_some(row)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let text = match column {
            0 => self.names.get(row),
            _ => self.sizes.get(row),
        };
        Cell::text(text.map_or("", String::as_str))
    }
    fn icon(&self, row: usize) -> Option<Cow<'_, str>> {
        (row < self.names.len()).then_some(Cow::Borrowed("text-x-generic"))
    }
}

/// A window of `ui` painted into a buffer the test owns.
struct Screen {
    buf: Vec<u8>,
    w: u32,
    h: u32,
}

impl Screen {
    fn new(ui: &Ui) -> Screen {
        let (w, h) = ui.buffer_size();
        Screen {
            buf: vec![0; (w * h * 4) as usize],
            w,
            h,
        }
    }

    /// Lay out and paint what is damaged; returns the allocations made.
    fn frame(&mut self, ui: &mut Ui) -> u64 {
        let (n, ()) = CountingAlloc::count_in(|| {
            ui.layout();
            let damage = ui.take_damage();
            let mut p = Painter::new(&mut self.buf, self.w, self.h, PixelOrder::Rgba);
            ui.paint(&mut p, damage.rects());
        });
        n
    }

    /// A frame painting everything.
    fn full(&mut self, ui: &mut Ui) -> u64 {
        ui.damage_all();
        self.frame(ui)
    }
}

fn window(build: impl FnOnce(&mut Ui)) -> Ui {
    let mut ui = Ui::new(&theme::builtin_tokens());
    let root = ui.root();
    ui.set_layout(root, Layout::column().align(Align::Stretch));
    build(&mut ui);
    ui.resize(640.0, 400.0, 1.0);
    ui
}

/// What a frame costs by itself: one label, repainted. The paint pass has
/// a fixed cost of its own (the paint pipeline removes it); the views are
/// measured on top of it, so these tests hold whatever it is.
fn frame_overhead() -> u64 {
    let mut ui = window(|ui| {
        let root = ui.root();
        ui.add(root, rot_ui::Label::new("hi"), Layout::default());
    });
    let mut screen = Screen::new(&ui);
    screen.full(&mut ui);
    screen.full(&mut ui);
    screen.full(&mut ui)
}

fn columns() -> Vec<Column> {
    vec![sized("Name", 300.0), sized("Size", 120.0).numeric(true)]
}

#[test]
fn a_10k_row_table_repaints_without_allocating() {
    let mut ui = window(|ui| {
        let root = ui.root();
        ui.add(
            root,
            Table::new(columns(), Names::new(10_000)),
            Layout::default().grow(1.0),
        );
    });
    let base = frame_overhead();
    let mut screen = Screen::new(&ui);
    // Warm-up shapes what is visible.
    screen.full(&mut ui);
    screen.full(&mut ui);
    let shapes = stats::get(Stat::Shape);
    let n = screen.full(&mut ui).saturating_sub(base);
    assert_eq!(n, 0, "a full repaint of the visible rows allocates");
    assert_eq!(stats::get(Stat::Shape), shapes, "and shapes nothing");
}

#[test]
fn scrolling_a_row_shapes_only_the_row_that_appears() {
    let mut ui = window(|ui| {
        let root = ui.root();
        ui.add(
            root,
            Table::new(columns(), Names::new(10_000)),
            Layout::default().grow(1.0),
        );
    });
    let base = frame_overhead();
    let mut screen = Screen::new(&ui);
    screen.full(&mut ui);
    screen.full(&mut ui);
    let row = ui.theme().metrics.control_h;
    ui.pointer_move(40.0, 100.0);
    let before = stats::get(Stat::Shape);
    ui.scroll(0.0, row, 0, 0);
    screen.frame(&mut ui);
    let shaped = stats::get(Stat::Shape) - before;
    assert!(
        (1..=2).contains(&shaped),
        "one new row of two cells shapes at most two texts, not {shaped}"
    );
    // The same view again costs nothing.
    assert_eq!(screen.full(&mut ui).saturating_sub(base), 0);
    // Scrolling back to rows already seen shapes nothing.
    let before = stats::get(Stat::Shape);
    ui.scroll(0.0, -row, 0, 0);
    screen.frame(&mut ui);
    assert_eq!(stats::get(Stat::Shape), before);
}

static RESOLVED_ON: Mutex<Vec<ThreadId>> = Mutex::new(Vec::new());

#[test]
fn an_icon_grid_resolves_nothing_on_the_ui_thread() {
    rot_ui::set_icon_resolver(|_, _| {
        if let Ok(mut v) = RESOLVED_ON.lock() {
            v.push(thread::current().id());
        }
        None
    });
    let mut ui = window(|ui| {
        let root = ui.root();
        ui.add(
            root,
            IconGrid::new(Names::new(500)),
            Layout::default().grow(1.0),
        );
    });
    let mut screen = Screen::new(&ui);
    screen.full(&mut ui);
    let here = thread::current().id();
    let on_ui = RESOLVED_ON
        .lock()
        .map(|v| v.iter().filter(|t| **t == here).count())
        .unwrap_or(0);
    assert_eq!(
        on_ui, 0,
        "the first paint resolved an icon on the UI thread"
    );
}

#[test]
fn text_area_caret_moves_allocate_nothing() {
    let text: String = (0..300)
        .map(|i| format!("line {i} of the document\n"))
        .collect();
    let mut ui = window(|ui| {
        let root = ui.root();
        let mut a = TextArea::new();
        a.set_text(&text);
        let id = ui.add(root, a, Layout::default().grow(1.0));
        ui.set_focus(Some(id.id()));
    });
    let base = frame_overhead();
    let mut screen = Screen::new(&ui);
    screen.full(&mut ui);
    // Settle: move once so the line numbers and the caret line are shaped.
    ui.key(KeyPress::new(Key::Down));
    screen.frame(&mut ui);
    ui.key(KeyPress::new(Key::Up));
    screen.frame(&mut ui);
    let (n, ()) = CountingAlloc::count_in(|| ui.key(KeyPress::new(Key::Down)));
    let painted = screen.frame(&mut ui).saturating_sub(base);
    assert_eq!(painted, 0, "painting after a caret move allocates");
    assert_eq!(n, 0, "handling the key allocates");
}
