//! The controls run on the core's caches: after warm-up every control type
//! repaints (layout and paint) without a single heap allocation, and so
//! does a slider drag that changes the value on every move.

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use rot_base::CountingAlloc;
use rot_core::locale::CivilDate;
use rot_ui::{
    Align, Breadcrumbs, Button, Checkbox, Clock, ComboBox, DateEdit, Icon, Label, LevelMeter,
    LineChart, Menu, MenuItem, MenuPanel, Painter, PixelOrder, Progress, RadioGroup, ScrollBar,
    SearchField, Separator, SidebarStack, Slider, Sparkline, SpinBox, SplitPane, StatusBar, Switch,
    Tabs, TextInput, TimeEdit, Tone, ToolItem, Toolbar, Ui, WidgetId, theme,
};
use rot_ui::{Direction, Layout, Space};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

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

    fn full(&mut self, ui: &mut Ui) -> u64 {
        ui.damage_all();
        self.frame(ui)
    }
}

/// A 640 x 120 window holding one control, built by `add`.
fn one(add: impl FnOnce(&mut Ui, WidgetId)) -> Ui {
    let mut ui = Ui::new(&theme::builtin_tokens());
    let root = ui.root();
    ui.set_layout(root, Layout::column().pad(Space::Md).align(Align::Stretch));
    add(&mut ui, root);
    ui.resize(640.0, 120.0, 1.0);
    ui
}

/// Warm `ui` up, then: a full repaint, a hover over the control and a
/// focused repaint allocate nothing.
fn repaints_free(name: &str, mut ui: Ui, control: WidgetId) {
    let mut screen = Screen::new(&ui);
    for _ in 0..4 {
        screen.full(&mut ui);
    }
    assert_eq!(screen.full(&mut ui), 0, "{name}: full repaint");
    let b = ui.bounds(control).expect("laid out");
    let (x, y) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    ui.pointer_move(x, y);
    screen.frame(&mut ui);
    ui.pointer_move(x + 1.0, y);
    assert_eq!(screen.frame(&mut ui), 0, "{name}: hover");
    ui.set_focus(Some(control));
    screen.frame(&mut ui);
    assert_eq!(screen.full(&mut ui), 0, "{name}: focused repaint");
    assert_eq!(screen.frame(&mut ui), 0, "{name}: idle frame");
}

macro_rules! control {
    ($test:ident, $name:expr, $widget:expr) => {
        #[test]
        fn $test() {
            let mut id = None;
            let ui = one(|ui, root| {
                id = Some(ui.add(root, $widget, Layout::default()).id());
            });
            repaints_free($name, ui, id.expect("added"));
        }
    };
}

control!(label, "label", Label::new("A label"));
control!(button, "button", Button::new("Apply"));
control!(checkbox, "checkbox", Checkbox::new("Option", true));
control!(radio, "radio", RadioGroup::new(["One", "Two", "Three"], 1));
control!(switch, "switch", Switch::new("Wi-Fi", true));
control!(combo, "combo box", ComboBox::new(["One", "Two"], Some(1)));
control!(slider, "slider", Slider::new(0.0, 100.0, 40.0).unit("%"));
control!(
    spinbox,
    "spin box",
    SpinBox::new(0.0, 99.0, 12.0).suffix(" px")
);
control!(
    text_input,
    "text input",
    TextInput::new().with_value("text")
);
control!(separator, "separator", Separator::horizontal());
control!(icon, "icon", Icon::named("folder", 16.0));
control!(
    meter,
    "level meter",
    LevelMeter::new("CPU").show_label(true).show_value(true)
);
control!(
    progress,
    "progress",
    Progress::new().label("Copying 3 of 10")
);
control!(
    toolbar,
    "toolbar",
    Toolbar::new(vec![
        ToolItem::new("a", "Open"),
        ToolItem::new("b", "Save").toggle(true),
    ])
);
control!(
    breadcrumbs,
    "breadcrumbs",
    Breadcrumbs::new(vec!["home".into(), "user".into(), "src".into()])
);
control!(tabs, "tabs", Tabs::new(["One", "Two", "Three"]));
control!(
    sidebar,
    "sidebar stack",
    SidebarStack::new(["General", "Display"])
);
control!(split, "split pane", SplitPane::new(Direction::Row));
control!(scrollbar, "scroll bar", ScrollBar::vertical());
control!(
    date,
    "date edit",
    DateEdit::new(CivilDate::new(2026, 12, 9).expect("a date"))
);
control!(time, "time edit", TimeEdit::new(14, 5).clock(Clock::H24));
control!(spark, "sparkline", {
    let mut s = Sparkline::new(32);
    for i in 0..40 {
        s.push((i % 7) as f32);
    }
    s
});
control!(chart, "line chart", {
    let mut c = LineChart::new(32)
        .series("a", Tone::Normal)
        .series("b", Tone::Warning)
        .labels(true);
    for i in 0..40 {
        c.push_all(&[(i % 7) as f32, (i % 5) as f32]);
    }
    c
});
control!(status, "status bar", {
    let mut s = StatusBar::new();
    s.set_message("Ready", Tone::Normal);
    s.set_field("pos", "Ln 1, Col 1");
    s
});
control!(search, "search field", {
    let mut s = SearchField::new();
    s.set_value("query");
    s
});
control!(menu, "menu panel", {
    let items = vec![
        MenuItem::new("&Open", "open"),
        MenuItem::new("&Wrap", "wrap").checkable(true),
        MenuItem::separator(),
        MenuItem::submenu("&More", Menu::new(vec![MenuItem::new("&Sub", "sub")])),
    ];
    MenuPanel::new(Menu::new(items), false, false)
});

#[test]
fn a_slider_drag_runs_layout_and_paint_without_allocating() {
    let mut id = None;
    let mut ui = one(|ui, root| {
        id = Some(
            ui.add(
                root,
                Slider::new(0.0, 100.0, 10.0).unit(" %"),
                Layout::default().grow(1.0),
            )
            .id(),
        );
    });
    let mut screen = Screen::new(&ui);
    for _ in 0..4 {
        screen.full(&mut ui);
    }
    let b = ui.bounds(id.expect("added")).expect("laid out");
    let y = (b.y0 + b.y1) / 2.0;
    ui.pointer_move(b.x0 + 20.0, y);
    ui.pointer_button(rot_ui::BUTTON_LEFT, true, 1);
    while ui.next_event().is_some() {}
    screen.frame(&mut ui);
    // Every move changes the value, so the label text changes too; warm
    // the label texts of the whole range once, as a first drag would.
    for step in 0..=60 {
        ui.pointer_move(b.x0 + 20.0 + step as f32 * 3.0, y);
        while ui.next_event().is_some() {}
        screen.frame(&mut ui);
    }
    for step in (0..=60).rev() {
        ui.pointer_move(b.x0 + 20.0 + step as f32 * 3.0, y);
        while ui.next_event().is_some() {}
        assert_eq!(screen.frame(&mut ui), 0, "drag step {step}");
    }
    ui.pointer_button(rot_ui::BUTTON_LEFT, false, 2);
}
