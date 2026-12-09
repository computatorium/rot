//! Headless tests of the date and colour widgets: exact pixels at scales
//! 1 and 1.5, pointer and keyboard flows, events.

use rot_core::locale::{CivilDate, Weekday};

use super::*;
use crate::geom::{line_px, snap};
use crate::tests::{Frame, px_of, ui_with};

fn d(y: i32, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

fn drain(ui: &mut Ui) -> Vec<Event> {
    std::iter::from_fn(|| ui.next_event()).collect()
}

fn click_at(ui: &mut Ui, x: f32, y: f32, t: u32) {
    ui.pointer_move(x, y);
    ui.pointer_button(BUTTON_LEFT, true, t);
    ui.pointer_button(BUTTON_LEFT, false, t + 10);
}

fn centre(b: Bounds) -> (f32, f32) {
    ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)
}

fn grid(ui: &mut Ui, compact: bool) -> Id<DateGrid> {
    let r = ui.root();
    let mut g = DateGrid::new(2026, 12)
        .compact(compact)
        .first_weekday(Weekday::Monday);
    g.set_today(d(2026, 12, 9));
    ui.add(r, g, Layout::default())
}

#[test]
fn date_grid_cells_are_exact_and_selection_inverts() {
    for scale in [1.0, 1.5] {
        let mut id = None;
        let mut ui = ui_with(500.0, 400.0, scale, |ui| id = Some(grid(ui, true)));
        let id = id.unwrap();
        let c = ui.theme().tokens.colors.clone();
        let m = ui.theme().metrics;
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let (b, dg) = (ui.bounds(id).unwrap(), ui.get(id).unwrap());
        let geo = dg.geometry(b, &m);
        let cell = |row: usize, col: usize| snap(geo.cell(row, col), scale);
        // Dec 1 2026 (a Tuesday) is selected: the inverted selection colour.
        let sel = cell(0, 1);
        assert_eq!(f.px(sel.x0, sel.y0), c.selection, "scale {scale}");
        assert_eq!(f.px(sel.x1 - 1, sel.y1 - 1), c.selection);
        // The neighbours are plain list cells, flush against it.
        let next = cell(0, 2);
        assert_eq!(sel.x1, next.x0, "no gap between cells");
        assert_eq!(f.px(next.x0, next.y0), c.surface);
        // Dec 9 is today: framed in the text colour, one whole line wide.
        let today = cell(1, 2);
        let lw = line_px(1.0, scale);
        assert_eq!(f.px(today.x0, today.y0), c.text);
        assert_eq!(f.px(today.x0 + lw, today.y0 + lw), c.surface);
        // Moving the selection repaints both cells.
        ui.update(id, |g| g.select(d(2026, 12, 10)));
        f.paint(&mut ui);
        assert_eq!(f.px(sel.x0, sel.y0), c.surface);
        let now = cell(1, 3);
        assert_eq!(f.px(now.x0, now.y0), c.selection);
    }
}

#[test]
fn date_grid_full_mode_draws_lines_and_chips() {
    for scale in [1.0, 1.5] {
        let mut id = None;
        let mut ui = ui_with(700.0, 600.0, scale, |ui| {
            let g = grid(ui, false);
            let mut items = std::collections::BTreeMap::new();
            items.insert(
                d(2026, 12, 3),
                (0..8)
                    .map(|i| DayItem {
                        key: i,
                        text: format!("Event {i}"),
                        tone: Tone::Success,
                    })
                    .collect::<Vec<_>>(),
            );
            ui.update(g, |w| w.set_items(items));
            id = Some(g);
        });
        let id = id.unwrap();
        // The widget fills what the column gives it? It keeps its measured
        // size; make it big so several chips fit.
        ui.set_layout(id, Layout::default().width(630.0).height(540.0));
        ui.resize(700.0, 600.0, scale);
        let c = ui.theme().tokens.colors.clone();
        let m = ui.theme().metrics;
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let b = ui.bounds(id).unwrap();
        let geo = ui.get(id).unwrap().geometry(b, &m);
        let lw = line_px(1.0, scale);
        let a = snap(geo.cell(0, 0), scale);
        let right = snap(geo.cell(0, 1), scale);
        // A one-line separator closes every cell on the right and below.
        assert_eq!(f.px(a.x1 - lw, a.y0 + 5), c.separator, "scale {scale}");
        assert_eq!(f.px(a.x1 - lw - 1, a.y0 + 5), c.surface);
        assert_eq!(right.x0, a.x1);
        assert_eq!(f.px(a.x0 + 3, a.y1 - lw), c.separator);
        // The busy day (Dec 3, row 0 col 3): its first chip has a tone bar.
        let busy = geo.cell(0, 3);
        let chip = snap(geo.chip(busy, 0), scale);
        assert_eq!(f.px(chip.x0 + lw, chip.y0 + lw + 1), c.success);
        // Too many for the cell: the last visible line is "+N more"; the
        // number of chips plus the line fits the cell.
        let shown = geo.visible_chips(busy, 8);
        assert!((1..8).contains(&shown), "{shown}");
        assert!(geo.chip(busy, shown).y1 <= busy.y1 + 0.01);
    }
}

#[test]
fn date_grid_keyboard_and_pointer_events() {
    let mut id = None;
    let mut ui = ui_with(500.0, 400.0, 1.0, |ui| id = Some(grid(ui, true)));
    let id = id.unwrap();
    let m = ui.theme().metrics;
    let geo = |ui: &Ui| ui.get(id).unwrap().geometry(ui.bounds(id).unwrap(), &m);
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    // A click selects the day; a double click activates it.
    let (x, y) = centre(geo(&ui).cell(1, 4)); // Fri 11 Dec
    click_at(&mut ui, x, y, 0);
    assert_eq!(drain(&mut ui), [Event::SelectionChanged(id.id(), 0)]);
    assert_eq!(ui.get(id).unwrap().selected(), d(2026, 12, 11));
    ui.pointer_button(BUTTON_LEFT, true, 100);
    ui.pointer_button(BUTTON_LEFT, false, 110);
    assert_eq!(drain(&mut ui), [Event::Activated(id.id(), 0)]);
    // Arrows move by a day and by a week and carry into the next month.
    assert_eq!(ui.focused(), Some(id.id()));
    ui.key(KeyPress::new(Key::Right));
    assert_eq!(ui.get(id).unwrap().selected(), d(2026, 12, 12));
    ui.key(KeyPress::new(Key::Down));
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(ui.get(id).unwrap().selected(), d(2026, 12, 26));
    drain(&mut ui);
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(ui.get(id).unwrap().selected(), d(2027, 1, 2));
    assert_eq!(
        ui.get(id).unwrap().month(),
        (2027, 1),
        "the shown month follows"
    );
    assert_eq!(
        drain(&mut ui),
        [Event::SelectionChanged(id.id(), 0), Event::Changed(id.id())]
    );
    // PageUp/PageDown change the month, Ctrl the year; Home/End the ends.
    ui.key(KeyPress::new(Key::PageDown));
    assert_eq!(ui.get(id).unwrap().selected(), d(2027, 2, 2));
    ui.key(KeyPress::new(Key::End));
    assert_eq!(ui.get(id).unwrap().selected(), d(2027, 2, 28));
    ui.key(KeyPress::new(Key::PageDown).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    assert_eq!(ui.get(id).unwrap().selected(), d(2028, 2, 28));
    ui.key(KeyPress::new(Key::Home));
    assert_eq!(ui.get(id).unwrap().selected(), d(2028, 2, 1));
    drain(&mut ui);
    ui.key(KeyPress::new(Key::Enter));
    assert_eq!(drain(&mut ui), [Event::Activated(id.id(), 0)]);
}

#[test]
fn date_grid_header_arrows_and_chip_clicks() {
    let mut id = None;
    let mut ui = ui_with(700.0, 600.0, 1.0, |ui| {
        let r = ui.root();
        let mut g = DateGrid::new(2026, 12)
            .first_weekday(Weekday::Monday)
            .header(true);
        let mut items = std::collections::BTreeMap::new();
        items.insert(
            d(2026, 12, 3),
            vec![
                DayItem {
                    key: 41,
                    text: "A".into(),
                    tone: Tone::Info,
                },
                DayItem {
                    key: 42,
                    text: "B".into(),
                    tone: Tone::Info,
                },
            ],
        );
        g.set_items(items);
        id = Some(ui.add(r, g, Layout::default().width(630.0).height(540.0)));
    });
    let id = id.unwrap();
    let m = ui.theme().metrics;
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let geo = ui.get(id).unwrap().geometry(ui.bounds(id).unwrap(), &m);
    let (_, next, _) = geo.header();
    let (x, y) = centre(next);
    click_at(&mut ui, x, y, 0);
    assert_eq!(ui.get(id).unwrap().month(), (2027, 1));
    assert_eq!(
        ui.get(id).unwrap().selected(),
        d(2026, 12, 1),
        "selection stays"
    );
    assert_eq!(drain(&mut ui), [Event::Changed(id.id())]);
    ui.update(id, |g| g.set_month(2026, 12));
    let geo = ui.get(id).unwrap().geometry(ui.bounds(id).unwrap(), &m);
    // The second chip of Dec 3 (row 0, col 3): RowActivated with its key;
    // right click on it: RowContext with the key; on an empty day: None.
    let cell = geo.cell(0, 3);
    let chip = geo.chip(cell, 1);
    let (x, y) = centre(chip);
    click_at(&mut ui, x, y, 1000);
    let ev = drain(&mut ui);
    assert!(ev.contains(&Event::RowActivated(id.id(), 42)), "{ev:?}");
    ui.pointer_move(x, y);
    ui.pointer_button(BUTTON_RIGHT, true, 2000);
    ui.pointer_button(BUTTON_RIGHT, false, 2010);
    let ev = drain(&mut ui);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::RowContext(w, Some(42), _) if *w == id.id())),
        "{ev:?}"
    );
    let (x, y) = centre(geo.cell(2, 0));
    ui.pointer_move(x, y);
    ui.pointer_button(BUTTON_RIGHT, true, 3000);
    ui.pointer_button(BUTTON_RIGHT, false, 3010);
    let ev = drain(&mut ui);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::RowContext(_, None, _))),
        "{ev:?}"
    );
    // The cells are exported for assistive technology.
    let access = ui.get(id).unwrap().access();
    assert_eq!(access.items.len(), WEEKS * 7);
    assert!(
        access
            .items
            .iter()
            .any(|(label, sel, _)| *sel && label.contains("2026"))
    );
    assert!(
        access
            .items
            .iter()
            .any(|(label, ..)| label.ends_with("2 entries"))
    );
}

#[test]
fn time_edit_types_steps_and_reports_changes() {
    let mut id = None;
    let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, TimeEdit::new(9, 5).clock(Clock::H24), Layout::default()));
    });
    let id = id.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    ui.set_focus(Some(id.id()));
    ui.key(KeyPress::new(Key::Up));
    assert_eq!(ui.get(id).unwrap().value(), (10, 5, 0));
    assert_eq!(drain(&mut ui), [Event::Changed(id.id())]);
    // "2" "3" fills the hour and moves to the minutes; "4" "5" the minutes.
    ui.key(KeyPress::text("2"));
    ui.key(KeyPress::text("3"));
    ui.key(KeyPress::text("4"));
    ui.key(KeyPress::text("5"));
    assert_eq!(ui.get(id).unwrap().value(), (23, 45, 0));
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(
        ui.get(id).unwrap().value(),
        (23, 44, 0),
        "the minute segment steps"
    );
    ui.key(KeyPress::new(Key::Home));
    ui.key(KeyPress::new(Key::Up));
    assert_eq!(
        ui.get(id).unwrap().value(),
        (0, 44, 0),
        "wraps within the day"
    );
    // Left of the first and right of the last segment are not consumed
    // (Tab order and the app see them).
    drain(&mut ui);
    ui.key(KeyPress::new(Key::Left));
    assert!(matches!(drain(&mut ui)[..], [Event::Key(_)]));
    // A click chooses the segment.
    f.paint(&mut ui);
    let b = ui.bounds(id).unwrap();
    click_at(&mut ui, b.x1 - 6.0, (b.y0 + b.y1) / 2.0, 0);
    ui.key(KeyPress::new(Key::Up));
    assert_eq!(ui.get(id).unwrap().value(), (0, 45, 0));
}

#[test]
fn date_edit_applies_typed_dates_on_enter_and_steps_with_arrows() {
    let mut id = None;
    let mut ui = ui_with(400.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, DateEdit::new(d(2026, 12, 9)), Layout::default()));
    });
    let id = id.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    ui.set_focus(Some(id.id()));
    ui.key(KeyPress::new(Key::Up));
    assert_eq!(ui.get(id).unwrap().value(), d(2026, 12, 10));
    ui.key(KeyPress::new(Key::PageDown));
    assert_eq!(ui.get(id).unwrap().value(), d(2026, 11, 10));
    assert_eq!(
        drain(&mut ui),
        [Event::Changed(id.id()), Event::Changed(id.id())]
    );
    // Typed text replaces the field; Enter applies it.
    ui.key(KeyPress::new(Key::Char('a')).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    for c in "2028-02-29".chars() {
        ui.key(KeyPress::text(&c.to_string()));
    }
    assert_eq!(
        ui.get(id).unwrap().value(),
        d(2026, 11, 10),
        "not applied yet"
    );
    drain(&mut ui);
    ui.key(KeyPress::new(Key::Enter));
    assert_eq!(ui.get(id).unwrap().value(), d(2028, 2, 29));
    assert_eq!(
        drain(&mut ui),
        [Event::Changed(id.id()), Event::Submitted(id.id())]
    );
    // Rubbish goes back to the last good date on focus loss.
    ui.key(KeyPress::new(Key::Char('a')).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    for c in "31/31/31".chars() {
        ui.key(KeyPress::text(&c.to_string()));
    }
    ui.set_focus(None);
    assert_eq!(ui.get(id).unwrap().value(), d(2028, 2, 29));
    assert!(
        drain(&mut ui)
            .iter()
            .all(|e| !matches!(e, Event::Changed(_)))
    );
    // The button opens the month pop-up.
    let b = ui.bounds(id).unwrap();
    ui.take_surface_requests();
    click_at(&mut ui, b.x1 - 5.0, (b.y0 + b.y1) / 2.0, 5000);
    let reqs = ui.take_surface_requests();
    assert!(
        reqs.iter()
            .any(|r| matches!(r, SurfaceRequest::OpenPopup { owner, .. } if *owner == id.id())),
        "popup requested"
    );
    // Choosing a day in it sets the date.
    ui.popup_result(id.id(), PopupResult::Chosen(vec![2029, 3, 4]));
    assert_eq!(ui.get(id).unwrap().value(), d(2029, 3, 4));
    assert_eq!(drain(&mut ui), [Event::Changed(id.id())]);
}

#[test]
fn color_picker_paints_exact_gradients_and_follows_the_pointer() {
    for scale in [1.0, 1.5] {
        let mut id = None;
        let mut ui = ui_with(500.0, 600.0, scale, |ui| {
            let r = ui.root();
            id = Some(ui.add(
                r,
                ColorPicker::new(Rgba::rgb(255, 0, 0)).alpha(true),
                Layout::default(),
            ));
        });
        let id = id.unwrap();
        let c = ui.theme().tokens.colors.clone();
        let m = ui.theme().metrics;
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let b = ui.bounds(id).unwrap();
        let g = PickerGeometry::new(b, &m, true);
        let lw = line_px(1.0, scale);
        // Square: white top-left, the pure hue top-right, black at the
        // bottom; framed by the separator colour.
        let plane = snap(g.plane, scale);
        let inner = plane.inset(lw);
        assert_eq!(f.px(plane.x0, plane.y0), c.separator, "scale {scale}");
        assert_eq!(f.px(inner.x0, inner.y0), Rgba::WHITE);
        // The marker sits on the top-right corner (saturation 1, value 1);
        // look just below it for the gradient itself.
        assert_eq!(f.px(inner.x0, inner.y1 - 1), Rgba::BLACK);
        assert_eq!(f.px(inner.x1 - 1, inner.y1 - 1), Rgba::BLACK);
        // Hue strip: red at the top, cyan half way down.
        let hue = snap(g.hue, scale).inset(lw);
        let top = f.px(hue.x0, hue.y0 + hue.h() / 40 + 2 * lw);
        assert!(top.r > 240 && top.g < 60 && top.b == 0, "{top:?}");
        let half = f.px(hue.x0, hue.y0 + hue.h() / 2);
        assert!(half.r < 20 && half.g > 235 && half.b > 235, "{half:?}");
        // Alpha strip: the checker (theme sunken/raised) shows at the left.
        let alpha = snap(g.alpha, scale).inset(lw);
        let left = f.px(alpha.x0, alpha.y0 + 1);
        assert!(left == c.sunken || left == c.raised, "{left:?}");
        // Pointer: press in the middle of the square.
        let (x, y) = centre(g.plane);
        ui.pointer_move(x, y);
        ui.pointer_button(BUTTON_LEFT, true, 0);
        let ev = drain(&mut ui);
        assert!(ev.contains(&Event::Changed(id.id())), "{ev:?}");
        let v = ui.get(id).unwrap().model();
        assert!((v.saturation() - 0.5).abs() < 0.02 && (v.value() - 0.5).abs() < 0.02);
        // Dragging outside clamps to the edge.
        ui.pointer_move(b.x1 + 500.0, b.y0 - 500.0);
        let v = ui.get(id).unwrap().model();
        assert_eq!((v.saturation(), v.value()), (1.0, 1.0));
        ui.pointer_button(BUTTON_LEFT, false, 10);
        assert!(drain(&mut ui).contains(&Event::Submitted(id.id())));
        // The number fields followed.
        assert_eq!(ui.get(id).unwrap().value(), Rgba::rgb(255, 0, 0));
        // A drag on the hue strip changes the hue, keeping the rest.
        let (hx, hy) = (centre(g.hue).0, g.hue.y0 + g.hue.h() / 3.0);
        ui.pointer_move(hx, hy);
        ui.pointer_button(BUTTON_LEFT, true, 100);
        ui.pointer_button(BUTTON_LEFT, false, 110);
        let v = ui.get(id).unwrap().model();
        assert!((v.hue() - 120.0).abs() < 2.0, "{}", v.hue());
        let col = ui.get(id).unwrap().value();
        assert!(col.g > 240 && col.r < 10, "{col:?}");
        // Alpha strip: the right end is opaque, the middle half.
        let (ax, ay) = (g.alpha.x0 + g.alpha.w() / 2.0, centre(g.alpha).1);
        ui.pointer_move(ax, ay);
        ui.pointer_button(BUTTON_LEFT, true, 200);
        ui.pointer_button(BUTTON_LEFT, false, 210);
        let a = ui.get(id).unwrap().value().a;
        assert!((i32::from(a) - 128).abs() <= 6, "{a}");
    }
}

#[test]
fn color_picker_keys_and_text_fields() {
    let mut id = None;
    let mut ui = ui_with(500.0, 600.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(r, ColorPicker::new(Rgba::rgb(255, 0, 0)), Layout::default()));
    });
    let id = id.unwrap();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    ui.set_focus(Some(id.id()));
    // On the square: Left lowers the saturation by 1 %, Shift by 10 %.
    ui.key(KeyPress::new(Key::Left));
    let m = *ui.get(id).unwrap().model();
    assert!((m.saturation() - 0.99).abs() < 1e-9);
    assert_eq!(
        drain(&mut ui),
        [Event::Changed(id.id()), Event::Submitted(id.id())]
    );
    ui.key(KeyPress::new(Key::Down).with_mods(Mods {
        shift: true,
        ..Mods::default()
    }));
    assert!((ui.get(id).unwrap().model().value() - 0.9).abs() < 1e-9);
    drain(&mut ui);
    // Tab moves to the hue strip: Right is +1 degree there.
    ui.key(KeyPress::new(Key::Tab));
    let h0 = ui.get(id).unwrap().model().hue();
    ui.key(KeyPress::new(Key::Right));
    assert!((ui.get(id).unwrap().model().hue() - h0 - 1.0).abs() < 1e-9);
    drain(&mut ui);
    // Tab again reaches the hex field (no alpha strip); type a colour.
    ui.key(KeyPress::new(Key::Tab));
    ui.key(KeyPress::new(Key::Char('a')).with_mods(Mods {
        ctrl: true,
        ..Mods::default()
    }));
    for c in "#00ff00".chars() {
        ui.key(KeyPress::text(&c.to_string()));
    }
    assert_eq!(ui.get(id).unwrap().value(), Rgba::rgb(0, 255, 0));
    let ev = drain(&mut ui);
    assert!(ev.contains(&Event::Changed(id.id())), "{ev:?}");
    assert!(
        !ev.iter()
            .any(|e| matches!(e, Event::Changed(w) | Event::Submitted(w) if *w != id.id())),
        "events of the parts do not leak out"
    );
    // Enter ends the field; the text becomes the canonical hex.
    ui.key(KeyPress::new(Key::Enter));
    assert!(drain(&mut ui).contains(&Event::Submitted(id.id())));
    // Tab on to the red field and step it: the colour follows.
    ui.key(KeyPress::new(Key::Tab));
    ui.key(KeyPress::new(Key::Up));
    assert_eq!(ui.get(id).unwrap().value(), Rgba::rgb(1, 255, 0));
    // Shift+Tab walks back; at the start Tab leaves the picker.
    for _ in 0..4 {
        ui.key(KeyPress::new(Key::Tab).with_mods(Mods {
            shift: true,
            ..Mods::default()
        }));
    }
    assert_eq!(ui.focused(), Some(id.id()));
    drain(&mut ui);
    // Outside changes are quiet.
    assert!(ui.update(id, |p| p.set_value(Rgba::rgb(10, 20, 30))));
    assert!(drain(&mut ui).is_empty());
}

#[test]
fn color_button_shows_its_colour_and_opens_the_picker() {
    for scale in [1.0, 1.5] {
        let mut id = None;
        let mut ui = ui_with(300.0, 100.0, scale, |ui| {
            let r = ui.root();
            id = Some(ui.add(
                r,
                ColorButton::new(Rgba::rgb(0x12, 0x34, 0x56)),
                Layout::default(),
            ));
        });
        let id = id.unwrap();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let r = px_of(&ui, id);
        // The swatch fills the middle of the button.
        assert_eq!(
            f.px(r.x0 + r.w() / 2, r.y0 + r.h() / 2),
            Rgba::rgb(0x12, 0x34, 0x56),
            "scale {scale}"
        );
        ui.take_surface_requests();
        ui.set_focus(Some(id.id()));
        ui.key(KeyPress::new(Key::Enter));
        let reqs = ui.take_surface_requests();
        assert!(
            reqs.iter()
                .any(|q| matches!(q, SurfaceRequest::OpenPopup { owner, .. } if *owner == id.id())),
            "enter opens the picker"
        );
        // Closing without a change says nothing; a set value repaints.
        ui.popup_result(id.id(), PopupResult::Dismissed);
        assert!(drain(&mut ui).is_empty());
        assert!(ui.update(id, |b| b.set_value(Rgba::rgb(1, 2, 3))));
        f.paint(&mut ui);
        assert_eq!(f.px(r.x0 + r.w() / 2, r.y0 + r.h() / 2), Rgba::rgb(1, 2, 3));
    }
}

#[test]
fn translucent_swatches_show_the_checkerboard() {
    let mut id = None;
    let mut ui = ui_with(300.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        id = Some(ui.add(
            r,
            ColorButton::new(Rgba::rgb(255, 0, 0).with_alpha(0)).alpha(true),
            Layout::default(),
        ));
    });
    let id = id.unwrap();
    let c = ui.theme().tokens.colors.clone();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let r = px_of(&ui, id);
    let seen: std::collections::HashSet<Rgba> = (r.x0 + 6..r.x1 - 6)
        .map(|x| f.px(x, r.y0 + r.h() / 2))
        .collect();
    assert!(
        seen.contains(&c.sunken) && seen.contains(&c.raised),
        "{seen:?}"
    );
}
