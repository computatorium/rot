//! Headless tests of the tree: exact pixel values from real paint passes
//! (no image snapshots), damage, focus and input routing.

use super::*;
use crate::geom::{line_px, snap};

struct Frame {
    buf: Vec<u8>,
    w: u32,
    h: u32,
}

impl Frame {
    fn new(ui: &Ui) -> Frame {
        let (w, h) = ui.buffer_size();
        Frame {
            buf: vec![0; (w * h * 4) as usize],
            w,
            h,
        }
    }
    /// Paint the pending damage; returns it.
    fn paint(&mut self, ui: &mut Ui) -> Vec<PxRect> {
        let d = ui.take_damage();
        let mut p = Painter::new(&mut self.buf, self.w, self.h, PixelOrder::Rgba);
        ui.paint(&mut p, &d);
        d
    }
    fn px(&self, x: i32, y: i32) -> Rgba {
        read_pixel(&self.buf, self.w, PixelOrder::Rgba, x as u32, y as u32)
    }
}

fn ui_with<F: FnOnce(&mut Ui)>(w: f32, h: f32, scale: f32, build: F) -> Ui {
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

fn px_of(ui: &Ui, id: impl Into<WidgetId>) -> PxRect {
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
    assert!(!ui.get(cb).unwrap().checked());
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
    assert_eq!(ui.get(ti).unwrap().text(), "hello wörld");
    assert!(matches!(ui.next_event(), Some(Event::Changed(_))));
    ui.key(KeyPress::new(Key::Backspace).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    assert_eq!(ui.get(ti).unwrap().text(), "hello ");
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
    assert_eq!(ui.get(ti).unwrap().text(), "x");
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
        ui.get(ti).unwrap().text(),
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
    assert_eq!(ui.get(ti).unwrap().text(), "xy z");
    ui.ime_input(Input::Commit("日本".into()));
    assert_eq!(ui.get(ti).unwrap().text(), "xy z日本");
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
    assert_eq!(ui.get(l).unwrap().selected(), Some(999));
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
