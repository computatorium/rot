#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // tests

use rot_layout::{Layout, LayoutParams, PxRect, Rect, Side, arrange, arrange_px, snap};

const LAYOUTS: [Layout; 12] = [
    Layout::MasterStack { side: Side::Left },
    Layout::MasterStack { side: Side::Right },
    Layout::MasterStack { side: Side::Top },
    Layout::MasterStack { side: Side::Bottom },
    Layout::CenteredMaster,
    Layout::Grid,
    Layout::Columns,
    Layout::Rows,
    Layout::Monocle,
    Layout::Dwindle,
    Layout::Spiral,
    Layout::Deck,
];
const SCALES: [f64; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 3.0];
const AREA: Rect = Rect::new(10.0, 23.0, 1277.0, 781.0);

fn no_gaps() -> LayoutParams {
    LayoutParams {
        gaps_inner: 0.0,
        gaps_outer: 0.0,
        ..Default::default()
    }
}

/// Distinct rects (Monocle/Deck share cells by design).
fn unique(rs: &[PxRect]) -> Vec<PxRect> {
    let mut v = rs.to_vec();
    v.sort_by_key(|r| (r.x, r.y, r.w, r.h));
    v.dedup();
    v
}

fn assert_disjoint_within(rs: &[PxRect], area: PxRect, ctx: &str) {
    for (i, a) in rs.iter().enumerate() {
        assert!(
            a.x >= area.x
                && a.y >= area.y
                && a.right() <= area.right()
                && a.bottom() <= area.bottom(),
            "{ctx}: {a:?} outside {area:?}"
        );
        assert!(a.w > 0 && a.h > 0, "{ctx}: empty {a:?}");
        for b in &rs[i + 1..] {
            assert!(!a.intersects(b), "{ctx}: {a:?} overlaps {b:?}");
        }
    }
}

#[test]
fn tiles_fill_area_exactly_without_gaps() {
    let p = LayoutParams {
        master_count: 2,
        ..no_gaps()
    };
    for layout in LAYOUTS {
        for n in 1..=12 {
            for scale in SCALES {
                let ctx = format!("{layout:?} n={n} scale={scale}");
                let rs = arrange_px(layout, &p, AREA, n, scale);
                assert_eq!(rs.len(), n, "{ctx}");
                let area = snap(AREA, scale);
                let u = unique(&rs);
                assert_disjoint_within(&u, area, &ctx);
                let sum: i64 = u.iter().map(PxRect::area).sum();
                assert_eq!(sum, area.area(), "{ctx}: holes");
            }
        }
    }
}

#[test]
fn gaps_are_uniform_and_edges_reach_the_area() {
    for (gi, go) in [(3.0, 3.0), (5.0, 8.0), (2.5, 0.0)] {
        let p = LayoutParams {
            gaps_inner: gi,
            gaps_outer: go,
            smart_gaps: false,
            ..Default::default()
        };
        for layout in LAYOUTS {
            for n in 1..=12 {
                for scale in SCALES {
                    let ctx = format!("{layout:?} n={n} scale={scale} gaps={gi}/{go}");
                    let u = unique(&arrange_px(layout, &p, AREA, n, scale));
                    let inner = snap(
                        Rect::new(
                            AREA.x + go,
                            AREA.y + go,
                            AREA.w - 2.0 * go,
                            AREA.h - 2.0 * go,
                        ),
                        scale,
                    );
                    assert_disjoint_within(&u, inner, &ctx);
                    let g = (gi * scale).round() as i32;
                    for r in &u {
                        let ok_l = r.x == inner.x || u.iter().any(|o| o.right() + g == r.x);
                        let ok_t = r.y == inner.y || u.iter().any(|o| o.bottom() + g == r.y);
                        let ok_r =
                            r.right() == inner.right() || u.iter().any(|o| o.x - g == r.right());
                        let ok_b =
                            r.bottom() == inner.bottom() || u.iter().any(|o| o.y - g == r.bottom());
                        assert!(ok_l && ok_t && ok_r && ok_b, "{ctx}: {r:?} not gap-aligned");
                    }
                }
            }
        }
    }
}

#[test]
fn shared_logical_edges_snap_to_the_same_pixel() {
    for scale in SCALES {
        let a = Rect::new(0.0, 0.0, 100.3, 10.0);
        let b = Rect::new(a.right(), 0.0, 49.9, 10.0);
        assert_eq!(snap(a, scale).right(), snap(b, scale).x, "scale {scale}");
    }
}

#[test]
fn master_stack_known_values() {
    let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
    let l = Layout::MasterStack { side: Side::Left };
    let p = no_gaps();
    assert_eq!(arrange(l, &p, area, 1), vec![area]);
    assert_eq!(
        arrange(l, &p, area, 2),
        vec![
            Rect::new(0.0, 0.0, 550.0, 600.0),
            Rect::new(550.0, 0.0, 450.0, 600.0)
        ]
    );
    assert_eq!(
        arrange(l, &p, area, 3),
        vec![
            Rect::new(0.0, 0.0, 550.0, 600.0),
            Rect::new(550.0, 0.0, 450.0, 300.0),
            Rect::new(550.0, 300.0, 450.0, 300.0),
        ]
    );
    let r = arrange(Layout::MasterStack { side: Side::Right }, &p, area, 2);
    assert_eq!(r[0], Rect::new(450.0, 0.0, 550.0, 600.0));
    let t = arrange(Layout::MasterStack { side: Side::Top }, &p, area, 2);
    assert_eq!(t[1], Rect::new(0.0, 330.0, 1000.0, 270.0));
}

#[test]
fn smart_gaps_and_gap_values() {
    let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
    let l = Layout::default();
    let p = LayoutParams {
        gaps_inner: 10.0,
        gaps_outer: 10.0,
        ..Default::default()
    };
    assert_eq!(arrange(l, &p, area, 1), vec![area]);
    let dumb = LayoutParams {
        smart_gaps: false,
        ..p
    };
    assert_eq!(
        arrange(l, &dumb, area, 1),
        vec![Rect::new(10.0, 10.0, 980.0, 580.0)]
    );
    let two = arrange(l, &p, area, 2);
    // Inner area 10..990; split at 10 + 980 * 0.55 = 549; 5 px each side of it.
    assert_eq!(two[0], Rect::new(10.0, 10.0, 534.0, 580.0));
    assert_eq!(two[1], Rect::new(554.0, 10.0, 436.0, 580.0));
    // Monocle shows one window at a time, so smart gaps always apply.
    assert_eq!(arrange(Layout::Monocle, &p, area, 3), vec![area; 3]);
}

#[test]
fn master_count_edge_cases_degrade_to_rows() {
    let area = Rect::new(0.0, 0.0, 900.0, 600.0);
    let rows = arrange(Layout::Rows, &no_gaps(), area, 3);
    for mc in [0, 3, 7] {
        let p = LayoutParams {
            master_count: mc,
            ..no_gaps()
        };
        assert_eq!(
            arrange(Layout::default(), &p, area, 3),
            rows,
            "master_count {mc}"
        );
    }
}

#[test]
fn grid_and_dwindle_known_values() {
    let area = Rect::new(0.0, 0.0, 1200.0, 600.0);
    let g = arrange(Layout::Grid, &no_gaps(), area, 5);
    assert_eq!(g[2], Rect::new(800.0, 0.0, 400.0, 300.0));
    assert_eq!(g[3], Rect::new(0.0, 300.0, 600.0, 300.0)); // last row widens
    let p = LayoutParams {
        master_ratio: 0.5,
        ..no_gaps()
    };
    let d = arrange(Layout::Dwindle, &p, area, 3);
    assert_eq!(
        d,
        vec![
            Rect::new(0.0, 0.0, 600.0, 600.0),
            Rect::new(600.0, 0.0, 600.0, 300.0),
            Rect::new(600.0, 300.0, 600.0, 300.0),
        ]
    );
    let s = arrange(Layout::Spiral, &p, area, 4);
    assert_eq!(s[2], Rect::new(900.0, 300.0, 300.0, 300.0)); // third takes the right
    assert_eq!(s[3], Rect::new(600.0, 300.0, 300.0, 300.0));
}

#[test]
fn ratio_is_clamped() {
    let p = LayoutParams {
        master_ratio: 3.0,
        ..no_gaps()
    };
    let r = arrange(Layout::default(), &p, Rect::new(0.0, 0.0, 1000.0, 100.0), 2);
    assert_eq!(r[0].w, 950.0);
}
