//! Headless tests of the tree: exact pixel values from real paint passes
//! (no image snapshots), damage, focus and input routing.

use super::*;
use crate::geom::{line_px, snap};

pub(crate) struct Frame {
    pub(crate) buf: Vec<u8>,
    w: u32,
    h: u32,
}

impl Frame {
    pub(crate) fn new(ui: &Ui) -> Frame {
        let (w, h) = ui.buffer_size();
        Frame {
            buf: vec![0; (w * h * 4) as usize],
            w,
            h,
        }
    }
    /// Paint the pending damage; returns it.
    pub(crate) fn paint(&mut self, ui: &mut Ui) -> Vec<PxRect> {
        let d = ui.take_damage();
        let mut p = Painter::new(&mut self.buf, self.w, self.h, PixelOrder::Rgba);
        ui.paint(&mut p, d.rects());
        d.rects().to_vec()
    }
    pub(crate) fn px(&self, x: i32, y: i32) -> Rgba {
        read_pixel(&self.buf, self.w, PixelOrder::Rgba, x as u32, y as u32)
    }
}

pub(crate) fn ui_with<F: FnOnce(&mut Ui)>(w: f32, h: f32, scale: f32, build: F) -> Ui {
    let mut ui = Ui::new(&theme::builtin_tokens());
    let root = ui.root();
    ui.set_layout(
        root,
        Layout::column()
            .pad(Space::Md)
            .gap(Space::Sm)
            .align(Align::Start),
    );
    build(&mut ui);
    ui.resize(w, h, scale);
    ui
}

pub(crate) fn px_of(ui: &Ui, id: impl Into<WidgetId>) -> PxRect {
    snap(ui.bounds(id).expect("laid out"), ui.scale())
}

#[test]
fn button_bevel_fill_and_background_are_exact() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut b = None;
        let mut ui = ui_with(200.0, 100.0, scale, |ui| {
            let r = ui.root();
            b = Some(ui.add(r, Button::new("OK"), Layout::default()));
        });
        let b = b.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let r = px_of(&ui, b);
        let bw = line_px(1.0, scale);
        assert_eq!(f.px(r.x0, r.y0), c.bevel_light, "scale {scale}");
        assert_eq!(f.px(r.x0 + bw - 1, r.y0 + r.h() / 2), c.bevel_light);
        assert_eq!(f.px(r.x1 - 1, r.y1 - 1), c.bevel_dark);
        assert_eq!(f.px(r.x1 - bw, r.y0 + r.h() / 2), c.bevel_dark);
        // Inside the bevel, in the left padding (no glyphs there).
        assert_eq!(f.px(r.x0 + bw, r.y0 + r.h() / 2), c.raised);
        assert_eq!(f.px(r.x0 + bw + 1, r.y0 + bw), c.raised);
        // Window background just outside.
        assert_eq!(f.px(r.x0 - 1, r.y0), c.background);
        assert_eq!(f.px(r.x1, r.y1), c.background);
        assert_eq!(f.px(0, 0), c.background);
        // Control height is whole pixels of the density token.
        let m = ui.theme().metrics;
        assert_eq!(r.h(), crate::geom::px(m.control_h, scale));
    }
}

#[test]
fn focus_ring_uses_the_accent_and_pressed_recesses() {
    let mut b = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        b = Some(ui.add(r, Button::new("Go"), Layout::default()));
    });
    let b = b.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let c = ui.theme().tokens.colors.clone();
    let r = px_of(&ui, b);
    ui.key(KeyPress::new(Key::Tab));
    assert_eq!(ui.focused(), Some(b.id()));
    f.paint(&mut ui);
    assert_eq!(f.px(r.x0 + 1, r.y0 + 1), c.focused);
    assert_eq!(f.px(r.x0 + 1, r.y1 - 2), c.focused);
    assert_eq!(f.px(r.x0, r.y0), c.bevel_light);
    // Unfocused window: no ring.
    ui.set_window_focused(false);
    f.paint(&mut ui);
    assert_eq!(f.px(r.x0 + 1, r.y0 + 1), c.raised);
    // Press: bevel recessed (dark top-left).
    ui.pointer_move((r.x0 + 5) as f32, (r.y0 + 5) as f32);
    ui.pointer_button(BUTTON_LEFT, true, 10);
    f.paint(&mut ui);
    assert_eq!(f.px(r.x0, r.y0), c.bevel_dark);
    assert_eq!(f.px(r.x1 - 1, r.y1 - 1), c.bevel_light);
    ui.pointer_button(BUTTON_LEFT, false, 20);
    assert_eq!(ui.next_event(), Some(Event::Clicked(b.id())));
    f.paint(&mut ui);
    assert_eq!(f.px(r.x0, r.y0), c.bevel_light);
}

#[test]
fn nothing_is_damaged_without_change_and_hover_damages_one_widget() {
    let (mut a, mut b) = (None, None);
    let mut ui = ui_with(300.0, 200.0, 1.5, |ui| {
        let r = ui.root();
        a = Some(ui.add(r, Button::new("A"), Layout::default()));
        b = Some(ui.add(r, Button::new("B"), Layout::default()));
    });
    let mut f = Frame::new(&ui);
    let first = f.paint(&mut ui);
    assert_eq!(first, vec![PxRect::new(0, 0, 450, 300)]);
    assert!(!ui.has_damage());
    assert!(f.paint(&mut ui).is_empty(), "no damage, no paint");
    let rb = px_of(&ui, b.unwrap());
    ui.pointer_move(rb.x0 as f32 / 1.5 + 2.0, rb.y0 as f32 / 1.5 + 2.0);
    let d = f.paint(&mut ui);
    assert_eq!(d, vec![rb], "hover repaints exactly the hovered button");
    let _ = a;
}

#[test]
fn flex_rows_tile_without_gaps_at_fractional_scale() {
    let colors = [
        Rgba::rgb(255, 0, 0),
        Rgba::rgb(0, 255, 0),
        Rgba::rgb(0, 0, 255),
    ];
    for scale in [1.0, 1.25, 1.33, 1.5, 1.75, 2.25] {
        let mut row = None;
        let mut ui = ui_with(101.3, 40.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column());
            let rw = ui.add(
                r,
                Container::new(),
                Layout::row().grow(1.0).align(Align::Stretch),
            );
            for (i, c) in colors.iter().enumerate() {
                let id = ui.add(
                    rw,
                    Container::new(),
                    Layout::default().grow(1.0 + i as f32 * 0.37),
                );
                ui.set_look(
                    id,
                    LookOverride {
                        bg: Some(Some(*c)),
                        ..LookOverride::default()
                    },
                );
            }
            row = Some(rw);
        });
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let y = f.h as i32 / 2;
        for x in 0..f.w as i32 {
            let p = f.px(x, y);
            assert!(
                colors.contains(&p),
                "gap/background at x={x} scale {scale}: {p:?}"
            );
        }
        let _ = row;
    }
}

#[test]
fn separator_is_one_physical_line_per_logical_pixel() {
    for (scale, want) in [(1.0, 1), (1.25, 1), (2.0, 2)] {
        let mut s = None;
        let mut ui = ui_with(100.0, 50.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().pad(Space::Md).align(Align::Stretch));
            s = Some(ui.add(r, Separator::horizontal(), Layout::default().height(9.0)));
        });
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let r = px_of(&ui, s.unwrap());
        let x = (r.x0 + r.x1) / 2;
        let lines: Vec<i32> = (r.y0..r.y1)
            .filter(|y| f.px(x, *y) == c.separator)
            .collect();
        assert_eq!(lines.len(), want, "scale {scale}");
        assert!(lines.windows(2).all(|w| w[1] == w[0] + 1), "contiguous");
        assert_eq!(f.px(r.x0, lines[0]), c.separator, "full width");
        assert_eq!(f.px(r.x1 - 1, lines[0]), c.separator);
    }
}

#[test]
fn checkbox_toggles_by_click_and_space() {
    let mut cb = None;
    let mut ui = ui_with(200.0, 60.0, 1.0, |ui| {
        let r = ui.root();
        cb = Some(ui.add(r, Checkbox::new("Wrap", false), Layout::default()));
    });
    let cb = cb.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let r = px_of(&ui, cb);
    let c = ui.theme().tokens.colors.clone();
    // Recessed box: dark top-left edge.
    let bs = crate::geom::px((ui.theme().metrics.control_h * 0.55).round(), 1.0);
    let by = r.y0 + (r.h() - bs) / 2;
    assert_eq!(f.px(r.x0, by), c.bevel_dark);
    let inside = |f: &Frame| {
        (by + 2..by + bs - 2)
            .flat_map(|y| (r.x0 + 2..r.x0 + bs - 2).map(move |x| (x, y)))
            .filter(|(x, y)| f.px(*x, *y) != c.sunken)
            .count()
    };
    assert_eq!(inside(&f), 0, "unchecked box is empty");
    ui.pointer_move(r.x0 as f32 + 3.0, r.y0 as f32 + 3.0);
    ui.pointer_button(BUTTON_LEFT, true, 0);
    ui.pointer_button(BUTTON_LEFT, false, 5);
    assert_eq!(ui.next_event(), Some(Event::Toggled(cb.id(), true)));
    // Move away so the hover tint does not hide the check mark test.
    ui.pointer_move(190.0, 55.0);
    f.paint(&mut ui);
    assert!(inside(&f) > 4, "check mark drawn");
    ui.key(KeyPress::new(Key::Space));
    assert_eq!(ui.next_event(), Some(Event::Toggled(cb.id(), false)));
    assert!(!ui.get(cb).unwrap().value());
}

fn typed(ui: &mut Ui, s: &str) {
    for ch in s.chars() {
        ui.key(KeyPress::text(&ch.to_string()));
    }
}

fn ctrl(c: char) -> KeyPress {
    KeyPress::new(Key::Char(c)).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    })
}

#[test]
fn text_input_editing_clipboard_and_selection_paint() {
    let mut ti = None;
    let mut ui = ui_with(300.0, 60.0, 1.0, |ui| {
        let r = ui.root();
        ti = Some(ui.add(
            r,
            TextInput::new().placeholder("Search"),
            Layout::default().width(260.0),
        ));
    });
    let ti = ti.unwrap();
    ui.set_focus(Some(ti.id()));
    typed(&mut ui, "hello wörld");
    assert_eq!(ui.get(ti).unwrap().value(), "hello wörld");
    assert!(matches!(ui.next_event(), Some(Event::Changed(_))));
    ui.key(KeyPress::new(Key::Backspace).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    assert_eq!(ui.get(ti).unwrap().value(), "hello ");
    ui.key(ctrl('a'));
    ui.key(ctrl('c'));
    let reqs = ui.take_requests();
    assert!(reqs.contains(&Request::SetPrimary("hello ".into())));
    assert!(reqs.contains(&Request::SetClipboard("hello ".into())));
    // Paint with everything selected: inverted (selection colour) fill.
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let c = ui.theme().tokens.colors.clone();
    let r = px_of(&ui, ti);
    let sel = (r.y0..r.y1)
        .flat_map(|y| (r.x0..r.x1).map(move |x| (x, y)))
        .filter(|(x, y)| f.px(*x, *y) == c.selection)
        .count();
    assert!(sel > 100, "selection highlight painted ({sel} px)");
    // Typing replaces the selection; Ctrl+V asks the platform to paste.
    typed(&mut ui, "x");
    assert_eq!(ui.get(ti).unwrap().value(), "x");
    ui.key(ctrl('v'));
    assert_eq!(
        ui.take_requests(),
        vec![Request::Paste {
            target: ti.id(),
            primary: false
        }]
    );
    ui.paste(ti.id(), "y\nz".into());
    assert_eq!(
        ui.get(ti).unwrap().value(),
        "xy z",
        "single line: newline → space"
    );
    ui.key(KeyPress::new(Key::Enter));
    let evs: Vec<_> = std::iter::from_fn(|| ui.next_event()).collect();
    assert!(evs.contains(&Event::Submitted(ti.id())));
    // IME: preedit is shown but not committed; commit inserts.
    ui.ime_input(Input::Preedit {
        text: "にほ".into(),
        cursor: Some((6, 6)),
    });
    assert_eq!(ui.get(ti).unwrap().value(), "xy z");
    ui.ime_input(Input::Commit("日本".into()));
    assert_eq!(ui.get(ti).unwrap().value(), "xy z日本");
    assert!(ui.ime().is_some());
}

#[test]
fn list_keyboard_selection_virtualization_and_paint() {
    let mut l = None;
    let mut ui = ui_with(300.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().pad(Space::Md).align(Align::Stretch));
        let rows = (0..1000)
            .map(|i| ListRow::new(format!("row {i}")))
            .collect();
        l = Some(ui.add(r, List::new(rows).visible_rows(4), Layout::default()));
    });
    let l = l.unwrap();
    ui.set_focus(Some(l.id()));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let c = ui.theme().tokens.colors.clone();
    let r = px_of(&ui, l);
    let rh = crate::geom::px(ui.theme().metrics.control_h, 1.0);
    // Row 0 selected: inverted; row 1 plain surface (sample the far right,
    // left of the scroll indicator, where no text is).
    let x = r.x1 - 10;
    assert_eq!(f.px(x, r.y0 + 1), c.selection);
    assert_eq!(f.px(x, r.y0 + rh + 1), c.surface);
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(ui.next_event(), Some(Event::SelectionChanged(l.id(), 1)));
    f.paint(&mut ui);
    assert_eq!(f.px(x, r.y0 + 1), c.surface);
    assert_eq!(f.px(x, r.y0 + rh + 1), c.selection);
    ui.key(KeyPress::new(Key::End));
    assert_eq!(ui.get(l).unwrap().value(), Some(999));
    f.paint(&mut ui);
    // Last row scrolled into view at the bottom.
    assert_eq!(f.px(x, r.y1 - 2), c.selection);
    ui.key(KeyPress::new(Key::Enter));
    let evs: Vec<_> = std::iter::from_fn(|| ui.next_event()).collect();
    assert!(evs.contains(&Event::Activated(l.id(), 999)));
    // Only visible rows are exported (virtualized).
    let tree = ui.access_tree();
    let list = tree.iter().find(|n| n.id == l.id()).unwrap();
    assert!(list.access.items.len() <= 5);
    // Wheel: 120 = 3 rows.
    ui.key(KeyPress::new(Key::Home));
    ui.pointer_move(r.x0 as f32 + 5.0, r.y0 as f32 + 5.0);
    ui.scroll(0.0, 15.0, 0, 120);
    f.paint(&mut ui);
    assert_eq!(f.px(x, r.y0 + 1), c.surface, "row 0 scrolled out");
}

#[test]
fn tab_cycles_focus_and_escape_cancels() {
    let (mut a, mut b, mut t) = (None, None, None);
    let mut ui = ui_with(300.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        a = Some(ui.add(r, Button::new("A"), Layout::default()).id());
        ui.add(r, Label::new("not focusable"), Layout::default());
        t = Some(ui.add(r, TextInput::new(), Layout::default()).id());
        b = Some(ui.add(r, Button::new("B"), Layout::default()).id());
    });
    let shift_tab = KeyPress::new(Key::Tab).with_mods(Mods {
        shift: true,
        ..Mods::default()
    });
    ui.key(KeyPress::new(Key::Tab));
    assert_eq!(ui.focused(), a);
    ui.key(KeyPress::new(Key::Tab));
    assert_eq!(ui.focused(), t);
    ui.key(KeyPress::new(Key::Tab));
    assert_eq!(ui.focused(), b);
    ui.key(KeyPress::new(Key::Tab));
    assert_eq!(ui.focused(), a, "wraps");
    ui.key(shift_tab);
    assert_eq!(ui.focused(), b);
    while ui.next_event().is_some() {}
    ui.key(KeyPress::new(Key::Escape));
    assert_eq!(ui.next_event(), Some(Event::Cancel));
    ui.key(KeyPress::new(Key::F(5)));
    assert_eq!(ui.next_event(), Some(Event::Key(KeyPress::new(Key::F(5)))));
}

#[test]
fn live_theme_change_repaints_everything_with_new_tokens() {
    let mut ui = ui_with(100.0, 50.0, 1.0, |_| {});
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let o = rot_theme::Overrides {
        mode: Some(rot_theme::ModeSetting::Light),
        ..rot_theme::Overrides::default()
    };
    let p =
        rot_theme::Palette::from_toml(include_str!("../../../themes/palettes/rot.toml")).unwrap();
    let light = rot_theme::Tokens::resolve_auto(&p, true, &o).unwrap();
    ui.set_tokens(&light);
    let d = f.paint(&mut ui);
    assert_eq!(d, vec![PxRect::new(0, 0, 100, 50)]);
    assert_eq!(f.px(50, 2), light.colors.background);
}

#[test]
fn app_style_and_instance_overrides_change_looks_not_behaviour() {
    let mut b = None;
    let mut ui = ui_with(200.0, 80.0, 1.0, |ui| {
        let r = ui.root();
        b = Some(ui.add(r, Button::new("Flat"), Layout::default()));
    });
    let pink = Rgba::rgb(250, 10, 200);
    ui.set_app_style(move |t| {
        t.button.edge = Edge::Flat;
        t.button.bg = Some(pink);
        t.button.bg_hover = Some(pink);
    });
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let r = px_of(&ui, b.unwrap());
    assert_eq!(f.px(r.x0, r.y0), pink, "no bevel, app colour");
    let blue = Rgba::rgb(0, 0, 250);
    ui.set_look(
        b.unwrap(),
        LookOverride {
            bg: Some(Some(blue)),
            ..LookOverride::default()
        },
    );
    f.paint(&mut ui);
    assert_eq!(f.px(r.x0, r.y0), blue);
    ui.key(KeyPress::new(Key::Tab));
    ui.key(KeyPress::new(Key::Enter));
    assert_eq!(ui.next_event(), Some(Event::Clicked(b.unwrap().id())));
}

#[test]
fn rtl_mirrors_row_layout() {
    let (mut a, mut row) = (None, None);
    let mut ui = ui_with(200.0, 50.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Stretch));
        let rw = ui.add(r, Container::new(), Layout::row());
        a = Some(ui.add(rw, Button::new("First"), Layout::default()));
        ui.add(rw, Button::new("Second"), Layout::default());
        row = Some(rw);
    });
    ui.layout();
    let ltr = ui.bounds(a.unwrap()).unwrap();
    assert_eq!(ltr.x0, 0.0);
    ui.set_rtl(true);
    ui.layout();
    let rtl = ui.bounds(a.unwrap()).unwrap();
    assert_eq!(rtl.x1, 200.0);
    assert_eq!(rtl.w(), ltr.w());
    let _ = row;
}

#[test]
fn scroll_area_clips_and_scrolls_children() {
    let mut first = None;
    let mut area = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Stretch));
        let s = ui.add(r, Container::new(), Layout::scroll());
        for i in 0..10 {
            let b = ui.add(s, Button::new(format!("b{i}")), Layout::default());
            if i == 0 {
                first = Some(b);
            }
        }
        area = Some(s);
    });
    ui.layout();
    let b0 = ui.bounds(first.unwrap()).unwrap();
    ui.pointer_move(50.0, 50.0);
    ui.scroll(0.0, 40.0, 0, 0);
    ui.layout();
    let b1 = ui.bounds(first.unwrap()).unwrap();
    assert_eq!(b1.y0, b0.y0 - 40.0);
    // Focusing the last button scrolls it into view.
    let last = *ui.children(area.unwrap()).last().unwrap();
    ui.set_focus(Some(last));
    ui.layout();
    let bl = ui.bounds(last).unwrap();
    assert!(bl.y1 <= 100.0 + 1e-3 && bl.y0 >= 0.0, "{bl:?}");
}

#[test]
fn tab_reaches_controls_scrolled_out_of_view() {
    let mut area = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Stretch));
        let s = ui.add(r, Container::new(), Layout::scroll());
        for i in 0..10 {
            ui.add(s, Button::new(format!("b{i}")), Layout::default());
        }
        area = Some(s);
    });
    ui.layout();
    let kids = ui.children(area.unwrap()).to_vec();
    for _ in 0..kids.len() {
        ui.key(KeyPress::new(Key::Tab));
    }
    let last = *kids.last().unwrap();
    assert_eq!(ui.focused(), Some(last));
    ui.layout();
    let bl = ui.bounds(last).unwrap();
    assert!(
        bl.y1 <= 100.0 + 1e-3 && bl.y0 >= 0.0,
        "scrolled into view: {bl:?}"
    );
}

// ── popups, menus, shortcuts, scrollbars, inputs ────────────────────────

fn take_popups(ui: &mut Ui) -> Vec<(WidgetId, PopupSpec)> {
    ui.take_surface_requests()
        .into_iter()
        .filter_map(|r| match r {
            SurfaceRequest::OpenPopup { owner, spec } => Some((owner, spec)),
            _ => None,
        })
        .collect()
}

fn file_menu() -> Menu {
    Menu::new(vec![
        MenuItem::new("&New", "file.new"),
        MenuItem::new("&Open", "file.open"),
        MenuItem::separator(),
        MenuItem::new("&Wrap", "view.wrap").checkable(false),
    ])
}

fn alt(c: char) -> KeyPress {
    KeyPress::new(Key::Char(c)).with_mods(Mods {
        alt: true,
        ..Mods::default()
    })
}

#[test]
fn menu_item_highlight_is_the_selection_colour_exactly() {
    for scale in [1.0, 1.5, 2.0] {
        let mut panel = None;
        let mut ui = ui_with(240.0, 200.0, scale, |ui| {
            let r = ui.root();
            panel = Some(ui.add(
                r,
                MenuPanel::new(file_menu(), false, false),
                Layout::default(),
            ));
        });
        let panel = panel.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let th = ui.theme().clone();
        let (menu, m) = (th.menu.clone(), th.metrics);
        let b = ui.bounds(panel).unwrap();
        let bw = line_px(m.border, scale);
        let row_y = |i: usize| b.y0 + m.border + m.control_h * i as f32 + m.control_h / 2.0;
        let r = px_of(&ui, panel);
        let x = r.x0 + bw + 1;
        let ymid = |i: usize| crate::geom::px(row_y(i), scale);
        // Nothing hovered: every row is the panel background; the frame is
        // the border colour.
        assert_eq!(f.px(x, ymid(0)), menu.bg.unwrap(), "scale {scale}");
        assert_eq!(f.px(r.x0, r.y0), menu.border);
        assert_eq!(f.px(r.x1 - 1, r.y1 - 1), menu.border);
        // Hover the second item: it inverts, the first does not.
        ui.pointer_move(b.x0 + 3.0, row_y(1));
        f.paint(&mut ui);
        assert_eq!(f.px(x, ymid(1)), menu.selection, "scale {scale}");
        assert_eq!(f.px(r.x1 - bw - 1, ymid(1)), menu.selection);
        assert_eq!(f.px(x, ymid(0)), menu.bg.unwrap());
        // The highlight stops inside the frame.
        assert_eq!(f.px(r.x0, ymid(1)), menu.border);
        // Moving the pointer to the separator clears the highlight.
        ui.pointer_move(b.x0 + 3.0, b.y0 + m.border + m.control_h * 2.0 + m.sm / 2.0);
        f.paint(&mut ui);
        assert_eq!(f.px(x, ymid(1)), menu.bg.unwrap());
        assert_eq!(f.px(x, ymid(0)), menu.bg.unwrap());
    }
}

#[test]
fn menu_panel_keyboard_reports_choices_to_the_platform() {
    let mut panel = None;
    let mut ui = ui_with(240.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        panel = Some(ui.add(
            r,
            MenuPanel::new(file_menu(), false, true),
            Layout::default(),
        ));
    });
    ui.set_focus(Some(panel.unwrap().id()));
    ui.key(KeyPress::new(Key::Down));
    ui.key(KeyPress::new(Key::Down));
    ui.key(KeyPress::new(Key::Enter));
    let got: Vec<_> = ui.take_surface_requests();
    assert!(
        matches!(&got[..], [SurfaceRequest::PopupResult(PopupResult::Chosen(p))] if p == &[1]),
        "Down, Down, Enter chooses the second item"
    );
    ui.key(KeyPress::new(Key::Escape));
    let got = ui.take_surface_requests();
    assert!(matches!(
        &got[..],
        [SurfaceRequest::PopupResult(PopupResult::Dismissed)]
    ));
    assert_eq!(ui.next_event(), None, "a menu uses Esc itself");
    ui.key(KeyPress::new(Key::Right));
    let got = ui.take_surface_requests();
    assert!(matches!(
        &got[..],
        [SurfaceRequest::PopupResult(PopupResult::Navigate(1))]
    ));
}

#[test]
fn menu_bar_opens_by_f10_and_alt_mnemonic_and_reports_commands() {
    let mut bar = None;
    let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column());
        bar = Some(ui.add(
            r,
            MenuBar::new(vec![
                ("&File".into(), file_menu()),
                (
                    "&Edit".into(),
                    Menu::new(vec![MenuItem::new("Undo", "edit.undo")]),
                ),
            ]),
            Layout::default(),
        ));
    });
    let bar = bar.unwrap();
    ui.bind_shortcut("file.new", "Ctrl+N", Scope::Global)
        .unwrap();
    ui.key(KeyPress::new(Key::F(10)));
    let mut ps = take_popups(&mut ui);
    assert_eq!(ps.len(), 1);
    let (owner, spec) = ps.pop().unwrap();
    assert_eq!(owner, bar.id());
    assert!(spec.grab);
    // The popup hangs under the "File" title, left-aligned, growing down.
    let b = ui.bounds(bar).unwrap();
    assert_eq!(spec.anchor_rect.y1, b.y1);
    assert_eq!(spec.anchor_rect.x0, b.x0);
    assert_eq!(
        (spec.anchor, spec.gravity),
        (Side::BottomLeft, Side::BottomRight)
    );
    // Alt+E opens the second menu.
    ui.key(alt('e'));
    let ps = take_popups(&mut ui);
    assert_eq!(ps.len(), 1);
    assert!(
        ps[0].1.anchor_rect.x0 > b.x0,
        "second title is further right"
    );
    // Choosing File > Wrap toggles the check and emits the command.
    ui.key(KeyPress::new(Key::F(10)));
    take_popups(&mut ui);
    ui.popup_result(bar.id(), PopupResult::Chosen(vec![3]));
    assert_eq!(ui.next_event(), Some(Event::Command("view.wrap".into())));
    assert_eq!(ui.get(bar).unwrap().is_checked("view.wrap"), Some(true));
    // Navigate moves to the neighbouring menu.
    ui.key(KeyPress::new(Key::F(10)));
    take_popups(&mut ui);
    ui.popup_result(bar.id(), PopupResult::Navigate(1));
    assert_eq!(ui.get(bar).unwrap().open_menu(), Some(1));
    assert_eq!(take_popups(&mut ui).len(), 1);
    ui.popup_result(bar.id(), PopupResult::Dismissed);
    assert_eq!(ui.get(bar).unwrap().open_menu(), None);
}

#[test]
fn context_menu_opens_on_right_click_and_the_menu_key() {
    let (mut cm, mut btn) = (None, None);
    let mut ui = ui_with(300.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        let c = ui.add(r, ContextMenu::new(file_menu()), Layout::column().grow(1.0));
        btn = Some(ui.add(c, Button::new("Target"), Layout::default()));
        cm = Some(c);
    });
    let (cm, btn) = (cm.unwrap(), btn.unwrap());
    ui.layout();
    let b = ui.bounds(btn).unwrap();
    ui.pointer_move(b.x0 + 4.0, b.y0 + 4.0);
    ui.pointer_button(BUTTON_RIGHT, true, 1);
    ui.pointer_button(BUTTON_RIGHT, false, 2);
    let ps = take_popups(&mut ui);
    assert_eq!(
        ps.len(),
        1,
        "a right click on a child reaches the container"
    );
    assert_eq!(ps[0].0, cm.id());
    assert_eq!(ps[0].1.anchor_rect.x0, (b.x0 + 4.0).floor());
    // The Menu key with the focus on the child.
    ui.set_focus(Some(btn.id()));
    ui.key(KeyPress::new(Key::Menu));
    assert_eq!(take_popups(&mut ui).len(), 1);
    // A left click does not open it.
    ui.pointer_button(BUTTON_LEFT, true, 3);
    ui.pointer_button(BUTTON_LEFT, false, 4);
    assert!(take_popups(&mut ui).is_empty());
    ui.popup_result(cm.id(), PopupResult::Chosen(vec![0]));
    let evs: Vec<Event> = std::iter::from_fn(|| ui.next_event()).collect();
    assert!(evs.contains(&Event::Command("file.new".into())), "{evs:?}");
}

#[test]
fn global_shortcuts_precede_the_focused_widget_and_focused_ones_follow_it() {
    let mut field = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        field = Some(ui.add(r, TextInput::new().with_value("abc"), Layout::default()));
    });
    let field = field.unwrap();
    ui.bind_shortcut("app.copy-all", "Ctrl+C", Scope::Global)
        .unwrap();
    ui.bind_shortcut("app.rename", "F2", Scope::Focused)
        .unwrap();
    assert!(
        ui.bind_shortcut("app.other", "Ctrl+C", Scope::Global)
            .is_err()
    );
    ui.set_focus(Some(field.id()));
    ui.key(ctrl('a'));
    ui.take_requests(); // selecting offers the primary selection
    ui.key(ctrl('c'));
    assert_eq!(ui.next_event(), Some(Event::Command("app.copy-all".into())));
    assert!(
        ui.take_requests().is_empty(),
        "the field never saw Ctrl+C: no clipboard request"
    );
    // F2 is not used by the text field, so the focused-scope binding fires.
    ui.key(KeyPress::new(Key::F(2)));
    assert_eq!(ui.next_event(), Some(Event::Command("app.rename".into())));
    // Typing is still the field's.
    ui.key(KeyPress::text("x"));
    assert_eq!(ui.next_event(), Some(Event::Changed(field.id())));
}

#[test]
fn switch_on_and_off_paint_exactly() {
    for scale in [1.0, 1.5, 2.0] {
        let mut sw = None;
        let mut ui = ui_with(200.0, 60.0, scale, |ui| {
            let r = ui.root();
            sw = Some(ui.add(r, Switch::new("Wi-Fi", false), Layout::default()));
        });
        let sw = sw.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let th = ui.theme().clone();
        let r = px_of(&ui, sw);
        let bs = crate::geom::px((th.metrics.control_h * 0.55).round(), scale);
        let (tw, th_px) = (
            crate::geom::px((th.metrics.control_h * 0.55).round() * 2.0, scale),
            bs,
        );
        let y0 = r.y0 + (r.h() - th_px) / 2;
        let bw = line_px(th.metrics.bevel, scale);
        let track = PxRect::new(r.x0, y0, r.x0 + tw, y0 + th_px);
        let inner = track.inset(bw);
        let mid = inner.y0 + inner.h() / 2;
        let t = inner.h();
        let c = &th.tokens.colors;
        // Off: sunken bevel, groove colour on the right, raised thumb left.
        assert_eq!(f.px(track.x0, track.y0), c.bevel_dark, "scale {scale}");
        assert_eq!(f.px(track.x1 - 1, track.y1 - 1), c.bevel_light);
        assert_eq!(f.px(inner.x1 - 2, mid), th.checkbox.bg.unwrap());
        assert_eq!(f.px(inner.x0 + t / 2, mid), th.button.bg.unwrap());
        assert_eq!(f.px(inner.x0, inner.y0), c.bevel_light, "thumb bevel");
        // On: the track inverts to the selection colour, the thumb moves.
        ui.get_mut(sw).unwrap().set_value(true);
        f.paint(&mut ui);
        assert_eq!(f.px(inner.x0 + 1, mid), th.checkbox.selection);
        assert_eq!(f.px(inner.x1 - t / 2, mid), th.button.bg.unwrap());
        assert_eq!(f.px(inner.x1 - t, inner.y0), c.bevel_light, "thumb bevel");
        // Click toggles back and reports it.
        let b = ui.bounds(sw).unwrap();
        ui.pointer_move(b.x0 + 3.0, b.y0 + 3.0);
        ui.pointer_button(BUTTON_LEFT, true, 1);
        ui.pointer_button(BUTTON_LEFT, false, 2);
        assert_eq!(ui.next_event(), Some(Event::Toggled(sw.id(), false)));
    }
}

#[test]
fn slider_thumb_snaps_to_steps_and_sits_on_exact_pixels() {
    for scale in [1.0, 1.5, 2.0] {
        let mut sl = None;
        let mut ui = ui_with(400.0, 60.0, scale, |ui| {
            let r = ui.root();
            sl = Some(
                ui.add(
                    r,
                    Slider::new(0.0, 100.0, 0.0)
                        .step(5.0)
                        .page(25.0)
                        .show_value(false),
                    Layout::default(),
                ),
            );
        });
        let sl = sl.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let th = ui.theme().clone();
        let m = th.metrics;
        let r = px_of(&ui, sl);
        let tw = crate::geom::px(m.sm, scale).max(2 * line_px(m.bevel, scale) + 2);
        let thh = crate::geom::px(m.control_h * 0.6, scale);
        let ty = r.y0 + (r.h() - thh) / 2;
        let probe = |f: &Frame, value: f64| {
            let x0 = r.x0 + thumb_pos(value / 100.0, r.w(), tw);
            (
                f.px(x0 + tw / 2, ty + thh / 2),
                f.px(x0, ty),
                f.px(x0 + tw - 1, ty + thh - 1),
                x0,
            )
        };
        let raised = th.button.bg.unwrap();
        let (mid, tl, br, x0) = probe(&f, 0.0);
        assert_eq!((mid, x0), (raised, r.x0), "scale {scale}");
        assert_eq!(tl, th.button.bevel_light);
        assert_eq!(br, th.button.bevel_dark);
        // Click on the groove at the middle: 50 exactly.
        let b = ui.bounds(sl).unwrap();
        let cy = b.y0 + b.h() / 2.0;
        let x_for = |frac: f64| {
            let free = f64::from(r.w() - tw);
            ((f64::from(r.x0) + f64::from(tw) / 2.0 + frac * free) / f64::from(scale)) as f32
        };
        ui.pointer_move(x_for(0.5), cy);
        ui.pointer_button(BUTTON_LEFT, true, 1);
        assert_eq!(ui.get(sl).unwrap().value(), 50.0);
        assert_eq!(ui.next_event(), Some(Event::Changed(sl.id())));
        // Drag to 53.75 % of the track: snaps to 55, not 53.75.
        ui.pointer_move(x_for(0.5375), cy);
        assert_eq!(ui.get(sl).unwrap().value(), 55.0);
        ui.pointer_button(BUTTON_LEFT, false, 2);
        f.paint(&mut ui);
        let (mid, _, _, x55) = probe(&f, 55.0);
        assert_eq!(mid, th.button.bg_hover.unwrap(), "hovered thumb at 55");
        assert_eq!(x55, r.x0 + thumb_pos(0.55, r.w(), tw));
        // The old position shows groove again, left of the new thumb.
        let old = r.x0 + thumb_pos(0.5, r.w(), tw);
        assert_ne!(old, x55);
        assert_eq!(f.px(old, ty + thh / 2), th.checkbox.bg.unwrap());
        // Dragging past the ends clamps to min and max.
        ui.pointer_button(BUTTON_LEFT, true, 3);
        ui.pointer_move(b.x1 + 50.0, cy);
        assert_eq!(ui.get(sl).unwrap().value(), 100.0);
        ui.pointer_move(b.x0 - 50.0, cy);
        assert_eq!(ui.get(sl).unwrap().value(), 0.0);
        ui.pointer_button(BUTTON_LEFT, false, 4);
        // Keys: arrows by step, PageUp by page, Home/End to the ends.
        ui.set_focus(Some(sl.id()));
        ui.key(KeyPress::new(Key::Right));
        assert_eq!(ui.get(sl).unwrap().value(), 5.0);
        ui.key(KeyPress::new(Key::PageUp));
        assert_eq!(ui.get(sl).unwrap().value(), 30.0);
        ui.key(KeyPress::new(Key::Left));
        assert_eq!(ui.get(sl).unwrap().value(), 25.0);
        ui.key(KeyPress::new(Key::End));
        assert_eq!(ui.get(sl).unwrap().value(), 100.0);
        ui.key(KeyPress::new(Key::Right));
        assert_eq!(ui.get(sl).unwrap().value(), 100.0, "clamped at max");
        ui.key(KeyPress::new(Key::Home));
        assert_eq!(ui.get(sl).unwrap().value(), 0.0);
    }
}

#[test]
fn checked_radio_has_a_filled_square_and_the_others_do_not() {
    for scale in [1.0, 1.5, 2.0] {
        let mut rg = None;
        let mut ui = ui_with(240.0, 120.0, scale, |ui| {
            let r = ui.root();
            rg = Some(ui.add(
                r,
                RadioGroup::new(["Light", "Dark", "Auto"], 1),
                Layout::default(),
            ));
        });
        let rg = rg.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let th = ui.theme().clone();
        let (m, look) = (th.metrics, th.checkbox.clone());
        let r = px_of(&ui, rg);
        let b0 = ui.bounds(rg).unwrap();
        let bs = crate::geom::px((m.control_h * 0.55).round(), scale);
        let bw = line_px(m.bevel, scale);
        let row = |i: i32| {
            let rb = Bounds::new(
                b0.x0,
                b0.y0 + m.control_h * i as f32,
                b0.x0 + 10.0,
                b0.y0 + m.control_h * (i + 1) as f32,
            );
            let p = snap(rb, scale);
            let y0 = p.y0 + (p.h() - bs) / 2;
            PxRect::new(r.x0, y0, r.x0 + bs, y0 + bs)
        };
        let (off, on) = (row(0), row(1));
        let inner = on.inset(bw);
        let q = (inner.w() / 4).max(1);
        // Sunken bevel on every box.
        assert_eq!(f.px(on.x0, on.y0), look.bevel_dark, "scale {scale}");
        assert_eq!(f.px(on.x1 - 1, on.y1 - 1), look.bevel_light);
        assert_eq!(f.px(off.x0, off.y0), look.bevel_dark);
        // Checked: groove colour in the ring around a filled square.
        assert_eq!(f.px(inner.x0, inner.y0), look.bg.unwrap());
        assert_eq!(f.px(inner.x0 + q - 1, inner.y0 + q), look.bg.unwrap());
        assert_eq!(f.px(inner.x0 + q, inner.y0 + q), look.fg);
        assert_eq!(f.px(inner.x1 - q - 1, inner.y1 - q - 1), look.fg);
        assert_eq!(f.px(inner.x1 - q, inner.y1 - q), look.bg.unwrap());
        // Unchecked: groove colour all the way through the middle.
        let oi = off.inset(bw);
        assert_eq!(
            f.px(oi.x0 + oi.w() / 2, oi.y0 + oi.h() / 2),
            look.bg.unwrap()
        );
        // Arrow keys move the choice and report it.
        ui.set_focus(Some(rg.id()));
        ui.key(KeyPress::new(Key::Down));
        assert_eq!(ui.next_event(), Some(Event::SelectionChanged(rg.id(), 2)));
        ui.key(KeyPress::new(Key::Down));
        assert_eq!(ui.next_event(), None, "stays on the last option");
        ui.pointer_move(b0.x0 + 4.0, b0.y0 + 4.0);
        ui.pointer_button(BUTTON_LEFT, true, 1);
        ui.pointer_button(BUTTON_LEFT, false, 2);
        assert_eq!(ui.get(rg).unwrap().value(), 0);
    }
}

fn scroll_ui(scale: f32) -> (Ui, WidgetId) {
    let mut area = None;
    let ui = ui_with(200.0, 140.0, scale, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Start));
        let a = ui.add(
            r,
            Container::new(),
            Layout::scroll().width(160.0).max_h(100.0).grow(0.0),
        );
        for _ in 0..6 {
            ui.add(a, Container::new(), Layout::default().height(50.0));
        }
        area = Some(a.id());
    });
    (ui, area.unwrap())
}

#[test]
fn scroll_area_scrollbar_thumb_is_sized_and_placed_exactly() {
    for scale in [1.0, 1.5, 2.0] {
        let (mut ui, area) = scroll_ui(scale);
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let th = ui.theme().clone();
        let sb = th.scrollbar.clone();
        let r = px_of(&ui, area);
        let w = crate::geom::px(th.metrics.scrollbar, scale);
        let strip = PxRect::new(r.x1 - w, r.y0, r.x1, r.y1);
        // 100 of 300 visible: a third of the track; whole pixels.
        let len = (strip.h() as f32 / 3.0).round() as i32;
        let x = strip.x0 + w / 2;
        assert_eq!(
            f.px(x, strip.y0 + len / 2),
            sb.bg_hover.unwrap(),
            "scale {scale}"
        );
        assert_eq!(
            f.px(strip.x0, strip.y0),
            sb.bevel_light,
            "thumb top-left bevel"
        );
        assert_eq!(f.px(strip.x1 - 1, strip.y0 + len - 1), sb.bevel_dark);
        assert_eq!(
            f.px(x, strip.y0 + len + 1),
            sb.bg.unwrap(),
            "track below the thumb"
        );
        // Wheel by one detent: 3 control heights.
        let b = ui.bounds(area).unwrap();
        ui.pointer_move(b.x0 + 10.0, b.y0 + 10.0);
        ui.scroll(0.0, 1.0, 0, 120);
        f.paint(&mut ui);
        let off = th.metrics.control_h * 3.0;
        let pos = (off / 200.0 * (strip.h() - len) as f32).round() as i32;
        assert!(pos > 0);
        assert_eq!(
            f.px(strip.x0, strip.y0 + pos),
            sb.bevel_light,
            "scale {scale}"
        );
        assert_eq!(f.px(x, strip.y0 + pos - 1), sb.bg.unwrap());
        assert_eq!(f.px(x, strip.y0 + pos + len / 2), sb.bg_hover.unwrap());
    }
}

#[test]
fn scrollbar_pages_on_track_clicks_and_drags_the_thumb() {
    let (mut ui, area) = scroll_ui(1.0);
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let th = ui.theme().clone();
    let sb = th.scrollbar.clone();
    let r = px_of(&ui, area);
    let sw = crate::geom::px(th.metrics.scrollbar, 1.0);
    let strip_x = r.x1 - sw / 2;
    // Click on the track below the thumb: one page (viewport - a line).
    ui.pointer_move(strip_x as f32, (r.y0 + 90) as f32);
    ui.pointer_button(BUTTON_LEFT, true, 1);
    ui.pointer_button(BUTTON_LEFT, false, 2);
    f.paint(&mut ui);
    let page = 100.0 - th.metrics.control_h;
    let pos = (page / 200.0 * (100.0 - 33.0)).round() as i32;
    assert_eq!(f.px(r.x1 - sw, r.y0 + pos), sb.bevel_light);
    assert_eq!(f.px(strip_x, r.y0 + pos - 1), sb.bg.unwrap());
    // Content moved with it: the first child scrolled up by `page`.
    let first = ui.children(area)[0];
    assert!((ui.bounds(first).unwrap().y0 - (r.y0 as f32 - page)).abs() < 0.5);
    // Drag the thumb to the very bottom.
    ui.pointer_move(strip_x as f32, (r.y0 + pos + 5) as f32);
    ui.pointer_button(BUTTON_LEFT, true, 3);
    ui.pointer_move(strip_x as f32, (r.y1 + 40) as f32);
    ui.pointer_button(BUTTON_LEFT, false, 4);
    f.paint(&mut ui);
    assert_eq!(
        f.px(r.x1 - sw, r.y1 - 33),
        sb.bevel_light,
        "thumb at the end"
    );
    let last = *ui.children(area).last().unwrap();
    assert!((ui.bounds(last).unwrap().y1 - r.y1 as f32).abs() < 0.5);
}

#[test]
fn overlay_scrollbars_draw_only_the_thumb_over_the_content() {
    let (mut ui, area) = scroll_ui(1.0);
    ui.set_look(
        area,
        LookOverride {
            overlay: Some(true),
            ..LookOverride::default()
        },
    );
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let th = ui.theme().clone();
    let r = px_of(&ui, area);
    let w = crate::geom::px(th.metrics.scrollbar, 1.0);
    // The thumb is there; below it the window background shows (no track),
    // and content is as wide as the area.
    assert_eq!(
        f.px(r.x1 - w / 2, r.y0 + 10),
        th.scrollbar.bg_hover.unwrap()
    );
    assert_eq!(f.px(r.x1 - w / 2, r.y0 + 80), th.tokens.colors.background);
    let first = ui.children(area)[0];
    assert!((ui.bounds(first).unwrap().x1 - ui.bounds(area).unwrap().x1).abs() < 0.01);
}

#[test]
fn combo_box_opens_a_popup_with_search_only_for_long_lists() {
    let items: Vec<String> = (0..12).map(|i| format!("Theme {i}")).collect();
    for (n, search) in [(5usize, false), (12, true)] {
        let mut cb = None;
        let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
            let r = ui.root();
            cb = Some(ui.add(
                r,
                ComboBox::new(items[..n].iter().cloned(), Some(1)),
                Layout::default(),
            ));
        });
        let cb = cb.unwrap();
        ui.set_focus(Some(cb.id()));
        ui.key(KeyPress::new(Key::Enter));
        let mut ps = take_popups(&mut ui);
        assert_eq!(ps.len(), 1);
        let (owner, mut spec) = ps.pop().unwrap();
        assert_eq!(owner, cb.id());
        assert_eq!(spec.min_width, ui.bounds(cb).unwrap().w());
        let mut pop = Ui::new(&theme::builtin_tokens());
        spec.content.build(&mut pop);
        pop.resize(300.0, 400.0, 1.0);
        let mut pf = Frame::new(&pop);
        pf.paint(&mut pop);
        let roles: Vec<_> = pop.access_tree().iter().map(|a| a.access.role).collect();
        assert_eq!(roles.contains(&Role::TextInput), search, "{n} items");
        if search {
            // Typing narrows the list; Enter chooses the match by its
            // original index.
            for ch in "theme 11".chars() {
                let k = KeyPress::text(&ch.to_string());
                assert_eq!(spec.content.key(&mut pop, &k), KeyAction::Pass);
                pop.key(k);
                while let Some(e) = pop.next_event() {
                    spec.content.event(&mut pop, e);
                }
            }
            pf.paint(&mut pop);
            let rows: usize = pop
                .access_tree()
                .iter()
                .filter(|a| a.access.role == Role::List)
                .map(|a| a.access.items.len())
                .sum();
            assert_eq!(rows, 1);
            assert_eq!(
                spec.content.key(&mut pop, &KeyPress::new(Key::Enter)),
                KeyAction::Close(PopupResult::Index(11))
            );
        }
        // The owner takes the result.
        ui.popup_result(cb.id(), PopupResult::Index(3));
        assert_eq!(ui.next_event(), Some(Event::SelectionChanged(cb.id(), 3)));
        assert_eq!(ui.get(cb).unwrap().value(), Some(3));
        // Closed: Down moves the choice without a popup.
        ui.key(KeyPress::new(Key::Down));
        assert_eq!(ui.next_event(), Some(Event::SelectionChanged(cb.id(), 4)));
        assert!(take_popups(&mut ui).is_empty());
    }
}

#[test]
fn spin_box_types_steps_and_clamps_through_the_widget() {
    let mut sp = None;
    let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        sp = Some(ui.add(
            r,
            SpinBox::new(0.0, 100.0, 50.0).step(5.0),
            Layout::default(),
        ));
    });
    let sp = sp.unwrap();
    ui.set_focus(Some(sp.id()));
    // Focus selects the text: typing replaces it.
    typed(&mut ui, "7");
    typed(&mut ui, "x");
    typed(&mut ui, "0");
    typed(&mut ui, "0");
    ui.key(KeyPress::new(Key::Enter));
    assert_eq!(ui.get(sp).unwrap().value(), 100.0, "700 clamps to the max");
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(ui.get(sp).unwrap().value(), 95.0);
    ui.key(KeyPress::new(Key::PageUp));
    assert_eq!(ui.get(sp).unwrap().value(), 100.0);
    ui.key(KeyPress::new(Key::PageDown));
    assert_eq!(ui.get(sp).unwrap().value(), 50.0);
    // Typed text is applied when the field loses focus.
    typed(&mut ui, "8");
    ui.set_focus(None);
    assert_eq!(ui.get(sp).unwrap().value(), 8.0);
}

#[test]
fn tooltips_come_from_the_hovered_widget_and_the_delay_from_motion_tokens() {
    let mut b = None;
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        b = Some(ui.add(r, Button::new("Go"), Layout::default()));
    });
    let b = b.unwrap();
    ui.set_tooltip(b, Some("Start the thing".into()));
    ui.layout();
    assert!(ui.tooltip_target().is_none(), "nothing hovered yet");
    let r = ui.bounds(b).unwrap();
    ui.pointer_move(r.x0 + 2.0, r.y0 + 2.0);
    let (w, text, at) = ui.tooltip_target().unwrap();
    assert_eq!((w, text.as_str(), at), (b.id(), "Start the thing", r));
    ui.pointer_move(190.0, 90.0);
    assert!(ui.tooltip_target().is_none());
    let mut t = theme::builtin_tokens();
    assert_eq!(theme::tooltip_delay_ms(&t), 540);
    t.motion.duration_ms = 50;
    t.motion.enabled = false;
    assert_eq!(theme::tooltip_delay_ms(&t), 300, "waiting is not animation");
}

#[test]
fn opening_a_dialog_queues_a_request_with_a_fresh_id() {
    let mut ui = ui_with(200.0, 100.0, 1.0, |_| {});
    let a = ui.open_dialog(
        MessageDialog::confirm("Delete", "Delete these?", "Delete 2 files")
            .change("a")
            .change("b")
            .spec(),
    );
    let b = ui.open_dialog(DialogSpec::new("X", DialogBody::Text("y".into())));
    assert_ne!(a, b);
    let reqs = ui.take_surface_requests();
    assert_eq!(reqs.len(), 2);
    assert!(matches!(&reqs[0], SurfaceRequest::OpenDialog { id, spec } if *id == a && spec.modal));
}

#[test]
fn password_field_shows_one_bullet_per_grapheme_and_nothing_else() {
    // Same pixels as a plain field holding bullets: "ab" + e-acute (two
    // code points, one grapheme) is three bullets.
    let paint = |field: TextInput| {
        let mut ui = ui_with(200.0, 60.0, 1.0, |ui| {
            let r = ui.root();
            ui.add(r, field, Layout::default());
        });
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        f.buf
    };
    let masked = paint(TextInput::password().with_value("ab\u{65}\u{301}"));
    let bullets = paint(TextInput::new().with_value("\u{2022}\u{2022}\u{2022}"));
    let four = paint(TextInput::new().with_value("\u{2022}\u{2022}\u{2022}\u{2022}"));
    assert_eq!(masked, bullets);
    assert_ne!(masked, four);
}

#[test]
fn password_field_refuses_clipboard_primary_ime_and_accessibility_value() {
    let mut field = None;
    let mut ui = ui_with(200.0, 60.0, 1.0, |ui| {
        let r = ui.root();
        field = Some(ui.add(
            r,
            TextInput::password().with_value("hunter2"),
            Layout::default(),
        ));
    });
    let field = field.unwrap();
    ui.set_focus(Some(field.id()));
    ui.key(ctrl('a'));
    for k in [
        ctrl('c'),
        ctrl('x'),
        KeyPress::new(Key::Insert).with_mods(Mods {
            ctrl: true,
            ..Mods::default()
        }),
        KeyPress::new(Key::Delete).with_mods(Mods {
            shift: true,
            ..Mods::default()
        }),
    ] {
        ui.key(k);
    }
    assert!(
        ui.take_requests().is_empty(),
        "no clipboard or primary request"
    );
    assert_eq!(ui.get(field).unwrap().value(), "hunter2", "cut did nothing");
    assert!(ui.get(field).unwrap().ime().is_none());
    let node = ui
        .access_tree()
        .into_iter()
        .find(|n| n.id == field.id())
        .unwrap();
    assert_eq!(node.access.role, Role::PasswordInput);
    assert_eq!(node.access.value, None);
    // Typing still works.
    ui.key(KeyPress::text("x"));
    assert_eq!(ui.get(field).unwrap().value(), "x");
}

#[test]
fn closing_a_dialog_is_a_request_without_a_result() {
    let mut ui = ui_with(100.0, 50.0, 1.0, |_| {});
    let id = ui.open_dialog(DialogSpec::new("T", DialogBody::Text("x".into())));
    ui.take_surface_requests();
    ui.close_dialog(id);
    let got = ui.take_surface_requests();
    assert!(matches!(got.as_slice(), [SurfaceRequest::CloseDialog(d)] if *d == id));
    assert_eq!(ui.next_event(), None, "the app is told nothing");
}
