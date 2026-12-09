//! A steady-state frame allocates nothing (core plan I5, §4).
//!
//! A 200-node window of labels, buttons, checkboxes, icons, text inputs
//! and a scroll area. After warm-up, a full repaint, a hover change and a
//! checkbox toggle ([`Change::Paint`]) each make **zero** heap allocations
//! in layout and paint. (Table, tree, text area and the other data views
//! are covered by `alloc_views.rs`.)

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use rot_base::CountingAlloc;
use rot_base::stats::{self, Stat};
use rot_text::PixelOrder;
use rot_ui::{Button, Change, Checkbox, Icon, Id, Label, Layout, Painter, Space, TextInput, Ui};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

const W: u32 = 640;
const H: u32 = 480;

struct Scene {
    ui: Ui,
    buf: Vec<u8>,
    buttons: Vec<Id<Button>>,
    check: Id<Checkbox>,
}

fn scene() -> Scene {
    let mut ui = Ui::new(&rot_ui::theme::load_tokens_or_builtin());
    ui.resize(W as f32, H as f32, 1.0);
    let root = ui.root();
    ui.set_layout(root, Layout::column().pad(Space::Md).gap(Space::Sm));
    let mut buttons = Vec::new();
    let mut check = None;
    // 10 rows of 5 widgets, then a scroll area of 30 rows of 3.
    for r in 0..10 {
        let row = ui.add(root, rot_ui::Container::new(), Layout::row().gap(Space::Sm));
        ui.add(row, Label::new(format!("Row {r}")), Layout::default());
        buttons.push(ui.add(row, Button::new(format!("Go {r}")), Layout::default()));
        let c = ui.add(
            row,
            Checkbox::new(format!("Option {r}"), false),
            Layout::default(),
        );
        check.get_or_insert(c);
        ui.add(row, Icon::named("folder", 16.0), Layout::default());
        ui.add(
            row,
            TextInput::new().with_value(format!("value {r}")),
            Layout::default().grow(1.0),
        );
    }
    let scroll = ui.add(root, rot_ui::Container::new(), Layout::scroll());
    for r in 0..30 {
        let row = ui.add(
            scroll,
            rot_ui::Container::new(),
            Layout::row().gap(Space::Sm),
        );
        ui.add(
            row,
            Label::new(format!("Scrolled item {r}")),
            Layout::default(),
        );
        ui.add(row, Button::new("Open"), Layout::default());
        ui.add(row, Checkbox::new("Pick", r % 2 == 0), Layout::default());
    }
    Scene {
        ui,
        buf: vec![0; (W * H * 4) as usize],
        buttons,
        check: check.expect("a checkbox"),
    }
}

impl Scene {
    /// Lay out and repaint whatever is damaged; the allocations it made.
    fn frame(&mut self) -> u64 {
        let Scene { ui, buf, .. } = self;
        let (n, ()) = CountingAlloc::count_in(|| {
            let damage = ui.take_damage();
            let mut p = Painter::new(buf, W, H, PixelOrder::Bgra);
            ui.paint(&mut p, damage.rects());
        });
        n
    }
}

#[test]
fn a_steady_state_frame_allocates_nothing() {
    let mut s = scene();
    assert!(
        s.ui.get(s.check).is_some() && s.ui.children(s.ui.root()).len() > 10,
        "the scene is built"
    );
    // Warm-up: shaping, glyph masks and caches fill; then settle.
    for _ in 0..3 {
        s.ui.damage_all();
        s.frame();
    }

    // Full repaint.
    s.ui.damage_all();
    let before = stats::get(Stat::NodePaint);
    assert_eq!(s.frame(), 0, "full repaint");
    assert!(
        stats::get(Stat::NodePaint) > before + 100,
        "it painted the nodes"
    );

    // Hover moves from one button to another.
    let spots: Vec<_> = s
        .buttons
        .iter()
        .map(|b| s.ui.bounds(*b).expect("laid out"))
        .collect();
    for pair in spots.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        s.ui.pointer_move(a.x0 + 2.0, a.y0 + 2.0);
        s.frame();
        s.ui.pointer_move(b.x0 + 2.0, b.y0 + 2.0);
        assert_eq!(s.frame(), 0, "hover change");
    }

    // A checkbox toggles (repaint only). The first time it is checked its
    // mark is rasterized once; that is warm-up, not steady state.
    let check = s.check;
    let toggle = |s: &mut Scene| {
        s.ui.update(check, |c| {
            let on = !c.value();
            c.set_value(on);
            Change::Paint
        });
    };
    toggle(&mut s);
    s.frame();
    for _ in 0..4 {
        toggle(&mut s);
        assert_eq!(s.frame(), 0, "checkbox toggle");
    }

    // Nothing is damaged: the frame is empty and free.
    assert_eq!(s.frame(), 0, "idle frame");
}
