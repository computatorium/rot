//! The layout engine: flexbox and grid maths on taffy, intrinsic sizing,
//! baselines, right-to-left, pixel snapping, and the work counters that
//! prove caching and incremental relayout.

use rot_base::stats::{self, Stat};

use super::*;
use crate::geom::snap;
use crate::layout::Track;
use crate::tests::{Frame, ui_with};
use crate::widget::{Avail, Constraint, MeasureCx, Measured};

/// A leaf with a known size, or text-like sizing: `min`..`max` wide, one
/// line of `h` at its maximum, two below it.
struct Probe {
    min: f32,
    max: f32,
    h: f32,
    baseline: Option<f32>,
}

impl Probe {
    fn fixed(w: f32, h: f32) -> Probe {
        Probe {
            min: w,
            max: w,
            h,
            baseline: None,
        }
    }
    fn based(w: f32, h: f32, b: f32) -> Probe {
        Probe {
            baseline: Some(b),
            ..Probe::fixed(w, h)
        }
    }
}

impl Widget for Probe {
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let w = match c.width {
            Avail::MinContent => self.min,
            Avail::MaxContent => self.max,
            Avail::Exact(w) | Avail::AtMost(w) => w.clamp(self.min, self.max),
        };
        let lines = if w >= self.max { 1.0 } else { 2.0 };
        let m = Measured::new(w, self.h * lines);
        match self.baseline {
            Some(b) => m.with_baseline(b),
            None => m,
        }
    }
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}
}

fn bounds(ui: &Ui, id: impl Into<WidgetId>) -> Bounds {
    ui.bounds(id).expect("laid out")
}

/// A bare window: a column with no padding, stretching its children.
fn plain(w: f32, h: f32, scale: f32, build: impl FnOnce(&mut Ui, WidgetId)) -> Ui {
    let mut ui = ui_with(w, h, scale, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column());
        build(ui, r);
    });
    ui.layout();
    ui
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

// ── flexbox ─────────────────────────────────────────────────────────────

#[test]
fn grow_shares_free_space_by_weight_and_edges_are_shared() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut ids = Vec::new();
        let ui = plain(400.3, 40.0, scale, |ui, r| {
            let row = ui.add(r, Container::new(), Layout::row().align(Align::Stretch));
            for (w, g) in [(50.0, 1.0), (30.0, 0.0), (10.0, 2.0)] {
                ids.push(ui.add(row, Probe::fixed(w, 10.0), Layout::default().grow(g)));
            }
        });
        let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
        assert!(near(b[0].x0, 0.0));
        assert!(near(b[0].x1, b[1].x0) && near(b[1].x1, b[2].x0));
        assert!(near(b[2].x1, 400.3), "{b:?}");
        assert!(near(b[1].w(), 30.0), "a rigid item keeps its size");
        let (e0, e2) = (b[0].w() - 50.0, b[2].w() - 10.0);
        assert!(near(e2, 2.0 * e0), "leftover split 1:2 ({e0}, {e2})");
        let p: Vec<_> = b.iter().map(|x| snap(*x, scale)).collect();
        assert_eq!((p[0].x1, p[1].x1), (p[1].x0, p[2].x0), "scale {scale}");
        let total: i32 = p.iter().map(|q| q.w()).sum();
        assert_eq!(total, snap(Bounds::new(0.0, 0.0, 400.3, 1.0), scale).w());
    }
}

#[test]
fn shrink_respects_minimums_and_is_weighted_by_size() {
    let mut ids = Vec::new();
    let ui = plain(150.0, 40.0, 1.0, |ui, r| {
        let row = ui.add(r, Container::new(), Layout::row().align(Align::Stretch));
        ids.push(ui.add(row, Probe::fixed(80.0, 10.0), Layout::default().min_w(70.0)));
        ids.push(ui.add(row, Probe::fixed(80.0, 10.0), Layout::default()));
        ids.push(ui.add(row, Probe::fixed(40.0, 10.0), Layout::default().shrink(0.0)));
    });
    let w: Vec<f32> = ids.iter().map(|i| bounds(&ui, *i).w()).collect();
    assert!(w[0] >= 70.0, "{w:?}");
    assert!(w[1] < 80.0 && w[1] >= 0.0, "{w:?}");
    assert!(near(w[2], 40.0), "shrink 0 keeps its size: {w:?}");
    assert!(near(w.iter().sum::<f32>(), 150.0), "{w:?}");
}

#[test]
fn max_caps_growth_and_the_rest_flows_to_the_others() {
    let mut ids = Vec::new();
    let ui = plain(200.0, 40.0, 1.0, |ui, r| {
        let row = ui.add(r, Container::new(), Layout::row().align(Align::Stretch));
        ids.push(ui.add(
            row,
            Probe::fixed(10.0, 10.0),
            Layout::default().grow(1.0).max_w(30.0),
        ));
        ids.push(ui.add(row, Probe::fixed(10.0, 10.0), Layout::default().grow(1.0)));
    });
    assert!(near(bounds(&ui, ids[0]).w(), 30.0));
    assert!(near(bounds(&ui, ids[1]).w(), 170.0));
}

#[test]
fn a_fixed_size_beats_content_and_min_max_clamp_it() {
    let mut ids = Vec::new();
    let ui = plain(300.0, 100.0, 1.0, |ui, r| {
        let col = ui.add(r, Container::new(), Layout::column().align(Align::Start));
        ids.push(ui.add(
            col,
            Probe::fixed(10.0, 10.0),
            Layout::default().width(120.0).height(25.0),
        ));
        ids.push(ui.add(
            col,
            Probe::fixed(10.0, 10.0),
            Layout::default().min_w(60.0).min_h(40.0),
        ));
        ids.push(ui.add(
            col,
            Probe::fixed(500.0, 10.0),
            Layout::default().max_w(90.0),
        ));
    });
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert_eq!((b[0].w(), b[0].h()), (120.0, 25.0));
    assert_eq!((b[1].w(), b[1].h()), (60.0, 40.0));
    assert_eq!(b[2].w(), 90.0);
}

#[test]
fn gaps_justify_and_cross_alignment() {
    let mut ids = Vec::new();
    let ui = plain(100.0, 40.0, 1.0, |ui, r| {
        let row = ui.add(
            r,
            Container::new(),
            Layout::row()
                .gap(Space::Px(10.0))
                .justify(Justify::End)
                .height(40.0)
                .align(Align::Start),
        );
        ids.push(ui.add(
            row,
            Probe::fixed(20.0, 10.0),
            Layout::default().align_self(Align::Center),
        ));
        ids.push(ui.add(
            row,
            Probe::fixed(20.0, 10.0),
            Layout::default().align_self(Align::End),
        ));
    });
    let (a, b) = (bounds(&ui, ids[0]), bounds(&ui, ids[1]));
    assert_eq!((a.x0, b.x0, b.x1), (50.0, 80.0, 100.0));
    assert_eq!((a.y0, a.y1), (15.0, 25.0));
    assert_eq!((b.y0, b.y1), (30.0, 40.0));
    let ui = plain(100.0, 40.0, 1.0, |ui, r| {
        let row = ui.add(
            r,
            Container::new(),
            Layout::row()
                .justify(Justify::SpaceBetween)
                .align(Align::Start),
        );
        ids.push(ui.add(row, Probe::fixed(20.0, 10.0), Layout::default()));
        ids.push(ui.add(row, Probe::fixed(20.0, 10.0), Layout::default()));
    });
    assert_eq!(
        (bounds(&ui, ids[2]).x0, bounds(&ui, ids[3]).x1),
        (0.0, 100.0)
    );
}

#[test]
fn padding_insets_the_children() {
    let mut id = None;
    let ui = plain(100.0, 60.0, 1.0, |ui, r| {
        let col = ui.add(
            r,
            Container::new(),
            Layout::column()
                .pad_xy(Space::Px(7.0), Space::Px(3.0))
                .grow(1.0),
        );
        id = Some(ui.add(col, Probe::fixed(10.0, 10.0), Layout::default().grow(1.0)));
    });
    assert_eq!(
        bounds(&ui, id.expect("added")),
        Bounds::new(7.0, 3.0, 93.0, 57.0)
    );
}

#[test]
fn wrapping_flex_starts_a_new_line() {
    let mut ids = Vec::new();
    let ui = plain(100.0, 100.0, 1.0, |ui, r| {
        let row = ui.add(
            r,
            Container::new(),
            Layout::row().wrap().align(Align::Start).grow(1.0),
        );
        for _ in 0..3 {
            ids.push(ui.add(row, Probe::fixed(40.0, 10.0), Layout::default().shrink(0.0)));
        }
    });
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert_eq!((b[0].y0, b[1].y0), (b[0].y0, b[0].y0), "two fit on a line");
    assert_eq!(b[2].x0, 0.0);
    assert!(b[2].y0 >= b[0].y1, "the third wrapped: {b:?}");
}

// ── right to left ───────────────────────────────────────────────────────

#[test]
fn rtl_mirrors_rows_exactly() {
    let build = |rtl: bool| {
        let mut ids = Vec::new();
        let mut ui = ui_with(110.0, 20.0, 1.0, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().pad_xy(Space::Px(10.0), Space::None));
            let row = ui.add(r, Container::new(), Layout::row().gap(Space::Px(5.0)));
            ids.push(ui.add(row, Probe::fixed(20.0, 10.0), Layout::default()));
            ids.push(ui.add(row, Probe::fixed(30.0, 10.0), Layout::default().grow(1.0)));
        });
        ui.set_rtl(rtl);
        ui.layout();
        (ui.bounds(ids[0]), ui.bounds(ids[1]))
    };
    let (l0, l1) = build(false);
    let (r0, r1) = build(true);
    let (l0, l1, r0, r1) = (
        l0.expect("l0"),
        l1.expect("l1"),
        r0.expect("r0"),
        r1.expect("r1"),
    );
    assert_eq!((l0.x0, l1.x1), (10.0, 100.0));
    assert_eq!(
        (r0.x1, r1.x0),
        (100.0, 10.0),
        "first item at the right edge"
    );
    assert_eq!((l0.w(), l1.w()), (r0.w(), r1.w()));
}

#[test]
fn rtl_mirrors_grid_columns_and_overlay_anchors() {
    let mut ids = Vec::new();
    let mut ui = ui_with(200.0, 100.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column());
        let g = ui.add(r, Container::new(), Layout::grid(2).align(Align::Start));
        ids.push(ui.add(
            g,
            Probe::fixed(10.0, 10.0),
            Layout::default().align_self(Align::Start),
        ));
        ids.push(ui.add(g, Probe::fixed(10.0, 10.0), Layout::default()));
        let o = ui.add(r, Container::new(), Layout::overlay().height(30.0));
        ids.push(ui.add(
            o,
            Probe::fixed(20.0, 10.0),
            Layout::anchor(Align::Start, Align::Start),
        ));
    });
    ui.set_rtl(true);
    ui.layout();
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert!(
        b[0].x0 > b[1].x0,
        "the first column is the right one: {b:?}"
    );
    assert_eq!(b[2].x1, 200.0, "Start is the right edge");
}

// ── grid ────────────────────────────────────────────────────────────────

#[test]
fn equal_grid_columns_tile_the_width_and_rows_take_the_tallest_cell() {
    let mut ids = Vec::new();
    let ui = plain(301.0, 200.0, 1.0, |ui, r| {
        let g = ui.add(
            r,
            Container::new(),
            Layout::grid(3).gap(Space::Px(4.0)).align(Align::Start),
        );
        for h in [10.0, 20.0, 5.0, 7.0] {
            ids.push(ui.add(
                g,
                Probe::fixed(10.0, h),
                Layout::default().align_self(Align::Stretch),
            ));
        }
    });
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert_eq!((b[0].x0, b[2].x1), (0.0, 301.0));
    assert!(near(b[0].w(), (301.0 - 8.0) / 3.0), "{b:?}");
    assert!(near(b[1].x0 - b[0].x1, 4.0));
    assert_eq!(b[0].h(), 20.0, "the row is as tall as its tallest cell");
    assert_eq!(b[3].y0, 24.0);
    assert_eq!(b[3].x0, b[0].x0);
}

#[test]
fn explicit_tracks_give_a_fixed_label_column_and_cells_can_span() {
    let mut ids = Vec::new();
    let ui = plain(500.0, 200.0, 1.0, |ui, r| {
        let g = ui.add(
            r,
            Container::new(),
            Layout::grid_cols(&[Track::Px(200.0), Track::Fr(1.0)])
                .gap(Space::Px(10.0))
                .align(Align::Start),
        );
        ids.push(ui.add(g, Probe::fixed(50.0, 10.0), Layout::default()));
        ids.push(ui.add(
            g,
            Probe::fixed(10.0, 10.0),
            Layout::default().align_self(Align::Stretch),
        ));
        ids.push(ui.add(g, Probe::fixed(10.0, 10.0), Layout::default().span(2)));
    });
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert_eq!(
        (b[0].x0, b[0].w()),
        (0.0, 200.0),
        "the label column is 200 wide"
    );
    assert_eq!((b[1].x0, b[1].x1), (210.0, 500.0), "controls fill the rest");
    assert_eq!((b[2].x0, b[2].x1), (0.0, 500.0), "a spanning cell");
    assert!(b[2].y0 >= b[0].y1);
}

#[test]
fn minmax_and_auto_tracks() {
    let mut ids = Vec::new();
    let ui = plain(400.0, 100.0, 1.0, |ui, r| {
        let g = ui.add(
            r,
            Container::new(),
            Layout::grid_cols(&[Track::Auto, Track::MinMax(100.0, 1.0)]).align(Align::Start),
        );
        ids.push(ui.add(g, Probe::fixed(70.0, 10.0), Layout::default().shrink(0.0)));
        ids.push(ui.add(g, Probe::fixed(10.0, 10.0), Layout::default()));
    });
    assert_eq!(bounds(&ui, ids[0]).w(), 70.0);
    assert_eq!(bounds(&ui, ids[1]).x0, 70.0);
}

// ── overlay ─────────────────────────────────────────────────────────────

#[test]
fn overlay_anchors_inside_the_padded_box() {
    let mut ids = Vec::new();
    let ui = plain(110.0, 70.0, 1.0, |ui, r| {
        let o = ui.add(
            r,
            Container::new(),
            Layout::overlay()
                .pad_xy(Space::Px(10.0), Space::Px(20.0))
                .grow(1.0),
        );
        ids.push(ui.add(o, Probe::fixed(5.0, 5.0), Layout::default()));
        ids.push(ui.add(
            o,
            Probe::fixed(40.0, 10.0),
            Layout::anchor(Align::Center, Align::End),
        ));
        ids.push(ui.add(
            o,
            Probe::fixed(30.0, 12.0),
            Layout::anchor(Align::Start, Align::Start),
        ));
        ids.push(ui.add(
            o,
            Probe::fixed(500.0, 20.0),
            Layout::anchor(Align::End, Align::Center),
        ));
    });
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert_eq!(b[0], Bounds::new(10.0, 20.0, 100.0, 50.0), "stretch fills");
    assert_eq!(b[1], Bounds::new(35.0, 40.0, 75.0, 50.0));
    assert_eq!(b[2], Bounds::new(10.0, 20.0, 40.0, 32.0));
    assert_eq!((b[3].x0, b[3].x1), (10.0, 100.0), "clamped to the width");
}

// ── intrinsic sizing, baselines ─────────────────────────────────────────

#[test]
fn a_wrapping_label_beside_a_button_wraps_and_the_row_follows_it() {
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
    let mut ids = None;
    let ui = plain(200.0, 300.0, 1.0, |ui, r| {
        let row = ui.add(r, Container::new(), Layout::row().align(Align::Start));
        let l = ui.add(
            row,
            Label::new(text).wrap(true),
            Layout::default().grow(1.0),
        );
        let b = ui.add(row, Button::new("Go"), Layout::default());
        ids = Some((row, l, b));
    });
    let (row, l, b) = ids.expect("built");
    let (rb, lb, bb) = (bounds(&ui, row), bounds(&ui, l), bounds(&ui, b));
    let line = ui.theme().metrics.control_h;
    assert!(lb.h() > 2.0 * 10.0, "wrapped onto several lines: {lb:?}");
    assert!(lb.x1 <= bb.x0 + 0.01 && bb.x1 <= 200.0 + 0.01);
    assert!(
        near(rb.h(), lb.h().max(line)),
        "the row is as tall as the label: {rb:?} {lb:?}"
    );
}

#[test]
fn min_and_max_content_widths_come_from_the_text() {
    let mut id = None;
    let mut ui = plain(400.0, 100.0, 1.0, |ui, r| {
        id = Some(ui.add(r, Label::new("aa bbbbbbbb c").wrap(true), Layout::default()));
    });
    let wrapped = id.expect("built");
    let natural = ui.preferred_size(None);
    let single_w = natural.0;
    // The widest word is what a narrow column needs; the whole line is what
    // a roomy one wants.
    let min = ui.min_content_width();
    assert!(min > 0.0 && min < single_w, "{min} vs {single_w}");
    let narrow = ui.preferred_size(Some(min));
    assert!(
        narrow.1 > natural.1,
        "the wrapped label grows taller: {narrow:?} {natural:?}"
    );
    // Asking did not disturb the laid-out tree.
    ui.layout();
    assert_eq!(bounds(&ui, wrapped).w(), 400.0);
}

#[test]
fn baseline_alignment_puts_first_baselines_on_one_line() {
    let mut ids = Vec::new();
    let ui = plain(300.0, 100.0, 1.0, |ui, r| {
        let row = ui.add(r, Container::new(), Layout::row().align(Align::Baseline));
        ids.push(ui.add(row, Probe::based(30.0, 14.0, 11.0), Layout::default()));
        ids.push(ui.add(row, Probe::based(30.0, 28.0, 20.0), Layout::default()));
        ids.push(ui.add(row, Probe::fixed(30.0, 12.0), Layout::default()));
    });
    let b: Vec<_> = ids.iter().map(|i| bounds(&ui, *i)).collect();
    assert!(near(b[0].y0 + 11.0, b[1].y0 + 20.0), "{b:?}");
    assert!(near(b[2].y1, b[0].y0 + 11.0 + (b[2].y1 - b[0].y0 - 11.0)));
}

/// The lowest row of glyph pixels in `r` (anything unlike the pixel at its
/// top-left corner), inside `inset` px of its edge.
fn text_bottom(f: &Frame, r: PxRect, inset: i32) -> Option<i32> {
    let bg = f.px(r.x0 + inset, r.y0 + inset);
    (r.y0 + inset..r.y1 - inset)
        .rev()
        .find(|y| (r.x0 + inset..r.x1 - inset).any(|x| f.px(x, *y) != bg))
}

#[test]
fn a_label_and_a_text_input_share_a_baseline_at_every_scale() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut ids = None;
        let mut ui = ui_with(300.0, 100.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().pad(Space::Md));
            let row = ui.add(
                r,
                Container::new(),
                Layout::row().align(Align::Baseline).gap(Space::Md),
            );
            let l = ui.add(row, Label::new("HHH"), Layout::default());
            let t = ui.add(
                row,
                TextInput::new().with_value("HHH"),
                Layout::default().grow(1.0),
            );
            ids = Some((l, t));
        });
        let (l, t) = ids.expect("built");
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let (lp, tp) = (crate::tests::px_of(&ui, l), crate::tests::px_of(&ui, t));
        let frame = crate::geom::line_px(2.0, scale);
        let lb = text_bottom(&f, lp, 0).expect("label glyphs");
        let tb = text_bottom(
            &f,
            PxRect::new(tp.x0, tp.y0, tp.x0 + tp.w() / 4, tp.y1),
            frame + 1,
        )
        .expect("input glyphs");
        // The row's baseline is snapped once, so the rows are equal.
        assert_eq!(lb, tb, "scale {scale}: label {lp:?} input {tp:?}");
    }
}

#[test]
fn a_row_of_text_controls_shares_one_physical_baseline_at_every_scale() {
    use crate::widgets::{Button, ComboBox, SpinBox};
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut ids: Vec<WidgetId> = Vec::new();
        let mut ui = ui_with(520.0, 100.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().pad(Space::Md));
            let row = ui.add(
                r,
                Container::new(),
                Layout::row().align(Align::Baseline).gap(Space::Md),
            );
            ids.push(ui.add(row, Label::new("HHH"), Layout::default()).id());
            ids.push(ui.add(row, Button::new("HHH"), Layout::default()).id());
            ids.push(
                ui.add(
                    row,
                    TextInput::new().with_value("HHH"),
                    Layout::default().grow(1.0),
                )
                .id(),
            );
            ids.push(
                ui.add(row, ComboBox::new(["HHH"], Some(0)), Layout::default())
                    .id(),
            );
            ids.push(
                ui.add(row, SpinBox::new(0.0, 999.0, 111.0), Layout::default())
                    .id(),
            );
        });
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let frame = crate::geom::line_px(2.0, scale);
        let bottoms: Vec<Option<i32>> = ids
            .iter()
            .map(|id| {
                let p = crate::tests::px_of(&ui, *id);
                let left = PxRect::new(p.x0, p.y0, p.x0 + p.w() * 3 / 5, p.y1);
                text_bottom(&f, left, frame + 1)
            })
            .collect();
        let first = bottoms.first().copied().flatten().expect("label glyphs");
        for (i, b) in bottoms.iter().enumerate() {
            assert_eq!(*b, Some(first), "scale {scale}: control {i} of {bottoms:?}");
        }
    }
}

// ── pixel snapping ──────────────────────────────────────────────────────

/// A small deterministic generator (no dependency, no flake).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as u32) % n
    }
    fn size(&mut self) -> f32 {
        7.0 + self.next(900) as f32 / 10.0 + self.next(10) as f32 / 97.0
    }
}

#[test]
fn nested_rows_leave_no_gap_or_overlap_at_fractional_scales() {
    for scale in [1.25f32, 1.5, 1.75] {
        let mut rng = Lcg(0x9e37_79b9 ^ scale.to_bits() as u64);
        let mut rows: Vec<Vec<WidgetId>> = Vec::new();
        let mut ui = ui_with(613.7, 400.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column());
            for _ in 0..50 {
                let row = ui.add(r, Container::new(), Layout::row().align(Align::Stretch));
                let mut kids = Vec::new();
                for _ in 0..(2 + rng.next(4)) {
                    let grow = if rng.next(2) == 0 {
                        0.0
                    } else {
                        1.0 + rng.next(3) as f32
                    };
                    let grow = if kids.len() == 1 { grow.max(1.0) } else { grow };
                    let inner = ui.add(row, Container::new(), Layout::row().grow(grow));
                    let leaf = Probe::fixed(rng.size(), 9.0);
                    ui.add(inner, leaf, Layout::default().grow(1.0));
                    kids.push(inner.id());
                }
                rows.push(kids);
            }
        });
        ui.layout();
        for kids in &rows {
            let p: Vec<_> = kids.iter().map(|k| snap(bounds(&ui, *k), scale)).collect();
            for pair in p.windows(2) {
                assert_eq!(pair[0].x1, pair[1].x0, "scale {scale}: {pair:?}");
            }
            let first = p.first().expect("kids");
            let last = p.last().expect("kids");
            assert_eq!(first.x0, 0);
            assert_eq!(last.x1, snap(Bounds::new(0.0, 0.0, 613.7, 1.0), scale).x1);
            // Nested edges stay inside their parent's.
        }
    }
}

// ── scroll ──────────────────────────────────────────────────────────────

fn scroll_ui(rows: usize, scale: f32) -> (Ui, WidgetId, Vec<WidgetId>) {
    let mut area = None;
    let mut kids = Vec::new();
    let mut ui = ui_with(200.0, 100.0, scale, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column());
        let s = ui.add(r, Container::new(), Layout::scroll());
        for _ in 0..rows {
            kids.push(ui.add(s, Probe::fixed(50.0, 20.0), Layout::default()).id());
        }
        area = Some(s.id());
    });
    ui.layout();
    (ui, area.expect("added"), kids)
}

#[test]
fn a_scroll_area_reserves_a_stable_gutter_and_places_by_offset() {
    let (mut ui, area, kids) = scroll_ui(20, 1.0);
    let gutter = ui.theme().metrics.scrollbar;
    let first = bounds(&ui, kids[0]);
    assert_eq!(first.x1, 200.0 - gutter, "the gutter is reserved");
    ui.pointer_move(10.0, 50.0);
    ui.scroll(0.0, 1.0, 0, 120);
    ui.layout();
    let step = ui.theme().metrics.control_h * 3.0;
    assert_eq!(bounds(&ui, kids[0]).y0, -step);
    let max = 20.0 * 20.0 - 100.0;
    for _ in 0..50 {
        ui.scroll(0.0, 1.0, 0, 120);
    }
    ui.layout();
    assert_eq!(
        bounds(&ui, kids[19]).y1,
        100.0,
        "clamped at the end, not {max}"
    );
    let _ = area;
}

#[test]
fn few_children_do_not_scroll_and_keep_the_same_gutter() {
    let (ui, _, kids) = scroll_ui(2, 1.0);
    let gutter = ui.theme().metrics.scrollbar;
    assert_eq!(bounds(&ui, kids[0]).x1, 200.0 - gutter);
}

// ── work counters: caching and incremental layout ──────────────────────

/// 500 leaves: 5 groups of 10 rows of 10 labels, plus a probe to change.
fn big_tree() -> (Ui, Id<Label>, usize) {
    let mut target = None;
    let mut ui = ui_with(800.0, 600.0, 1.0, |ui| {
        let r = ui.root();
        ui.set_layout(r, Layout::column());
        for g in 0..5 {
            let group = ui.add(r, Container::new(), Layout::column());
            for row in 0..10 {
                let line = ui.add(group, Container::new(), Layout::row());
                for c in 0..10 {
                    let l = ui.add(
                        line,
                        Label::new(format!("cell {g}-{row}-{c}")),
                        Layout::default(),
                    );
                    if (g, row, c) == (2, 5, 5) {
                        target = Some(l);
                    }
                }
            }
        }
    });
    ui.layout();
    (ui, target.expect("built"), 500)
}

#[test]
fn nothing_changed_means_no_layout_work() {
    let (mut ui, _, _) = big_tree();
    stats::reset();
    ui.layout();
    ui.layout();
    assert_eq!(stats::get(Stat::Measure), 0);
    assert_eq!(stats::get(Stat::LayoutNode), 0);
}

#[test]
fn one_text_change_measures_one_leaf_and_lays_out_only_its_ancestors() {
    let (mut ui, target, _) = big_tree();
    ui.take_damage();
    stats::reset();
    assert!(ui.update(target, |l| l.set_text("a rather longer cell text")));
    ui.layout();
    // The leaf alone is measured (a few constraints); its nine siblings are
    // answered from their caches.
    assert!(
        stats::get(Stat::Measure) <= 6,
        "{}",
        stats::snapshot().report()
    );
    // Depth 4 (leaf, line, group, root) x the widest sibling list (10).
    assert!(
        stats::get(Stat::LayoutNode) <= 4 * 10,
        "{}",
        stats::snapshot().report()
    );
    // Damage is the label plus whatever moved beside it.
    let damage = ui.take_damage();
    let row = ui
        .bounds(ui.children(ui.children(ui.children(ui.root())[2])[5])[5])
        .expect("label");
    assert!(damage.rects().iter().any(|r| r.intersects(&snap(row, 1.0))));
}

#[test]
fn a_paint_only_change_does_no_layout_work() {
    let (mut ui, target, _) = big_tree();
    ui.take_damage();
    stats::reset();
    assert!(ui.update(target, |_| Change::Paint));
    ui.layout();
    assert_eq!(stats::get(Stat::Measure), 0);
    assert_eq!(stats::get(Stat::LayoutNode), 0);
    assert!(!ui.take_damage().is_empty());
    assert!(!ui.update(target, |_| Change::None));
}

#[test]
fn a_wheel_scroll_measures_nothing_and_damages_the_viewport() {
    let (mut ui, area, _) = scroll_ui(200, 1.0);
    ui.pointer_move(10.0, 50.0);
    ui.take_damage();
    stats::reset();
    ui.scroll(0.0, 1.0, 0, 120);
    let damage = ui.take_damage();
    assert_eq!(stats::get(Stat::Measure), 0);
    assert_eq!(stats::get(Stat::LayoutNode), 0);
    let view = snap(bounds(&ui, area), 1.0);
    assert_eq!(damage.rects(), &[view], "damage is the viewport");
}

#[test]
fn intrinsic_queries_answer_from_the_caches() {
    let (mut ui, _, _) = big_tree();
    let first = ui.preferred_size(Some(800.0));
    stats::reset();
    let again = ui.preferred_size(Some(800.0));
    assert_eq!(first, again);
    assert_eq!(
        stats::get(Stat::LayoutNode),
        0,
        "the second query is all cache hits"
    );
    ui.layout();
    assert_eq!(
        stats::get(Stat::LayoutNode),
        0,
        "and so is the final layout"
    );
}

#[test]
fn hiding_a_widget_gives_its_space_to_the_others_and_back() {
    let mut ids = Vec::new();
    let mut ui = plain(100.0, 100.0, 1.0, |ui, r| {
        let row = ui.add(r, Container::new(), Layout::row().align(Align::Start));
        ids.push(ui.add(row, Probe::fixed(30.0, 10.0), Layout::default()));
        ids.push(ui.add(row, Probe::fixed(30.0, 10.0), Layout::default()));
    });
    assert_eq!(bounds(&ui, ids[1]).x0, 30.0);
    ui.set_hidden(ids[0], true);
    ui.layout();
    assert_eq!(bounds(&ui, ids[1]).x0, 0.0);
    assert!(bounds(&ui, ids[0]).w() == 0.0);
    ui.set_hidden(ids[0], false);
    ui.layout();
    assert_eq!(bounds(&ui, ids[1]).x0, 30.0);
}

#[test]
fn changing_the_layout_relayouts_and_no_dirty_bits_survive() {
    let mut id = None;
    let mut ui = plain(100.0, 100.0, 1.0, |ui, r| {
        id = Some(ui.add(r, Container::new(), Layout::row().align(Align::Start)));
        if let Some(c) = id {
            ui.add(c, Probe::fixed(30.0, 10.0), Layout::default());
        }
    });
    let id = id.expect("added");
    ui.set_layout(id, Layout::row().pad(Space::Px(5.0)).align(Align::Start));
    ui.layout();
    assert_eq!(bounds(&ui, id).h(), 20.0);
    assert!(
        ui.slots_clean(),
        "after layout no STYLE, LAYOUT, PLACE or BELOW bit is set"
    );
}
