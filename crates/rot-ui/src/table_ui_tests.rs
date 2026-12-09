//! Headless tests of the table and tree widgets inside a `Ui`: exact
//! pixels at scales 1 and 1.5, header gestures, selection, keyboard,
//! virtualization over millions of rows, row-level damage, accessibility.

use super::*;
use crate::geom::{line_px, px, snap};
use crate::tests::{Frame, ui_with};

/// A column the user has dragged to `w` logical px.
fn sized(title: &str, w: f32) -> Column {
    Column {
        width: w,
        user_sized: true,
        ..Column::new(title)
    }
}

struct Rows(Vec<(u64, String, i64)>);

impl TableModel for Rows {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.0[row].0
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        match column {
            0 => Cell::text(self.0[row].1.clone()),
            _ => Cell::number(self.0[row].2),
        }
    }
}

/// Keys deliberately differ from row indices.
fn names(n: usize) -> Rows {
    Rows(
        (0..n)
            .map(|i| (1000 + i as u64, format!("item {i}"), i as i64 * 7))
            .collect(),
    )
}

fn cols() -> Vec<Column> {
    vec![
        sized("Name", 120.0).sortable(true),
        sized("Size", 80.0).numeric(true),
    ]
}

fn table_ui<M: TableModel>(scale: f32, t: Table<M>) -> (Ui, Id<Table<M>>) {
    let mut id = None;
    let ui = ui_with(360.0, 300.0, scale, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().pad(Space::Md).align(Align::Stretch));
        id = Some(ui.add(r, t, Layout::default()));
    });
    let mut ui = ui;
    let _ = ui.access_tree(); // lays out; damage stays pending
    (ui, id.unwrap())
}

fn events(ui: &mut Ui) -> Vec<Event> {
    std::iter::from_fn(|| ui.next_event()).collect()
}

fn click(ui: &mut Ui, x: f32, y: f32, button: u32, time: &mut u32) {
    ui.pointer_move(x, y);
    ui.pointer_button(button, true, *time);
    ui.pointer_button(button, false, *time + 1);
    *time += 1000;
}

fn row_y(b: Bounds, ch: f32, i: usize) -> f32 {
    b.y0 + ch * (i as f32 + 1.5)
}

/// Snapped box of body row `i`, computed the way the widget does.
fn row_px(b: Bounds, ch: f32, i: usize, scale: f32) -> PxRect {
    let top = (b.y0 + ch) + i as f32 * ch;
    snap(Bounds::new(b.x0, top, b.x1, top + ch), scale)
}

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        ..Mods::default()
    }
}

#[test]
fn header_indicator_selected_row_and_elided_cell_are_exact() {
    for scale in [1.0_f32, 1.5] {
        let mut data = names(5);
        data.0[3].1 = "An extremely long entry name that cannot fit in its column".into();
        let (mut ui, t) = table_ui(scale, Table::new(cols(), data).with_sort(0, SortDir::Asc));
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let m = ui.theme().metrics;
        let ch = m.control_h;
        let b = ui.bounds(t).unwrap();
        let bw = line_px(1.0, scale);
        // Header cells: raised bevel, sort indicator in the sorted one.
        let h0 = snap(Bounds::new(b.x0, b.y0, b.x0 + 120.0, b.y0 + ch), scale);
        let h1 = snap(
            Bounds::new(b.x0 + 120.0, b.y0, b.x0 + 200.0, b.y0 + ch),
            scale,
        );
        assert_eq!(f.px(h0.x0, h0.y0), c.bevel_light, "scale {scale}");
        assert_eq!(f.px(h0.x1 - 1, h0.y1 - 1), c.bevel_dark);
        assert_eq!(f.px(h1.x0, h1.y0), c.bevel_light);
        assert_eq!(f.px(h1.x0 + bw, h1.y0 + bw), c.raised);
        let tri = px(ch * 0.3, scale).max(3) | 1;
        let hpad = px(m.sm, scale);
        let (tx, ty) = (h0.x1 - hpad - tri, h0.y0 + (h0.h() - tri) / 2);
        assert_eq!(f.px(tx + tri / 2, ty + tri / 2), c.text, "indicator centre");
        assert_eq!(
            f.px(tx + tri / 2, ty + tri - 1),
            c.text,
            "ascending: wide base below"
        );
        assert_ne!(
            f.px(tx + tri / 2, ty),
            c.text,
            "apex row is only partly covered"
        );
        assert_eq!(f.px(tx, ty), c.raised, "outside the triangle");
        // Selected row: inversion, only that row.
        ui.get_mut(t).unwrap().select_row(1);
        f.paint(&mut ui);
        let (r0, r1, r2) = (
            row_px(b, ch, 0, scale),
            row_px(b, ch, 1, scale),
            row_px(b, ch, 2, scale),
        );
        let x = r1.x1 - 3;
        assert_eq!(f.px(x, r1.y0 + r1.h() / 2), c.selection);
        assert_eq!(f.px(x, r0.y0 + r0.h() / 2), c.surface);
        assert_eq!(f.px(x, r2.y0 + r2.h() / 2), c.surface);
        let ink = (r1.x0..r1.x0 + 120)
            .any(|px_x| (r1.y0..r1.y1).any(|py| f.px(px_x, py) == c.selection_text));
        assert!(ink, "selected text is drawn in the inverted colour");
        // Rows tile: the pixel line between two rows belongs to one of them.
        assert_eq!(r0.y1, r1.y0);
        // Elided cell: nothing in the right padding, ink before it.
        let r3 = row_px(b, ch, 3, scale);
        let c0 = snap(Bounds::new(b.x0, 0.0, b.x0 + 120.0, 1.0), scale);
        let pad = px(m.sm, scale);
        for px_x in (c0.x1 - pad + 1)..c0.x1 {
            for py in r3.y0..r3.y1 {
                assert_eq!(f.px(px_x, py), c.surface, "x {px_x} y {py} scale {scale}");
            }
        }
        let ink = (c0.x0 + pad..c0.x1 - pad)
            .any(|px_x| (r3.y0..r3.y1).any(|py| f.px(px_x, py) != c.surface));
        assert!(ink, "elided text is drawn");
        // Numbers are right aligned inside the second column.
        let c1 = snap(Bounds::new(b.x0 + 120.0, 0.0, b.x0 + 200.0, 1.0), scale);
        let r2 = row_px(b, ch, 2, scale);
        let max_x = (c1.x0..c1.x1)
            .filter(|px_x| (r2.y0..r2.y1).any(|py| f.px(*px_x, py) != c.surface))
            .max()
            .unwrap();
        assert!(max_x < c1.x1 - pad + 1 && max_x >= c1.x1 - pad - px(4.0, scale));
    }
}

#[test]
fn header_clicks_request_sorts_and_resize_drags_columns() {
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(5)));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let hy = b.y0 + ch / 2.0;
    let mut time = 0;
    click(&mut ui, b.x0 + 40.0, hy, BUTTON_LEFT, &mut time);
    assert_eq!(
        events(&mut ui),
        vec![Event::SortRequested(t.id(), 0, SortDir::Asc)]
    );
    f.paint(&mut ui);
    click(&mut ui, b.x0 + 40.0, hy, BUTTON_LEFT, &mut time);
    assert_eq!(
        events(&mut ui),
        vec![Event::SortRequested(t.id(), 0, SortDir::Desc)]
    );
    assert_eq!(ui.get(t).unwrap().sort(), Some((0, SortDir::Desc)));
    // The descending indicator has its wide side up.
    f.paint(&mut ui);
    let c = ui.theme().tokens.colors.clone();
    let m = ui.theme().metrics;
    let h0 = snap(Bounds::new(b.x0, b.y0, b.x0 + 120.0, b.y0 + ch), 1.0);
    let tri = px(ch * 0.3, 1.0).max(3) | 1;
    let (tx, ty) = (h0.x1 - px(m.sm, 1.0) - tri, h0.y0 + (h0.h() - tri) / 2);
    assert_eq!(f.px(tx + tri / 2, ty), c.text);
    assert_ne!(f.px(tx + tri / 2, ty + tri - 1), c.text);
    // A column that is not sortable only presses.
    click(&mut ui, b.x0 + 160.0, hy, BUTTON_LEFT, &mut time);
    assert!(events(&mut ui).is_empty());
    // Resize: grab the edge between the columns, drag, release.
    ui.pointer_move(b.x0 + 120.0, hy);
    assert_eq!(ui.cursor(), CursorShape::ResizeCol);
    ui.pointer_button(BUTTON_LEFT, true, time);
    ui.pointer_move(b.x0 + 150.0, hy);
    ui.pointer_button(BUTTON_LEFT, false, time + 1);
    assert_eq!(ui.get(t).unwrap().columns()[0].width, 150.0);
    assert_eq!(events(&mut ui), vec![Event::ColumnsChanged(t.id())]);
    // Dragging far to the left stops at the minimum width.
    ui.pointer_move(b.x0 + 150.0, hy);
    ui.pointer_button(BUTTON_LEFT, true, time + 2000);
    ui.pointer_move(b.x0 - 100.0, hy);
    ui.pointer_button(BUTTON_LEFT, false, time + 2001);
    assert_eq!(
        ui.get(t).unwrap().columns()[0].width,
        ui.theme().metrics.column_min_w
    );
    let _ = events(&mut ui);
}

#[test]
fn multi_selection_with_ctrl_shift_keys_and_activation() {
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(20)).multi(true));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let mut time = 0;
    let x = b.x0 + 20.0;
    click(&mut ui, x, row_y(b, ch, 2), BUTTON_LEFT, &mut time);
    assert!(events(&mut ui).contains(&Event::RowSelected(t.id(), Some(1002))));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1002]);
    ui.set_modifiers(shift());
    click(&mut ui, x, row_y(b, ch, 5), BUTTON_LEFT, &mut time);
    assert_eq!(
        ui.get(t).unwrap().selected_keys(),
        vec![1002, 1003, 1004, 1005]
    );
    ui.set_modifiers(ctrl());
    click(&mut ui, x, row_y(b, ch, 7), BUTTON_LEFT, &mut time);
    assert_eq!(
        ui.get(t).unwrap().selected_keys(),
        vec![1002, 1003, 1004, 1005, 1007]
    );
    click(&mut ui, x, row_y(b, ch, 3), BUTTON_LEFT, &mut time);
    assert_eq!(
        ui.get(t).unwrap().selected_keys(),
        vec![1002, 1004, 1005, 1007]
    );
    ui.set_modifiers(Mods::default());
    let _ = events(&mut ui);
    // Plain arrows select one row; Shift extends from the anchor.
    ui.set_focus(Some(t.id()));
    ui.key(KeyPress::new(Key::Home));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1000]);
    ui.key(KeyPress::new(Key::Down).with_mods(shift()));
    ui.key(KeyPress::new(Key::Down).with_mods(shift()));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1000, 1001, 1002]);
    ui.key(KeyPress::new(Key::Up).with_mods(shift()));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1000, 1001]);
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1002]);
    // Ctrl+arrow moves the cursor only; Ctrl+Space toggles it.
    ui.key(KeyPress::new(Key::Down).with_mods(ctrl()));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1002]);
    ui.key(KeyPress::new(Key::Space).with_mods(ctrl()));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1002, 1003]);
    ui.key(KeyPress::new(Key::Char('a')).with_mods(ctrl()));
    assert_eq!(ui.get(t).unwrap().selection().len(), 20);
    ui.key(KeyPress::new(Key::End));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1019]);
    ui.key(KeyPress::new(Key::PageUp));
    let page = ui.get(t).unwrap().cursor_row().unwrap();
    assert!((10..19).contains(&page), "page {page}");
    let _ = events(&mut ui);
    ui.key(KeyPress::new(Key::Enter));
    assert_eq!(
        events(&mut ui),
        vec![Event::RowActivated(t.id(), 1000 + page as u64)]
    );
    // Double click activates.
    ui.key(KeyPress::new(Key::Home));
    ui.pointer_move(x, row_y(b, ch, 1));
    ui.pointer_button(BUTTON_LEFT, true, 50_000);
    ui.pointer_button(BUTTON_LEFT, false, 50_010);
    ui.pointer_button(BUTTON_LEFT, true, 50_100);
    ui.pointer_button(BUTTON_LEFT, false, 50_110);
    let ev = events(&mut ui);
    assert!(ev.contains(&Event::RowActivated(t.id(), 1001)), "{ev:?}");
    // A single-selection table ignores Ctrl and Shift.
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(20)));
    let b = ui.bounds(t).unwrap();
    click(&mut ui, x, row_y(b, ch, 1), BUTTON_LEFT, &mut time);
    ui.set_modifiers(shift());
    click(&mut ui, x, row_y(b, ch, 4), BUTTON_LEFT, &mut time);
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1004]);
    ui.key(KeyPress::new(Key::Char('a')).with_mods(ctrl()));
    assert_eq!(ui.get(t).unwrap().selection().len(), 1);
}

#[test]
fn single_click_activates_but_modified_clicks_only_select() {
    let (mut ui, t) = table_ui(
        1.0,
        Table::new(cols(), names(20)).multi(true).single_click(true),
    );
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let x = b.x0 + 20.0;
    let mut time = 0;
    click(&mut ui, x, row_y(b, ch, 3), BUTTON_LEFT, &mut time);
    let ev = events(&mut ui);
    assert!(
        ev.contains(&Event::RowSelected(t.id(), Some(1003))),
        "{ev:?}"
    );
    assert!(ev.contains(&Event::RowActivated(t.id(), 1003)), "{ev:?}");
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1003]);
    // Ctrl and Shift clicks select without opening anything.
    ui.set_modifiers(ctrl());
    click(&mut ui, x, row_y(b, ch, 5), BUTTON_LEFT, &mut time);
    ui.set_modifiers(shift());
    click(&mut ui, x, row_y(b, ch, 7), BUTTON_LEFT, &mut time);
    ui.set_modifiers(Mods::default());
    let ev = events(&mut ui);
    assert!(
        !ev.iter().any(|e| matches!(e, Event::RowActivated(..))),
        "{ev:?}"
    );
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1005, 1006, 1007]);
    // A double click is two single clicks: one activation per click, never
    // an extra one for the second.
    ui.pointer_move(x, row_y(b, ch, 1));
    for (down, up) in [(90_000, 90_010), (90_100, 90_110)] {
        ui.pointer_button(BUTTON_LEFT, true, down);
        ui.pointer_button(BUTTON_LEFT, false, up);
    }
    let n = events(&mut ui)
        .iter()
        .filter(|e| matches!(e, Event::RowActivated(..)))
        .count();
    assert_eq!(n, 1);
    // Enter still activates.
    ui.key(KeyPress::new(Key::Enter));
    assert!(events(&mut ui).contains(&Event::RowActivated(t.id(), 1001)));
}

#[test]
fn selection_follows_keys_across_model_updates() {
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(10)).multi(true));
    ui.get_mut(t).unwrap().select_keys(&[1003, 1004]);
    // The app re-sorts (reverse): the same rows stay selected.
    ui.get_mut(t).unwrap().update(|m| m.0.reverse());
    let tb = ui.get(t).unwrap();
    assert_eq!(tb.selected_keys(), vec![1004, 1003]);
    assert_eq!(tb.cursor_row(), Some(5));
    // One selected row disappears: the other stays, the cursor follows
    // the surviving key or the row index.
    ui.get_mut(t)
        .unwrap()
        .update(|m| m.0.retain(|r| r.0 != 1004));
    let tb = ui.get(t).unwrap();
    assert_eq!(tb.selected_keys(), vec![1003]);
    ui.get_mut(t).unwrap().select_row(4);
    let gone = ui.get(t).unwrap().cursor_key().unwrap();
    ui.get_mut(t)
        .unwrap()
        .update(|m| m.0.retain(|r| r.0 != gone));
    let tb = ui.get(t).unwrap();
    assert!(tb.selected_keys().is_empty());
    let cur = tb.cursor_row().unwrap();
    assert_eq!(cur, 4, "cursor stays at its row index");
    ui.get_mut(t).unwrap().update(|m| m.0.clear());
    assert_eq!(ui.get(t).unwrap().cursor_key(), None);
}

struct Big(usize);
impl TableModel for Big {
    fn len(&self) -> usize {
        self.0
    }
    fn key(&self, row: usize) -> u64 {
        row as u64 + 1
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        let r = key as usize - 1;
        (r < self.0).then_some(r)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        Cell::text(format!("{row}:{column}"))
    }
}

#[test]
fn millions_of_rows_cost_only_the_viewport() {
    let n = 5_000_000;
    let (mut ui, t) = table_ui(1.5, Table::new(cols(), Big(n)).multi(true));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let w = ui.get(t).unwrap().visible_window();
    assert_eq!(w.start, 0);
    assert!(w.len() <= 12, "{w:?}");
    ui.set_focus(Some(t.id()));
    ui.key(KeyPress::new(Key::End));
    f.paint(&mut ui);
    let tb = ui.get(t).unwrap();
    assert_eq!(tb.cursor_row(), Some(n - 1));
    assert_eq!(tb.visible_window().end, n);
    // Exported rows are the visible ones, with their real indices.
    let tree = ui.access_tree();
    let a = tree.iter().find(|a| a.id == t.id()).unwrap();
    let ta = a.access.table.as_ref().unwrap();
    assert_eq!(a.access.role, Role::Table);
    assert_eq!((ta.rows, ta.columns), (n, 2));
    assert!(ta.body.len() <= 12);
    assert_eq!(ta.body.last().unwrap().index, n - 1);
    assert!(ta.body.last().unwrap().selected);
    assert_eq!(
        ta.body.last().unwrap().cells[0].text,
        format!("{}:0", n - 1)
    );
    // Select all of five million keys is a set of keys, not widgets.
    ui.key(KeyPress::new(Key::Home));
    ui.key(KeyPress::new(Key::Char('a')).with_mods(ctrl()));
    assert_eq!(ui.get(t).unwrap().selection().len(), n);
    // Wheel: 3 rows per detent.
    ui.key(KeyPress::new(Key::Home));
    ui.pointer_move(30.0, 120.0);
    let before = ui.get(t).unwrap().scroll_y();
    ui.scroll(0.0, 15.0, 0, 120);
    let moved = ui.get(t).unwrap().scroll_y() - before;
    assert_eq!(moved, f64::from(ui.theme().metrics.control_h) * 3.0);
}

#[test]
fn hover_selection_and_row_updates_damage_only_rows() {
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(10)));
    ui.set_focus(Some(t.id()));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let x = b.x0 + 20.0;
    // Entering the widget repaints it once; after that hover is per row.
    ui.pointer_move(x, row_y(b, ch, 0));
    f.paint(&mut ui);
    ui.pointer_move(x, row_y(b, ch, 1));
    let d = f.paint(&mut ui);
    let u = row_px(b, ch, 0, 1.0).union(&row_px(b, ch, 1, 1.0));
    assert!(
        !d.is_empty() && d.iter().all(|r| r.intersect(&u) == *r),
        "{d:?}"
    );
    ui.pointer_move(x, row_y(b, ch, 4));
    let d = f.paint(&mut ui);
    assert_eq!(d.len(), 2, "rows 1 and 4, nothing in between: {d:?}");
    assert!(d.iter().all(|r| r.h() == row_px(b, ch, 0, 1.0).h()));
    // Clicking a row changes selection: only the old and new rows repaint.
    let mut time = 0;
    click(&mut ui, x, row_y(b, ch, 2), BUTTON_LEFT, &mut time);
    f.paint(&mut ui);
    click(&mut ui, x, row_y(b, ch, 6), BUTTON_LEFT, &mut time);
    let d = f.paint(&mut ui);
    let hit = |r: PxRect| d.iter().any(|x| x.intersects(&r));
    assert!(hit(row_px(b, ch, 2, 1.0)) && hit(row_px(b, ch, 6, 1.0)));
    assert!(!hit(row_px(b, ch, 0, 1.0)) && !hit(row_px(b, ch, 7, 1.0)));
    // The app changes one row: only that row repaints.
    let tb = ui.get_mut_quiet(t).unwrap();
    tb.model_mut().0[7].1 = "changed".into();
    let r = tb.rows_changed(7..8).expect("visible");
    ui.damage_bounds(t, r);
    let d = f.paint(&mut ui);
    let want = row_px(b, ch, 7, 1.0);
    assert_eq!(d.len(), 1);
    // Same row band; the body is narrower than the widget by the scrollbar.
    assert_eq!((d[0].y0, d[0].y1, d[0].x0), (want.y0, want.y1, want.x0));
    assert!(d[0].x1 <= want.x1);
}

struct Names;
impl TreeCells for Names {
    fn cell(&self, key: u64, _column: usize) -> Cell<'_> {
        Cell::text(format!("node {key}"))
    }
}

#[test]
fn tree_keyboard_lazy_children_disclosure_and_collapse_fallback() {
    let mut tree = Table::new(vec![sized("Name", 200.0)], TreeData::new(Names));
    tree.update(|m| m.set_roots(&[TreeNode::branch(1), TreeNode::leaf(2), TreeNode::branch(3)]));
    let (mut ui, t) = table_ui(1.0, tree);
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    ui.set_focus(Some(t.id()));
    ui.key(KeyPress::new(Key::Home));
    let _ = events(&mut ui);
    // Right on a collapsed node expands it and asks for its children.
    ui.key(KeyPress::new(Key::Right));
    assert_eq!(events(&mut ui), vec![Event::TreeExpandRequested(t.id(), 1)]);
    assert_eq!(ui.get(t).unwrap().model().len(), 3);
    ui.get_mut(t)
        .unwrap()
        .update(|m| m.set_children(1, &[TreeNode::leaf(10), TreeNode::branch(11)]));
    assert_eq!(ui.get(t).unwrap().model().len(), 5);
    assert_eq!(
        ui.get(t).unwrap().selected_keys(),
        vec![1],
        "selection survives"
    );
    // Pixel: the disclosure triangle of the selected (inverted) row 0.
    f.paint(&mut ui);
    let c = ui.theme().tokens.colors.clone();
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let r0 = row_px(b, ch, 0, 1.0);
    let sz = px(ch * 0.3, 1.0).max(3) | 1;
    let step = ch * 0.75;
    let dx = r0.x0 + px(ui.theme().list.pad_x, 1.0) + (px(step, 1.0) - sz) / 2;
    let dy = r0.y0 + (r0.h() - sz) / 2;
    assert_eq!(
        f.px(dx + sz / 2, dy + 1),
        c.selection_text,
        "expanded: wide side up"
    );
    // Right on an expanded node goes to its first child; Left goes back,
    // Left again collapses.
    ui.key(KeyPress::new(Key::Right));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![10]);
    ui.key(KeyPress::new(Key::Left));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![1]);
    ui.key(KeyPress::new(Key::Left));
    assert_eq!(ui.get(t).unwrap().model().len(), 3);
    // Expand again (children are loaded: no request), select a child, then
    // collapse the parent with the pointer: the selection falls back to it.
    ui.key(KeyPress::new(Key::Right));
    assert!(
        events(&mut ui)
            .iter()
            .all(|e| !matches!(e, Event::TreeExpandRequested(..)))
    );
    ui.key(KeyPress::new(Key::Down));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![10]);
    let pad = ui.theme().list.pad_x;
    let mut time = 0;
    click(
        &mut ui,
        b.x0 + pad + step / 2.0,
        row_y(b, ch, 0),
        BUTTON_LEFT,
        &mut time,
    );
    let tb = ui.get(t).unwrap();
    assert_eq!(tb.model().len(), 3);
    assert_eq!(
        tb.selected_keys(),
        vec![1],
        "hidden selection moves to the collapsed parent"
    );
    // Access exports levels and expanded state.
    let tree = ui.access_tree();
    let ta = tree
        .iter()
        .find(|a| a.id == t.id())
        .unwrap()
        .access
        .table
        .clone()
        .unwrap();
    assert_eq!(ta.body[0].level, Some(1));
    assert_eq!(ta.body[0].expanded, Some(false));
    assert_eq!(ta.body[1].expanded, None);
}

#[test]
fn context_requests_type_ahead_columns_stripes_and_scrolling() {
    let data = Rows(
        ["apple", "banana", "blueberry", "cherry", "date"]
            .iter()
            .enumerate()
            .map(|(i, s)| (500 + i as u64, (*s).to_string(), i as i64))
            .collect(),
    );
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), data).multi(true));
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let x = b.x0 + 20.0;
    let mut time = 0;
    // Right click selects the row (if it is not selected) and asks for a menu.
    click(&mut ui, x, row_y(b, ch, 3), BUTTON_RIGHT, &mut time);
    let ev = events(&mut ui);
    assert!(ev.contains(&Event::RowSelected(t.id(), Some(503))));
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::RowContext(_, Some(503), _)))
    );
    // On the selected row: no change of selection.
    click(&mut ui, x, row_y(b, ch, 3), BUTTON_RIGHT, &mut time);
    let ev = events(&mut ui);
    assert!(!ev.iter().any(|e| matches!(e, Event::RowSelected(..))));
    // Empty space below the rows and the header have their own requests.
    let (mut ui2, t2) = table_ui(1.0, Table::new(cols(), names(2)));
    let b2 = ui2.bounds(t2).unwrap();
    click(&mut ui2, x, row_y(b2, ch, 5), BUTTON_RIGHT, &mut time);
    assert!(
        events(&mut ui2)
            .iter()
            .any(|e| matches!(e, Event::RowContext(_, None, _)))
    );
    click(&mut ui2, x, b2.y0 + 4.0, BUTTON_RIGHT, &mut time);
    let ev = events(&mut ui2);
    assert!(
        ev.iter().any(|e| matches!(e, Event::HeaderContext(..))),
        "{ev:?}"
    );
    // The Menu key does the same for the cursor row.
    ui.set_focus(Some(t.id()));
    let _ = events(&mut ui);
    ui.key(KeyPress::new(Key::Menu));
    assert!(
        events(&mut ui)
            .iter()
            .any(|e| matches!(e, Event::RowContext(_, Some(503), _)))
    );
    // Type-ahead on the first column: "b" -> banana, "bl" -> blueberry.
    ui.key(KeyPress::new(Key::Home));
    ui.key(KeyPress::text("b"));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![501]);
    ui.key(KeyPress::text("l"));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![502]);
    ui.key(KeyPress::new(Key::Escape));
    ui.key(KeyPress::text("d"));
    assert_eq!(ui.get(t).unwrap().selected_keys(), vec![504]);
    // Stripes are off by default and a Look option.
    f.paint(&mut ui);
    let c = ui.theme().tokens.colors.clone();
    let xs = row_px(b, ch, 1, 1.0).x1 - 3;
    let mid = |i: usize| {
        let r = row_px(b, ch, i, 1.0);
        r.y0 + r.h() / 2
    };
    assert_eq!(f.px(xs, mid(1)), c.surface);
    ui.set_look(
        t,
        LookOverride {
            stripe: Some(Some(c.sunken)),
            ..LookOverride::default()
        },
    );
    f.paint(&mut ui);
    assert_eq!(f.px(xs, mid(1)), c.sunken);
    assert_eq!(f.px(xs, mid(0)), c.surface);
    assert_eq!(f.px(xs, mid(2)), c.surface);
    // Column visibility.
    ui.get_mut(t).unwrap().set_column_visible(0, false);
    ui.get_mut(t).unwrap().set_column_visible(1, false);
    assert_eq!(
        ui.get(t)
            .unwrap()
            .columns()
            .iter()
            .filter(|c| c.visible)
            .count(),
        1
    );
    let tree = ui.access_tree();
    let ta = tree
        .iter()
        .find(|a| a.id == t.id())
        .unwrap()
        .access
        .table
        .clone()
        .unwrap();
    assert_eq!(ta.columns, 1);
    assert_eq!(ta.header[0].column, 1);
    assert_eq!(ta.header[0].title, "Size");
    // Horizontal scrolling: wide columns, wheel without vertical overflow.
    let wide = vec![sized("A", 300.0), sized("B", 300.0)];
    let (mut ui3, t3) = table_ui(1.0, Table::new(wide, names(3)));
    let mut f3 = Frame::new(&ui3);
    f3.paint(&mut ui3);
    let b3 = ui3.bounds(t3).unwrap();
    ui3.pointer_move(b3.x0 + 10.0, row_y(b3, ch, 0));
    ui3.scroll(0.0, 30.0, 0, 0);
    let tree = ui3.access_tree();
    let ta = tree
        .iter()
        .find(|a| a.id == t3.id())
        .unwrap()
        .access
        .table
        .clone()
        .unwrap();
    assert_eq!(ta.header[0].bounds.x0, b3.x0 - 30.0);
    // The thin horizontal bar is painted at the bottom.
    f3.paint(&mut ui3);
    let sb = ui3.theme().metrics.scrollbar;
    let bar = snap(Bounds::new(b3.x0, b3.y1 - sb, b3.x1, b3.y1), 1.0);
    let c3 = ui3.theme().tokens.colors.clone();
    let strip: Vec<_> = (bar.x0..bar.x1)
        .map(|px_x| f3.px(px_x, bar.y0 + bar.h() / 2))
        .collect();
    assert!(strip.contains(&c3.sunken), "track");
    assert!(strip.iter().any(|p| *p != c3.sunken), "thumb");
}

#[test]
fn context_menu_opens_after_the_row_is_selected_and_the_choice_is_a_command() {
    let menu = Menu::new(vec![MenuItem::new("Stop", "row.stop")]);
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(5)).with_context_menu(menu));
    let ch = ui.theme().metrics.control_h;
    let b = ui.bounds(t).unwrap();
    let mut time = 0;
    click(
        &mut ui,
        b.x0 + 20.0,
        row_y(b, ch, 2),
        BUTTON_RIGHT,
        &mut time,
    );
    let ev = events(&mut ui);
    assert!(ev.contains(&Event::RowSelected(t.id(), Some(1002))));
    let reqs = ui.take_surface_requests();
    assert!(
        matches!(reqs.as_slice(), [SurfaceRequest::OpenPopup { owner, .. }] if *owner == t.id()),
        "one popup owned by the table"
    );
    ui.popup_result(t.id(), PopupResult::Chosen(vec![0]));
    assert!(events(&mut ui).contains(&Event::Command("row.stop".into())));
    // Without a menu nothing opens.
    let (mut ui, t) = table_ui(1.0, Table::new(cols(), names(5)));
    let b = ui.bounds(t).unwrap();
    click(
        &mut ui,
        b.x0 + 20.0,
        row_y(b, ch, 2),
        BUTTON_RIGHT,
        &mut time,
    );
    assert!(ui.take_surface_requests().is_empty());
}

#[test]
fn visibility_changes_are_events_once() {
    let (mut ui, _) = table_ui(1.0, Table::new(cols(), names(1)));
    ui.set_visible(true);
    assert!(events(&mut ui).is_empty());
    ui.set_visible(false);
    ui.set_visible(false);
    assert_eq!(events(&mut ui), vec![Event::Visible(false)]);
}

#[test]
fn inline_rename_commits_on_enter_and_cancels_on_escape() {
    for scale in [1.0, 1.5] {
        let columns = vec![
            sized("Name", 160.0).editable(true, true),
            sized("Size", 80.0).numeric(true),
        ];
        let rows = Rows(vec![(7, "photo.jpg".into(), 1), (9, "notes.txt".into(), 2)]);
        let (mut ui, t) = table_ui(scale, Table::new(columns, rows));
        ui.set_focus(Some(t.id()));
        ui.key(KeyPress::new(Key::Down));
        let _ = events(&mut ui);
        // F2 edits the cursor row's editable column with the stem selected.
        ui.key(KeyPress::new(Key::F(2)));
        assert_eq!(ui.get(t).unwrap().editing(), Some((7, 0)));
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        // The edit box: focus frame on the cell's left edge, the stem
        // inverted next to it.
        let th = ui.theme().clone();
        let b = ui.bounds(t).unwrap();
        let ch = th.metrics.control_h;
        let py = px(row_y(b, ch, 0), scale);
        let fx = px(b.x0, scale);
        assert_eq!(f.px(fx, py), th.input.focus, "scale {scale}");
        let sel = (fx + 1..fx + px(40.0, scale)).any(|x| f.px(x, py) == th.input.selection);
        assert!(sel, "stem selected at scale {scale}");
        // Typing replaces the stem; Enter commits with the extension kept.
        ui.key(KeyPress::text("cat"));
        ui.key(KeyPress::new(Key::Enter));
        assert_eq!(
            events(&mut ui),
            vec![Event::CellEdited(t.id(), 7, 0, "cat.jpg".into())]
        );
        assert_eq!(ui.get(t).unwrap().editing(), None);
        // Esc cancels without an event.
        assert!(ui.update(t, |w| w.begin_edit(9, 0)));
        ui.key(KeyPress::text("x"));
        ui.key(KeyPress::new(Key::Escape));
        assert!(events(&mut ui).is_empty());
        // Columns that are not editable refuse.
        assert!(!ui.update(t, |w| w.begin_edit(9, 1)));
    }
}

/// The resolved widths of three columns (10 chars, `Fr`, default) of a
/// table in a 600 px window under these tokens.
fn resolved(font_px: f32, density: rot_theme::Density) -> Vec<Column> {
    let mut tokens = crate::theme::builtin_tokens();
    tokens.typography.ui_size_px = font_px;
    tokens.spacing = density.spacing();
    let mut ui = Ui::new(&tokens);
    let r = ui.root();
    ui.set_layout(r, Layout::column().align(Align::Stretch));
    let cols = vec![
        Column::new("A").chars(10.0),
        Column::new("B").width(ColumnWidth::Fr(1.0)),
        Column::new("C"),
        Column::new("D").width(ColumnWidth::Auto),
    ];
    let t = ui.add(r, Table::new(cols, names(3)), Layout::default());
    ui.resize(600.0, 300.0, 1.0);
    let _ = ui.access_tree();
    ui.get(t).map(|t| t.columns().to_vec()).unwrap_or_default()
}

#[test]
fn chars_columns_follow_font_size_and_density() {
    use rot_theme::Density;
    let base = resolved(14.0, Density::Normal);
    let big = resolved(21.0, Density::Normal);
    let tall = resolved(14.0, Density::Comfortable);
    assert!(base[0].width > 0.0);
    let ratio = big[0].width / base[0].width;
    assert!((ratio - 1.5).abs() < 0.1, "font 14 -> 21 scaled by {ratio}");
    // Density changes the metrics, not the character width: a Chars
    // column stays the same and the default column follows the token.
    assert!((tall[0].width - base[0].width).abs() < 0.5);
    assert!(tall[2].width > base[2].width);
}

#[test]
fn no_column_keeps_an_unset_width() {
    use rot_theme::Density;
    let cols = resolved(14.0, Density::Normal);
    let m = crate::theme::Metrics::from_tokens(&crate::theme::builtin_tokens());
    for c in &cols {
        assert!(c.width > 0.0 && c.min_w > 0.0, "{}: {c:?}", c.title);
    }
    assert_eq!(cols[2].width, m.column_w, "no spec: the metric default");
    assert_eq!(cols[2].min_w, m.column_min_w);
    // `Fr` takes what the fixed columns leave of the window.
    let fixed: f32 = [0, 2, 3].iter().map(|i| cols[*i].width).sum();
    assert!(cols[1].width >= cols[1].min_w);
    assert!(cols[1].width <= 600.0 - fixed + 0.5);
    // `Auto` is at least as wide as its title.
    assert!(cols[3].width >= cols[3].min_w);
}
