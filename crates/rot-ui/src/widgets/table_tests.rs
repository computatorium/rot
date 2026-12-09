//! Pure tests of the table core: column resize, sort toggling, selection,
//! virtualization window, scrollbar geometry, elision, tree flattening.

use rot_text::{TextStyle, TextSystem};

use super::table::{
    Cell, Expand, Selection, SortDir, TableModel, elided_layout, geometry, max_row_offset,
    next_sort, offset_for_row, resize_width, visible_rows,
};
use super::tree::{TreeCells, TreeData, TreeNode};
use crate::geom::{Bounds, snap};

#[test]
fn column_resize_clamps_to_min_and_max_from_the_drag_start() {
    assert_eq!(resize_width(100.0, 30.0, 40.0, 500.0), 130.0);
    assert_eq!(resize_width(100.0, -90.0, 40.0, 500.0), 40.0);
    assert_eq!(resize_width(100.0, 900.0, 40.0, 500.0), 500.0);
    // A drag is absolute from the start width: going back returns it.
    assert_eq!(resize_width(100.0, 0.0, 40.0, f32::INFINITY), 100.0);
    // An inverted range never panics.
    assert_eq!(resize_width(10.0, 0.0, 40.0, 20.0), 40.0);
}

#[test]
fn header_click_toggles_direction_and_new_column_starts_ascending() {
    assert_eq!(next_sort(None, 2), (2, SortDir::Asc));
    assert_eq!(next_sort(Some((2, SortDir::Asc)), 2), (2, SortDir::Desc));
    assert_eq!(next_sort(Some((2, SortDir::Desc)), 2), (2, SortDir::Asc));
    assert_eq!(next_sort(Some((2, SortDir::Desc)), 0), (0, SortDir::Asc));
}

#[test]
fn window_math_covers_the_viewport_at_every_offset() {
    assert_eq!(visible_rows(0.0, 100.0, 20.0, 1000), 0..5);
    assert_eq!(visible_rows(10.0, 100.0, 20.0, 1000), 0..6);
    assert_eq!(visible_rows(20.0, 100.0, 20.0, 1000), 1..6);
    assert_eq!(visible_rows(0.0, 100.0, 20.0, 3), 0..3);
    assert_eq!(visible_rows(0.0, 100.0, 20.0, 0), 0..0);
    // Past the end clamps to the last row.
    assert_eq!(visible_rows(1e9, 100.0, 20.0, 10), 9..10);
    // Tens of millions of rows stay exact (f64 offsets).
    let n = 50_000_000;
    let off = max_row_offset(n, 24.0, 120.0);
    assert_eq!(off, n as f64 * 24.0 - 120.0);
    assert_eq!(visible_rows(off, 120.0, 24.0, n), n - 5..n);
    assert_eq!(offset_for_row(0.0, 9, 20.0, 100.0, 100), 100.0);
    assert_eq!(offset_for_row(500.0, 3, 20.0, 100.0, 100), 60.0);
    assert_eq!(offset_for_row(60.0, 4, 20.0, 100.0, 100), 60.0);
}

#[test]
fn rows_tile_the_viewport_without_gaps_at_fractional_scales() {
    let (rh, view, y0) = (22.0_f32, 130.0_f32, 26.0_f32);
    let n = 1_000_000;
    for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
        for k in 0..200 {
            let off = f64::from(k) * 37.37;
            let w = visible_rows(off, view, rh, n);
            let first = w.start;
            let frac = (off - first as f64 * f64::from(rh)) as f32;
            let edge = |i: usize| y0 - frac + (i - first) as f32 * rh;
            let px_edge = |i: usize| snap(Bounds::new(0.0, edge(i), 1.0, edge(i)), scale).y0;
            let view0 = snap(Bounds::new(0.0, y0, 1.0, y0), scale).y0;
            let view1 = snap(Bounds::new(0.0, y0 + view, 1.0, y0 + view), scale).y0;
            assert!(px_edge(w.start) <= view0, "scale {scale} off {off}");
            assert!(px_edge(w.end) >= view1, "scale {scale} off {off}");
            for i in w.start..w.end {
                assert!(px_edge(i + 1) > px_edge(i), "scale {scale} off {off}");
            }
        }
    }
}

#[test]
fn geometry_reserves_scrollbar_strips_only_when_needed() {
    let b = Bounds::new(0.0, 0.0, 200.0, 100.0);
    let g = geometry(b, 20.0, 150.0, 40.0, 8.0, false);
    assert!(g.vstrip.is_none() && g.hstrip.is_none());
    assert_eq!(g.body, Bounds::new(0.0, 20.0, 200.0, 100.0));
    let g = geometry(b, 20.0, 150.0, 400.0, 8.0, false);
    assert_eq!(g.body.x1, 192.0);
    assert_eq!(g.vstrip, Some(Bounds::new(192.0, 20.0, 200.0, 100.0)));
    assert!(g.hstrip.is_none());
    // Wide content: a horizontal bar, which can make the vertical one
    // necessary too.
    let g = geometry(b, 20.0, 500.0, 75.0, 8.0, false);
    assert_eq!(g.hstrip, Some(Bounds::new(0.0, 92.0, 192.0, 100.0)));
    assert!(g.vstrip.is_some(), "75 > 72 left after the bar");
    // Overlay bars take no room.
    let g = geometry(b, 20.0, 500.0, 400.0, 8.0, true);
    assert_eq!(g.body, Bounds::new(0.0, 20.0, 200.0, 100.0));
    assert!(g.vstrip.is_some() && g.hstrip.is_some());
}

fn keys(i: usize) -> u64 {
    100 + i as u64
}

#[test]
fn selection_ranges_toggles_and_stable_keys() {
    let mut s = Selection::new();
    s.set_single(keys(2));
    s.select_range(&keys, 2, 5, false);
    assert_eq!(s.len(), 4);
    assert_eq!(s.anchor(), Some(keys(2)));
    assert_eq!(s.cursor(), Some(keys(5)));
    // Shift in the other direction replaces the range around the anchor.
    s.select_range(&keys, 2, 0, false);
    assert!((0..=2).all(|i| s.contains(keys(i))) && !s.contains(keys(3)));
    // Ctrl+Shift adds a range.
    s.select_range(&keys, 6, 7, true);
    assert_eq!(s.len(), 5);
    // Ctrl+click flips one row and becomes the anchor.
    s.toggle(keys(1));
    assert!(!s.contains(keys(1)) && s.anchor() == Some(keys(1)));
    s.toggle(keys(1));
    assert!(s.contains(keys(1)));
    // The model dropped some rows: only existing keys stay.
    s.retain(|k| k != keys(0) && k != keys(7));
    assert!(!s.contains(keys(0)) && !s.contains(keys(7)) && s.contains(keys(2)));
    s.select_all(10, &keys);
    assert_eq!(s.len(), 10);
    s.clear();
    assert!(s.is_empty());
}

#[test]
fn elision_cuts_at_graphemes_and_fits() {
    let mut ts = TextSystem::new();
    let st = TextStyle::ui(&crate::theme::builtin_tokens().typography);
    let text = "A rather long file name that will not fit.txt";
    let full = ts.layout(text, &st, None, 1.0).width();
    let l = elided_layout(&mut ts, text, &st, 80.0, 1.0);
    assert!(l.width() <= 80.0 && l.width() > 40.0, "{}", l.width());
    assert!(l.width() < full);
    let same = elided_layout(&mut ts, text, &st, full + 1.0, 1.0);
    assert_eq!(same.width(), full);
    let tiny = elided_layout(&mut ts, text, &st, 1.0, 1.0);
    assert!(tiny.width() < 20.0);
    let one = elided_layout(&mut ts, "a\nb", &st, 500.0, 1.0);
    let single = ts.layout("ab", &st, None, 1.0);
    assert_eq!(one.height(), single.height(), "a single line");
}

struct Names;
impl TreeCells for Names {
    fn cell(&self, key: u64, _column: usize) -> Cell {
        Cell::text(format!("node {key}"))
    }
}

fn flat(t: &TreeData<Names>) -> Vec<(u64, usize)> {
    t.flat().to_vec()
}

#[test]
fn tree_expand_and_collapse_flatten_depth_first() {
    let mut t = TreeData::new(Names);
    t.set_roots(&[TreeNode::branch(1), TreeNode::leaf(2), TreeNode::branch(3)]);
    assert_eq!(flat(&t), vec![(1, 0), (2, 0), (3, 0)]);
    // Lazy: expanding asks for children, shows nothing yet.
    assert_eq!(t.set_expanded_key(1, true), Expand::NeedsChildren);
    assert_eq!(t.len(), 3);
    t.set_children(1, &[TreeNode::branch(10), TreeNode::leaf(11)]);
    assert_eq!(flat(&t), vec![(1, 0), (10, 1), (11, 1), (2, 0), (3, 0)]);
    assert_eq!(t.set_expanded_key(10, true), Expand::NeedsChildren);
    t.set_children(10, &[TreeNode::leaf(100)]);
    assert_eq!(t.len(), 6);
    assert_eq!(t.depth(2), 2);
    assert_eq!(t.parent_row(2), Some(1));
    assert_eq!(t.expanded(0), Some(true));
    assert_eq!(t.expanded(3), None, "leaf");
    // Collapse hides the subtree; expanding again keeps the loaded
    // children and asks for nothing.
    assert_eq!(t.set_expanded_key(1, false), Expand::Changed);
    assert_eq!(flat(&t), vec![(1, 0), (2, 0), (3, 0)]);
    assert_eq!(t.set_expanded_key(1, true), Expand::Changed);
    assert_eq!(t.len(), 6, "grandchild stays expanded");
    assert_eq!(t.row_of_key(100), Some(2));
    // Reloading children keeps state of nodes that stay, forgets the rest.
    t.set_children(1, &[TreeNode::branch(10)]);
    assert_eq!(flat(&t), vec![(1, 0), (10, 1), (100, 2), (2, 0), (3, 0)]);
    assert_eq!(t.row_of_key(11), None);
    assert_eq!(t.set_expanded_key(2, true), Expand::Unchanged, "a leaf");
}
