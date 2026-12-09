//! History plots for system data: [`Sparkline`] (one compact line) and
//! [`LineChart`] (several series over grid lines). No axes, no legends:
//! the app labels them with ordinary labels. Data lives in fixed-capacity
//! ring buffers; the newest sample is at the right edge. Lines are 1 px
//! (whole physical pixels at every scale) through pixel centres, so flat
//! runs are crisp; slopes are anti-aliased by tiny-skia.

use crate::widget::{Constraint, MeasureCx, Measured};
use std::collections::VecDeque;
use std::fmt::Write as _;

use rot_theme::Rgba;

use crate::geom::{PxRect, px};
use crate::theme::Tone;
use crate::widget::{Access, PaintCx, Role, Widget};

use super::{text_origin, trough, within};

/// A ring buffer of samples with a fixed capacity.
#[derive(Clone, Debug, Default, PartialEq)]
struct History {
    cap: usize,
    data: VecDeque<f32>,
}

impl History {
    fn new(cap: usize) -> History {
        let cap = cap.max(2);
        History {
            cap,
            data: VecDeque::with_capacity(cap),
        }
    }
    fn push(&mut self, v: f32) -> bool {
        if !v.is_finite() {
            return false;
        }
        if self.data.len() == self.cap {
            self.data.pop_front();
        }
        self.data.push_back(v);
        true
    }
    fn min_max(&self) -> Option<(f32, f32)> {
        self.data.iter().fold(None, |acc, &v| match acc {
            None => Some((v, v)),
            Some((a, b)) => Some((a.min(v), b.max(v))),
        })
    }
}

/// The plotted range: fixed, or the data's own with a flat line centred.
fn resolve_range(fixed: Option<(f32, f32)>, data: Option<(f32, f32)>) -> (f32, f32) {
    let (lo, hi) = fixed.or(data).unwrap_or((0.0, 1.0));
    if hi - lo > f32::EPSILON * hi.abs().max(1.0) {
        (lo, hi)
    } else {
        (lo - 0.5, hi + 0.5)
    }
}

/// Physical pixel (column, row) of every sample of `data` inside `inner`
/// (top-left of the `lw`-wide line), newest at the right.
pub(crate) fn plot_points(
    data: &VecDeque<f32>,
    cap: usize,
    range: (f32, f32),
    inner: PxRect,
    lw: i32,
) -> impl Iterator<Item = (i32, i32)> + '_ {
    let (lo, hi) = range;
    let free_x = (inner.w() - lw).max(0) as f32;
    let free_y = (inner.h() - lw).max(0) as f32;
    let first = cap.saturating_sub(data.len());
    let span = cap.saturating_sub(1).max(1) as f32;
    data.iter().enumerate().map(move |(i, &v)| {
        let slot = (first + i) as f32 / span;
        let n = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        (
            inner.x0 + crate::geom::px(slot * free_x, 1.0),
            inner.y0 + crate::geom::px((1.0 - n) * free_y, 1.0),
        )
    })
}

/// Draw the history `data` as a polyline of `lw` px in `c`, clipped to
/// `inner`. One sample is a dot; more are rasterized into `line` once and
/// blitted until the data or the box changes.
fn polyline(
    cx: &mut PaintCx<'_, '_>,
    line: &mut super::Glyph,
    inner: PxRect,
    plot: (&VecDeque<f32>, usize, (f32, f32)),
    lw: i32,
    c: Rgba,
) {
    let (data, cap, range) = plot;
    let mut pts = plot_points(data, cap, range, inner, lw);
    match (pts.next(), data.len()) {
        (None, _) => {}
        (Some((x, y)), 1) => cx.painter.fill(PxRect::new(x, y, x + lw, y + lw), c),
        _ => line.draw(cx.painter, inner, c, Some(lw as f32), |_, _| {
            let half = lw as f32 / 2.0;
            let mut pb = tiny_skia::PathBuilder::new();
            for (i, (x, y)) in plot_points(data, cap, range, inner, lw).enumerate() {
                let (fx, fy) = ((x - inner.x0) as f32 + half, (y - inner.y0) as f32 + half);
                if i == 0 {
                    pb.move_to(fx, fy);
                } else {
                    pb.line_to(fx, fy);
                }
            }
            pb.finish()
        }),
    }
}

/// A compact history line in a trough (CPU, network). `push` a sample per
/// update; the range is the data's own unless fixed with [`Sparkline::range`].
pub struct Sparkline {
    hist: History,
    range: Option<(f32, f32)>,
    tone: Tone,
    name: String,
    line: super::Glyph,
}

impl Sparkline {
    /// Keeps the last `capacity` samples (at least 2).
    pub fn new(capacity: usize) -> Sparkline {
        Sparkline {
            hist: History::new(capacity),
            range: None,
            tone: Tone::Normal,
            name: String::new(),
            line: super::Glyph::default(),
        }
    }
    /// Fixed range (`0.0, 1.0` for fractions); values outside are clamped.
    pub fn range(mut self, min: f32, max: f32) -> Sparkline {
        self.range = Some((min, max));
        self
    }
    /// `None` = auto (the data's min and max).
    pub fn set_range(&mut self, r: Option<(f32, f32)>) -> bool {
        let changed = r != self.range;
        self.range = r;
        self.line.clear();
        changed
    }
    /// Line colour.
    pub fn tone(mut self, t: Tone) -> Sparkline {
        self.tone = t;
        self
    }
    pub fn set_tone(&mut self, t: Tone) -> bool {
        let changed = t != self.tone;
        self.tone = t;
        changed
    }
    /// Accessible name.
    pub fn name(mut self, n: impl Into<String>) -> Sparkline {
        self.name = n.into();
        self
    }
    /// Append a sample (dropping the oldest when full); non-finite samples
    /// are ignored (false).
    pub fn push(&mut self, v: f32) -> bool {
        self.line.clear();
        self.hist.push(v)
    }
    pub fn clear(&mut self) -> bool {
        let changed = !self.hist.data.is_empty();
        self.hist.data.clear();
        self.line.clear();
        changed
    }
    pub fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.hist.data.iter().copied()
    }
    pub fn capacity(&self) -> usize {
        self.hist.cap
    }
}

impl Widget for Sparkline {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        Measured::from((m.control_h * 3.0, m.bar_h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.meter);
        let px = cx.px;
        let inner = trough(cx, &look, px);
        let lw = cx.line(cx.theme.metrics.border);
        let r = resolve_range(self.range, self.hist.min_max());
        let c = cx.tone(&look, self.tone);
        let plot = (&self.hist.data, self.hist.cap, r);
        polyline(cx, &mut self.line, inner, plot, lw, c);
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Figure,
            label: (!self.name.is_empty()).then(|| self.name.clone()),
            value: self.hist.data.back().map(|v| format!("{v}")),
            ..Access::default()
        }
    }
}

/// One line of a [`LineChart`].
struct Series {
    label: String,
    tone: Tone,
    hist: History,
    line: super::Glyph,
}

/// Several history lines over horizontal grid lines, sharing one range
/// (Monitor's Resources). No axes or legend; optional range labels (the
/// top and bottom values) in the corners.
pub struct LineChart {
    cap: usize,
    series: Vec<Series>,
    range: Option<(f32, f32)>,
    grid: u32,
    labels: bool,
    unit: String,
    decimals: usize,
    name: String,
    /// The range labels, formatted into buffers kept between paints.
    hi_text: String,
    lo_text: String,
}

impl LineChart {
    /// Every series keeps the last `capacity` samples (at least 2).
    pub fn new(capacity: usize) -> LineChart {
        LineChart {
            cap: capacity.max(2),
            series: Vec::new(),
            range: None,
            grid: 4,
            labels: false,
            unit: String::new(),
            decimals: 0,
            name: String::new(),
            hi_text: String::new(),
            lo_text: String::new(),
        }
    }
    /// Add a series (builder).
    pub fn series(mut self, label: impl Into<String>, tone: Tone) -> LineChart {
        self.add_series(label, tone);
        self
    }
    /// Add a series; returns its index.
    pub fn add_series(&mut self, label: impl Into<String>, tone: Tone) -> usize {
        self.series.push(Series {
            label: label.into(),
            tone,
            hist: History::new(self.cap),
            line: super::Glyph::default(),
        });
        self.series.len() - 1
    }
    pub fn series_count(&self) -> usize {
        self.series.len()
    }
    /// Fixed range; values outside are clamped.
    pub fn range(mut self, min: f32, max: f32) -> LineChart {
        self.range = Some((min, max));
        self
    }
    /// `None` = auto (min and max over all series).
    pub fn set_range(&mut self, r: Option<(f32, f32)>) -> bool {
        let changed = r != self.range;
        self.range = r;
        self.clear_lines();
        changed
    }
    /// The plot is divided into `n` bands by `n - 1` grid lines (default 4;
    /// 0 or 1 = none).
    pub fn grid(mut self, n: u32) -> LineChart {
        self.grid = n;
        self
    }
    /// Show the top and bottom of the range in the left corners.
    pub fn labels(mut self, on: bool) -> LineChart {
        self.labels = on;
        self
    }
    /// Text after range labels (`"%"`).
    pub fn unit(mut self, u: impl Into<String>) -> LineChart {
        self.unit = u.into();
        self
    }
    /// Digits after the point in range labels.
    pub fn decimals(mut self, d: usize) -> LineChart {
        self.decimals = d;
        self
    }
    /// Accessible name.
    pub fn name(mut self, n: impl Into<String>) -> LineChart {
        self.name = n.into();
        self
    }
    /// Append a sample to one series; false if the index or value is bad.
    pub fn push(&mut self, series: usize, v: f32) -> bool {
        self.clear_lines();
        self.series.get_mut(series).is_some_and(|s| s.hist.push(v))
    }
    /// Append one sample per series, in order; true if any was taken.
    pub fn push_all(&mut self, vs: &[f32]) -> bool {
        self.clear_lines();
        let mut any = false;
        for (s, v) in self.series.iter_mut().zip(vs) {
            any |= s.hist.push(*v);
        }
        any
    }
    pub fn clear(&mut self) -> bool {
        self.clear_lines();
        let mut any = false;
        for s in &mut self.series {
            any |= !s.hist.data.is_empty();
            s.hist.data.clear();
        }
        any
    }
    pub fn values(&self, series: usize) -> impl Iterator<Item = f32> + '_ {
        self.series
            .get(series)
            .into_iter()
            .flat_map(|s| s.hist.data.iter().copied())
    }

    /// Every line shares the range, so any data change redraws them all.
    fn clear_lines(&mut self) {
        for s in &mut self.series {
            s.line.clear();
        }
    }

    fn data_range(&self) -> Option<(f32, f32)> {
        self.series
            .iter()
            .filter_map(|s| s.hist.min_max())
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
    }

    /// `v` with the unit, written over `buf`.
    fn fmt_into(&self, buf: &mut String, v: f32) {
        buf.clear();
        // Writing to a `String` cannot fail.
        let _ = write!(buf, "{v:.*}{}", self.decimals, self.unit);
    }
}

impl Widget for LineChart {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        Measured::from((m.control_h * 10.0, m.control_h * 4.0))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.meter);
        let p = cx.px;
        let inner = trough(cx, &look, p);
        let lw = cx.line(cx.theme.metrics.border);
        let n = self.grid.max(1) as i32;
        for k in 1..n {
            let y = inner.y0 + (k * inner.h() + n / 2) / n;
            cx.painter
                .fill(PxRect::new(inner.x0, y, inner.x1, y + lw), look.border);
        }
        let r = resolve_range(self.range, self.data_range());
        if self.labels {
            let s = cx.scale;
            let pad = px(look.pad_x, s);
            let c = look.muted;
            let (mut hi, mut lo) = (
                std::mem::take(&mut self.hi_text),
                std::mem::take(&mut self.lo_text),
            );
            self.fmt_into(&mut hi, r.1);
            self.fmt_into(&mut lo, r.0);
            let face = cx.theme.text_style(&look);
            let l = cx.text.layout_cached(&hi, face, None, s);
            let (x, _) = text_origin(within(inner, s), inner, pad, &l, s);
            cx.painter.text(cx.text, &l, x, inner.y0 as f32, c);
            let l = cx.text.layout_cached(&lo, face, None, s);
            let y = inner.y1 as f32 - crate::geom::px(l.height() * s, 1.0) as f32;
            cx.painter.text(cx.text, &l, x, y, c);
            (self.hi_text, self.lo_text) = (hi, lo);
        }
        for s in &mut self.series {
            let c = cx.tone(&look, s.tone);
            let plot = (&s.hist.data, self.cap, r);
            polyline(cx, &mut s.line, inner, plot, lw, c);
        }
    }

    fn access(&self) -> Access {
        let value = self
            .series
            .iter()
            .filter_map(|s| {
                let v = *s.hist.data.back()?;
                Some(format!("{} {v:.*}{}", s.label, self.decimals, self.unit))
            })
            .collect::<Vec<_>>()
            .join(", ");
        Access {
            role: Role::Figure,
            label: (!self.name.is_empty()).then(|| self.name.clone()),
            value: (!value.is_empty()).then_some(value),
            ..Access::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_keeps_the_newest_and_ignores_bad_samples() {
        let mut h = History::new(3);
        for v in [1.0, 2.0, 3.0, 4.0] {
            assert!(h.push(v));
        }
        assert!(!h.push(f32::NAN));
        assert_eq!(h.data, [2.0, 3.0, 4.0]);
        assert_eq!(h.min_max(), Some((2.0, 4.0)));
    }

    #[test]
    fn points_fill_the_box_newest_right_and_stay_inside() {
        let inner = PxRect::new(10, 20, 110, 40);
        let data: VecDeque<f32> = [0.0, 1.0].into_iter().collect();
        // Capacity 5: two samples sit in the last two of five slots.
        let p: Vec<_> = plot_points(&data, 5, (0.0, 1.0), inner, 1).collect();
        assert_eq!(p, vec![(84, 39), (109, 20)]);
        let p: Vec<_> = plot_points(&data, 2, (0.0, 1.0), inner, 2).collect();
        assert_eq!(p, vec![(10, 38), (108, 20)]);
        assert_eq!(resolve_range(None, Some((3.0, 3.0))), (2.5, 3.5));
    }
}
