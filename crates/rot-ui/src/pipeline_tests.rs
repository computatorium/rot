//! The paint pipeline and incremental accessibility (core plan C6):
//! damage-only painting, one pass over the paint order, and updates that
//! carry only what changed.

use rot_base::stats::{self, Stat};

use super::*;
use crate::geom::PxRect;
use crate::tests::{Frame, px_of, ui_with};

fn stacked() -> (Ui, Vec<Id<Button>>, Id<Label>) {
    let mut ids = Vec::new();
    let mut label = None;
    let mut ui = ui_with(240.0, 200.0, 1.0, |ui| {
        let r = ui.root();
        label = Some(ui.add(r, Label::new("status"), Layout::default().width(120.0)));
        for i in 0..3 {
            ids.push(ui.add(
                r,
                Button::new(format!("Button {i}")),
                Layout::default().width(120.0),
            ));
        }
    });
    ui.layout();
    (ui, ids, label.expect("built"))
}

/// Nodes whose box meets `r`.
fn meeting(ui: &Ui, ids: &[WidgetId], r: PxRect) -> u64 {
    ids.iter()
        .filter(|id| px_of(ui, **id).intersects(&r))
        .count() as u64
}

fn all_ids(ui: &Ui, ids: &[Id<Button>], label: Id<Label>) -> Vec<WidgetId> {
    let mut v: Vec<WidgetId> = vec![ui.root(), label.into()];
    v.extend(ids.iter().map(|i| WidgetId::from(*i)));
    v
}

fn paint_region(ui: &mut Ui, f: &mut Frame, region: &[PxRect]) -> u64 {
    let before = stats::get(Stat::NodePaint);
    let (w, h) = ui.buffer_size();
    let mut p = Painter::new(&mut f.buf, w, h, PixelOrder::Rgba);
    ui.paint(&mut p, region);
    stats::get(Stat::NodePaint) - before
}

#[test]
fn a_node_outside_every_damage_rect_is_not_painted() {
    let (mut ui, ids, label) = stacked();
    let nodes = all_ids(&ui, &ids, label);
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    let only = px_of(&ui, ids[0]);
    let n = paint_region(&mut ui, &mut f, &[only]);
    assert_eq!(n, meeting(&ui, &nodes, only));
    assert!((n as usize) < nodes.len(), "{n} of {}", nodes.len());
}

#[test]
fn a_node_spanning_two_rects_paints_once_per_rect_and_matches_a_full_repaint() {
    let (mut ui, ids, label) = stacked();
    let nodes = all_ids(&ui, &ids, label);
    let mut full = Frame::new(&ui);
    full.paint(&mut ui);
    let b = px_of(&ui, ids[1]);
    let mid = (b.x0 + b.x1) / 2;
    let rects = [
        PxRect::new(b.x0, b.y0, mid, b.y1),
        PxRect::new(mid, b.y0, b.x1, b.y1),
    ];
    // The same pixels with the button smashed, repaired from two rects.
    let mut part = Frame::new(&ui);
    part.buf.clone_from(&full.buf);
    let (w, _) = ui.buffer_size();
    for y in b.y0..b.y1 {
        let row = (y as usize * w as usize + b.x0 as usize) * 4;
        if let Some(px) = part.buf.get_mut(row..row + b.w() as usize * 4) {
            px.fill(0x7f);
        }
    }
    let n = paint_region(&mut ui, &mut part, &rects);
    let expected: u64 = rects.iter().map(|r| meeting(&ui, &nodes, *r)).sum();
    assert_eq!(n, expected, "once per rect it meets");
    assert!(n >= 4, "the button took both: {n}");
    assert_eq!(part.buf, full.buf, "pixels equal a full repaint");
}

#[test]
fn hovering_a_button_sends_no_accessibility_update() {
    let (mut ui, ids, _) = stacked();
    let _ = ui.take_access();
    let b = ui.bounds(ids[0]).expect("laid out");
    ui.pointer_move(b.x0 + 3.0, b.y0 + 3.0);
    assert!(ui.hovered().is_some());
    assert!(!ui.access_pending());
    assert!(ui.take_access().is_none());
}

#[test]
fn one_label_text_change_updates_exactly_that_node() {
    let (mut ui, _, label) = stacked();
    let _ = ui.take_access();
    assert!(ui.update(label, |l| l.set_text("changed")));
    let d = ui.take_access().expect("an update");
    let got: Vec<WidgetId> = d.nodes.iter().map(|n| n.id).collect();
    assert_eq!(got, vec![WidgetId::from(label)]);
    assert_eq!(d.nodes[0].access.label.as_deref(), Some("changed"));
    assert!(ui.take_access().is_none(), "the queue is drained");
}

#[test]
fn removing_a_child_updates_its_parent_only() {
    let (mut ui, ids, _) = stacked();
    let _ = ui.take_access();
    let root = ui.root();
    let before = ui.children(root).len();
    ui.remove(ids[2]);
    let d = ui.take_access().expect("an update");
    let got: Vec<WidgetId> = d.nodes.iter().map(|n| n.id).collect();
    assert_eq!(got, vec![root]);
    assert_eq!(d.nodes[0].children.len(), before - 1);
}

#[test]
fn disabling_a_subtree_updates_every_node_in_it() {
    let (mut ui, ids, _) = stacked();
    let _ = ui.take_access();
    ui.set_disabled(ids[0], true);
    let d = ui.take_access().expect("an update");
    assert_eq!(d.nodes.len(), 1);
    assert!(d.nodes[0].access.disabled);
}

#[test]
fn the_paint_order_follows_the_tree_after_structure_changes() {
    let (mut ui, ids, label) = stacked();
    let mut f = Frame::new(&ui);
    f.paint(&mut ui);
    ui.remove(ids[1]);
    ui.set_hidden(ids[2], true);
    ui.damage_all();
    let nodes = all_ids(&ui, &ids, label);
    let full = PxRect::new(0, 0, 240, 200);
    let live: Vec<WidgetId> = nodes
        .iter()
        .copied()
        .filter(|n| *n != WidgetId::from(ids[1]) && *n != WidgetId::from(ids[2]))
        .collect();
    let n = paint_region(&mut ui, &mut f, &[full]);
    assert_eq!(n, live.len() as u64, "removed and hidden nodes are gone");
}
