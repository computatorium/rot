#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // tests

use rot_layout::{ContainerKind, Dir, Node, Orient, Rect, Tree, TreeParams, WindowId};

const AREA: Rect = Rect::new(0.0, 0.0, 1200.0, 600.0);

fn w(i: u64) -> WindowId {
    WindowId(i)
}

fn no_gaps() -> TreeParams {
    TreeParams {
        gaps_inner: 0.0,
        gaps_outer: 0.0,
        ..Default::default()
    }
}

fn tree(ids: &[u64]) -> Tree {
    let mut t = Tree::new();
    for &i in ids {
        t.insert(w(i));
    }
    t
}

fn kind(n: Option<&Node>) -> Option<ContainerKind> {
    match n? {
        Node::Container { kind, .. } => Some(*kind),
        Node::Leaf(_) => None,
    }
}

/// No container anywhere has fewer than two children.
fn no_single_children(n: &Node) -> bool {
    match n {
        Node::Leaf(_) => true,
        Node::Container { children, .. } => {
            children.len() >= 2 && children.iter().all(|c| no_single_children(&c.0))
        }
    }
}

#[test]
fn insert_goes_after_focus_and_splits_evenly() {
    let mut t = tree(&[1, 2, 3]);
    t.set_focus(w(1));
    t.insert(w(4));
    assert_eq!(t.leaves(), vec![w(1), w(4), w(2), w(3)]);
    assert_eq!(t.focus(), Some(w(4)));
    let l = t.arrange(AREA, &no_gaps());
    let widths: Vec<f64> = l.windows.iter().map(|x| x.rect.w).collect();
    assert_eq!(widths, vec![300.0; 4]);
}

#[test]
fn remove_collapses_and_refocuses() {
    let mut t = tree(&[1, 2]);
    t.split(Orient::V);
    t.insert(w(3)); // H[1, V[2, 3]]
    assert_eq!(kind(t.node(&[1])), Some(ContainerKind::Split(Orient::V)));
    assert!(t.remove(w(3)));
    assert_eq!(t.node(&[1]), Some(&Node::Leaf(w(2))));
    assert_eq!(t.focus(), Some(w(2)));
    assert!(no_single_children(t.root().unwrap()));
    t.remove(w(2));
    assert_eq!(t.root(), Some(&Node::Leaf(w(1))));
    t.remove(w(1));
    assert!(t.is_empty() && t.focus().is_none());
}

#[test]
fn move_swaps_lifts_and_wraps() {
    let mut t = tree(&[1, 2, 3]);
    t.set_focus(w(1));
    assert!(t.move_dir(Dir::Right));
    assert_eq!(t.leaves(), vec![w(2), w(1), w(3)]);

    let mut t = tree(&[1, 2]);
    t.split(Orient::V);
    t.insert(w(3)); // H[1, V[2, 3]]
    assert!(t.move_dir(Dir::Left)); // lifted out of the V split
    assert_eq!(t.leaves(), vec![w(1), w(3), w(2)]);
    assert!(no_single_children(t.root().unwrap()));

    assert!(t.move_dir(Dir::Up)); // no vertical ancestor: wrap the root
    assert_eq!(kind(t.root()), Some(ContainerKind::Split(Orient::V)));
    assert_eq!(t.node(&[0]), Some(&Node::Leaf(w(3))));
    assert!(!t.move_dir(Dir::Up)); // already at the edge
    assert_eq!(t.len(), 3);
}

#[test]
fn resize_shifts_weight_to_neighbour() {
    let mut t = tree(&[1, 2]);
    t.set_focus(w(1));
    assert!(t.resize(Orient::H, 0.1));
    let l = t.arrange(AREA, &no_gaps());
    assert!((l.windows[0].rect.w - 720.0).abs() < 1e-9);
    assert!(!t.resize(Orient::V, 0.1));
    t.resize(Orient::H, 5.0); // clamped: the neighbour keeps 5%
    let l = t.arrange(AREA, &no_gaps());
    assert!((l.windows[1].rect.w - 60.0).abs() < 1e-9);
}

#[test]
fn tabbed_shows_active_child_below_attached_headers() {
    let mut t = tree(&[1, 2, 3]);
    t.set_kind(ContainerKind::Tabbed);
    t.set_focus(w(2));
    let p = TreeParams {
        gaps_inner: 4.0,
        gaps_outer: 4.0,
        smart_gaps: true,
        header_height: 20.0,
    };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let l = t.arrange_px(AREA, &p, scale);
        let vis: Vec<_> = l.windows.iter().filter(|x| x.visible).collect();
        assert_eq!(vis.len(), 1);
        assert_eq!(vis[0].id, w(2));
        assert!(l.windows.iter().all(|x| x.rect == vis[0].rect));
        assert_eq!(l.headers.len(), 3);
        assert!(l.headers[1].active);
        for h in &l.headers {
            assert_eq!(h.rect.bottom(), vis[0].rect.y, "header attached at {scale}");
        }
        // Tabs tile the strip without gaps.
        assert_eq!(l.headers[0].rect.right(), l.headers[1].rect.x);
        assert_eq!(l.headers[0].rect.x, vis[0].rect.x);
        assert_eq!(l.headers[2].rect.right(), vis[0].rect.right());
    }
    t.set_kind(ContainerKind::Stacked);
    let l = t.arrange(AREA, &no_gaps());
    assert_eq!(l.windows[0].rect.y, 60.0);
}

#[test]
fn nested_tree_tiles_without_overlap() {
    let mut t = tree(&[1, 2, 3]);
    t.split(Orient::V);
    t.insert(w(4));
    t.set_kind(ContainerKind::Stacked);
    t.insert(w(5));
    t.set_focus(w(1));
    t.split(Orient::V);
    t.insert(w(6));
    let p = TreeParams::default();
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let l = t.arrange_px(AREA, &p, scale);
        assert_eq!(l.windows.len(), 6);
        let vis: Vec<_> = l
            .windows
            .iter()
            .filter(|x| x.visible)
            .map(|x| x.rect)
            .collect();
        let heads: Vec<_> = l.headers.iter().map(|h| h.rect).collect();
        let all: Vec<_> = vis.iter().chain(&heads).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(!a.intersects(b), "{a:?} vs {b:?} at {scale}");
            }
        }
    }
}
