//! Page stacks: pages keep their widgets, only the shown page takes part
//! in layout, focus, hit testing and export; exact strip pixels.

use super::*;
use crate::tests::{Frame, px_of, ui_with};

struct Built {
    tabs: Id<Tabs>,
    a: Id<TextInput>,
    b: Id<TextInput>,
}

fn build(scale: f32) -> (Ui, Built) {
    let mut ids = None;
    let ui = ui_with(400.0, 200.0, scale, |ui| {
        let r = ui.root();
        let tabs = ui.add(r, Tabs::new(["One", "Two"]), Layout::column().grow(1.0));
        let p1 = ui.add(tabs, Container::new(), Layout::column());
        let a = ui.add(p1, TextInput::new(), Layout::default());
        let p2 = ui.add(tabs, Container::new(), Layout::column());
        let b = ui.add(p2, TextInput::new(), Layout::default());
        ids = Some(Built { tabs, a, b });
    });
    (ui, ids.unwrap())
}

#[test]
fn switching_tabs_keeps_page_state_and_hides_the_other_page() {
    let (mut ui, t) = build(1.0);
    ui.layout();
    ui.set_focus(Some(t.a.id()));
    ui.key(KeyPress::text("x"));
    assert!(
        ui.bounds(t.b).unwrap().w() == 0.0,
        "page two takes no space"
    );
    let strip_h = ui.theme().metrics.control_h;
    let ab = ui.bounds(t.a).unwrap();
    assert!(
        ab.y0 >= ui.bounds(t.tabs).unwrap().y0 + strip_h,
        "below the strip"
    );
    // Ctrl+PageDown from inside the page switches.
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    ui.key(KeyPress::new(Key::PageDown).with_mods(ctrl));
    assert!(
        std::iter::from_fn(|| ui.next_event())
            .any(|e| e == Event::SelectionChanged(t.tabs.id(), 1))
    );
    ui.layout();
    assert_eq!(ui.get(t.tabs).unwrap().value(), 1);
    assert_eq!(ui.bounds(t.a).unwrap().w(), 0.0);
    assert!(ui.bounds(t.b).unwrap().w() > 0.0);
    assert_eq!(ui.focused(), None, "focus left the hidden page");
    // The hidden page is not in the focus chain, nor exported.
    ui.key(KeyPress::new(Key::Tab));
    ui.key(KeyPress::new(Key::Tab));
    assert_ne!(ui.focused(), Some(t.a.id()));
    let tree = ui.access_tree();
    assert!(!tree.iter().any(|n| n.id == t.a.id()));
    // Back: the first page's text is still there.
    assert!(ui.update(t.tabs, |w| w.set_value(0)));
    ui.layout();
    assert_eq!(ui.get(t.a).unwrap().value(), "x");
    assert!(ui.bounds(t.a).unwrap().w() > 0.0);
}

#[test]
fn selected_tab_is_inverted_exactly() {
    for scale in [1.0, 1.5] {
        let (mut ui, t) = build(scale);
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let th = ui.theme().clone();
        let tb = px_of(&ui, t.tabs);
        let bw = crate::geom::line_px(th.metrics.bevel, scale);
        let strip_h = crate::geom::px(th.metrics.control_h, scale);
        // Inside the first tab (selected): the selection colour.
        let y = tb.y0 + strip_h / 2;
        assert_eq!(
            f.px(tb.x0 + bw + 1, y),
            th.header.selection,
            "scale {scale}"
        );
        // The bevel's light top-left edge.
        assert_eq!(f.px(tb.x0, tb.y0 + 2 * bw), th.header.bevel_light);
        // The line under the strip.
        let lw = crate::geom::line_px(th.metrics.border, scale);
        let x_empty = tb.x1 - 2;
        assert_eq!(f.px(x_empty, tb.y0 + strip_h - lw), th.header.border);
    }
}

#[test]
fn sidebar_stack_filters_entries_and_pages_follow() {
    let mut ids = None;
    let mut ui = ui_with(400.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column().align(Align::Stretch));
        let s = ui.add(
            r,
            SidebarStack::new(["Display", "Sound", "Network"]),
            Layout::row().grow(1.0),
        );
        let pages: Vec<WidgetId> = (0..3)
            .map(|_| ui.add(s, Container::new(), Layout::column().grow(1.0)).id())
            .collect();
        ids = Some((s, pages));
    });
    let (s, pages) = ids.unwrap();
    ui.layout();
    let sb = ui.bounds(s).unwrap();
    let p0 = ui.bounds(pages[0]).unwrap();
    assert!(
        p0.x0 > sb.x0 && p0.w() > 0.0,
        "the page is right of the sidebar"
    );
    assert_eq!(ui.bounds(pages[1]).unwrap().w(), 0.0);
    ui.update(s, |w| w.set_filter(Some(vec![2])));
    ui.set_focus(Some(s.id()));
    ui.key(KeyPress::new(Key::Down));
    ui.layout();
    // Only "Network" is shown in the list; the arrow moves to it.
    assert_eq!(ui.get(s).unwrap().value(), 2);
    let b2 = ui.bounds(pages[2]).unwrap();
    assert!(b2.w() > 0.0, "{b2:?} {:?} {sb:?}", ui.bounds(pages[0]));
}
