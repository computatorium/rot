//! Window requests, overlay layout, drop targets, slider marks, row thumbnails:
//! the gap-checkpoint additions that live in the tree rather than in one widget.

use super::*;
use crate::geom::{line_px, px, snap};
use crate::tests::{Frame, px_of, ui_with};

/// A column the user has dragged to `w` logical px.
fn sized(title: &str, w: f32) -> Column {
    Column {
        width: w,
        user_sized: true,
        ..Column::new(title)
    }
}

fn drain(ui: &mut Ui) -> Vec<Event> {
    std::iter::from_fn(|| ui.next_event()).collect()
}

#[test]
fn overlay_children_share_the_inner_bounds_and_the_last_is_hit_first() {
    let mut ids = None;
    let mut ui = ui_with(300.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Stretch));
        let o = ui.add(
            r,
            Container::new(),
            Layout::overlay().pad(Space::Sm).grow(1.0),
        );
        let fill = ui.add(o, Button::new("Under"), Layout::default());
        let badge = ui.add(
            o,
            Button::new("Over"),
            Layout::anchor(Align::End, Align::End),
        );
        let centred = ui.add(
            o,
            Label::new("Mid"),
            Layout::anchor(Align::Center, Align::Center),
        );
        ids = Some((o, fill, badge, centred));
    });
    let (o, fill, badge, centred) = ids.expect("built");
    ui.layout();
    let ob = ui.bounds(o).expect("overlay");
    let pad = ui.theme().metrics.sm;
    let inner = ob.inset(pad, pad);
    assert_eq!(
        ui.bounds(fill),
        Some(inner),
        "stretch fills the inner bounds"
    );
    let bb = ui.bounds(badge).expect("badge");
    assert_eq!(
        (bb.x1, bb.y1),
        (inner.x1, inner.y1),
        "anchored to the end corner"
    );
    assert!(bb.w() < inner.w() / 2.0, "at its measured size");
    let cb = ui.bounds(centred).expect("centred");
    assert!(((cb.x0 + cb.x1) / 2.0 - (inner.x0 + inner.x1) / 2.0).abs() <= 0.5);
    // Where badge and fill overlap, the later child gets the click.
    ui.pointer_move(bb.x0 + 3.0, bb.y0 + 3.0);
    ui.pointer_button(BUTTON_LEFT, true, 0);
    ui.pointer_button(BUTTON_LEFT, false, 10);
    assert_eq!(drain(&mut ui), [Event::Clicked(badge.id())]);
    // And paints above: the badge's bevel is visible over the fill.
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let p = px_of(&ui, badge);
    assert_eq!(f.px(p.x0, p.y0), ui.theme().tokens.colors.bevel_light);
}

#[test]
fn window_requests_reach_the_platform_and_state_is_reported_once() {
    let mut ui = ui_with(100.0, 100.0, 1.0, |_| {});
    ui.set_title("Notes — draft");
    ui.set_fullscreen(true);
    ui.inhibit_idle(true);
    let reqs = ui.take_surface_requests();
    assert!(matches!(&reqs[0], SurfaceRequest::SetTitle(t) if t == "Notes — draft"));
    assert!(matches!(reqs[1], SurfaceRequest::SetFullscreen(true)));
    assert!(matches!(reqs[2], SurfaceRequest::InhibitIdle(true)));
    ui.set_window_state(true, false);
    ui.set_window_state(true, false);
    ui.set_window_state(false, true);
    assert_eq!(
        drain(&mut ui),
        [
            Event::WindowState {
                fullscreen: true,
                maximized: false
            },
            Event::WindowState {
                fullscreen: false,
                maximized: true
            }
        ]
    );
}

#[test]
fn drops_go_to_the_nearest_widget_that_accepts_the_offered_type() {
    let mut ids = None;
    let mut ui = ui_with(300.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        let zone = ui.add(
            r,
            Container::new(),
            Layout::column().width(200.0).height(100.0),
        );
        let inner = ui.add(zone, Button::new("Inner"), Layout::default());
        ids = Some((zone, inner));
    });
    let (zone, inner) = ids.expect("built");
    ui.layout();
    ui.accept_drops(zone, &["text/uri-list", "text/plain"]);
    let ib = ui.bounds(inner).expect("inner");
    let offered = ["text/plain".to_string(), "image/png".to_string()];
    // Over the child, which accepts nothing: the zone takes it, as text.
    assert_eq!(
        ui.drop_target(ib.x0 + 2.0, ib.y0 + 2.0, &offered),
        Some((zone.id(), "text/plain".to_string()))
    );
    // The widget's order of preference wins over the offer's.
    let both = ["text/plain".to_string(), "text/uri-list".to_string()];
    assert_eq!(
        ui.drop_target(ib.x0 + 2.0, ib.y0 + 2.0, &both).map(|t| t.1),
        Some("text/uri-list".to_string())
    );
    assert_eq!(
        ui.drop_target(ib.x0 + 2.0, ib.y0 + 2.0, &["image/png".to_string()]),
        None
    );
    assert_eq!(
        ui.drop_target(290.0, 190.0, &offered),
        None,
        "outside the zone"
    );
    ui.set_disabled(zone, true);
    assert_eq!(ui.drop_target(ib.x0 + 2.0, ib.y0 + 2.0, &offered), None);
    ui.set_disabled(zone, false);
    let data = ClipData::new().with_bytes("text/uri-list", b"file:///a%20b\r\n".as_slice());
    ui.dropped(zone.id(), data.clone());
    assert_eq!(drain(&mut ui), [Event::Dropped(zone.id(), data)]);
}

#[test]
fn a_slider_draws_marks_and_submits_when_an_adjustment_ends() {
    for scale in [1.0, 1.5] {
        let mut s = None;
        let mut ui = ui_with(300.0, 60.0, scale, |ui| {
            let r = ui.root();
            s = Some(
                ui.add(
                    r,
                    Slider::new(0.0, 100.0, 0.0)
                        .show_value(false)
                        .marks(vec![25.0, 100.0]),
                    Layout::default().width(200.0),
                ),
            );
        });
        let s = s.expect("built");
        ui.layout();
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let c = ui.theme().tokens.colors.clone();
        let m = ui.theme().metrics;
        let r = px_of(&ui, s);
        let tw = crate::geom::px(m.sm, scale).max(2 * crate::geom::px(m.bevel, scale).max(1) + 2);
        let tick = line_px(m.border, scale);
        let x = r.x0 + thumb_pos(0.25, r.w(), tw) + (tw - tick) / 2;
        // A tick above the groove's top edge, in the text colour.
        let reach = crate::geom::px(m.xs, scale);
        let groove_h = crate::geom::px(m.xs, scale).max(2 * line_px(m.bevel, scale) + 1);
        let gy = r.y0 + (r.h() - groove_h) / 2;
        assert_eq!(f.px(x, gy - reach), c.text, "scale {scale}");
        assert_eq!(f.px(x + tick + 1, gy - reach), c.background);
        // Drag: Changed while moving, Submitted once on release.
        let b = ui.bounds(s).expect("slider");
        ui.pointer_move(b.x0 + 100.0, b.y0 + 5.0);
        ui.pointer_button(BUTTON_LEFT, true, 0);
        ui.pointer_move(b.x0 + 150.0, b.y0 + 5.0);
        let moving = drain(&mut ui);
        assert!(
            moving.iter().all(|e| matches!(e, Event::Changed(_))),
            "{moving:?}"
        );
        assert!(!moving.is_empty());
        ui.pointer_button(BUTTON_LEFT, false, 10);
        assert_eq!(drain(&mut ui), [Event::Submitted(s.id())]);
        // A key press changes and submits; at the limit nothing happens.
        ui.set_focus(Some(s.id()));
        ui.key(KeyPress::new(Key::End));
        assert_eq!(
            drain(&mut ui),
            [Event::Changed(s.id()), Event::Submitted(s.id())]
        );
        ui.key(KeyPress::new(Key::End));
        assert!(drain(&mut ui).is_empty());
        let _ = snap(b, scale);
    }
}

#[test]
fn ui_insert_places_a_child_at_an_index() {
    let mut ui = ui_with(100.0, 100.0, 1.0, |_| {});
    let r = ui.root();
    let a = ui.add(r, Label::new("a"), Layout::default());
    let c = ui.add(r, Label::new("c"), Layout::default());
    let b = ui.insert(r, 1, Label::new("b"), Layout::default());
    let z = ui.insert(r, 99, Label::new("z"), Layout::default());
    assert_eq!(ui.children(r), [a.id(), b.id(), c.id(), z.id()]);
}

// ── G15: row thumbnails ─────────────────────────────────────────────────

/// Three rows; row 1 has a thumbnail, a solid colour.
struct Pics(Image);

impl TableModel for Pics {
    fn len(&self) -> usize {
        3
    }
    fn key(&self, row: usize) -> u64 {
        row as u64
    }
    fn cell(&self, row: usize, _column: usize) -> Cell<'_> {
        Cell::text(format!("pic {row}"))
    }
    fn thumbnail(&self, row: usize) -> Option<Image> {
        (row == 1).then(|| self.0.clone())
    }
}

fn solid(w: u32, h: u32, c: [u8; 4]) -> Image {
    Image::from_rgba(w, h, (0..w * h).flat_map(|_| c).collect()).expect("image")
}

#[test]
fn table_rows_and_icon_grid_items_draw_their_thumbnail_at_both_scales() {
    let tint = [20, 160, 40, 255];
    let want = rot_theme::Rgba::rgb(20, 160, 40);
    for scale in [1.0, 1.5] {
        // The table: first column, row height, aspect kept (a wide picture
        // is as wide as the square and centred vertically).
        let mut id = None;
        let mut ui = ui_with(360.0, 240.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().align(Align::Stretch));
            let t = Table::new(vec![sized("Name", 200.0)], Pics(solid(40, 20, tint)));
            id = Some(ui.add(r, t, Layout::default().grow(1.0)));
        });
        let id = id.expect("table");
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let b = snap(ui.bounds(id).expect("bounds"), scale);
        let m = ui.theme().metrics;
        let row_h = px(m.control_h, scale);
        // Row 1 is the second body row: below the header and one row.
        let header = px(m.control_h, scale);
        let y = b.y0 + header + row_h + row_h / 2;
        let found = (b.x0..b.x0 + px(m.control_h * 2.0, scale)).any(|x| f.px(x, y) == want);
        assert!(found, "thumbnail pixels in row 1 at scale {scale}");
        let row0 = (b.x0..b.x0 + px(m.control_h * 2.0, scale))
            .any(|x| f.px(x, b.y0 + header + row_h / 2) == want);
        assert!(!row0, "rows without a thumbnail show none");
        // The icon grid draws it instead of the icon.
        let mut gid = None;
        let mut ui = ui_with(360.0, 240.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().align(Align::Stretch));
            gid = Some(ui.add(
                r,
                IconGrid::new(Pics(solid(40, 20, tint))).icon_size(48.0),
                Layout::default().grow(1.0),
            ));
        });
        let gid = gid.expect("grid");
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let gb = snap(ui.bounds(gid).expect("bounds"), scale);
        let mut count = 0;
        for y in gb.y0..gb.y1 {
            for x in gb.x0..gb.x1 {
                if f.px(x, y) == want {
                    count += 1;
                }
            }
        }
        // 48 logical px wide, half as tall (aspect 2:1): about 48*24 px.
        let expect = (48.0 * scale * 24.0 * scale) as i32;
        assert!(
            (count - expect).abs() < expect / 8,
            "scale {scale}: {count} vs {expect}"
        );
    }
}
