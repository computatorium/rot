//! Layout description and its translation to taffy styles.
//!
//! [`Layout`] is what apps write: a small builder (`Layout::row().gap(..)`).
//! [`style_of`] is the one function that turns it, plus what the node's
//! widget and parent contribute, into the [`taffy::Style`] the engine in
//! `ui/layout.rs` runs flexbox and grid on. Everything is logical pixels.
//!
//! | `Layout`                    | `taffy::Style`                                   |
//! |-----------------------------|--------------------------------------------------|
//! | `Arrange::Flex` + direction | `Display::Flex`, `flex_direction`                |
//! | `Arrange::Grid { columns }` | `Display::Grid`, `repeat(n, minmax(0, 1fr))`     |
//! | `grid_cols(&[Track])`       | explicit column tracks                           |
//! | `Arrange::Overlay`          | one-cell grid, every child in cell (1, 1)        |
//! | `Arrange::Scroll`           | flex column, `overflow.y = Scroll`, stable gutter |
//! | `gap`, `pad`                | `gap`, `padding` (+ the widget's chrome inset)   |
//! | `align`, `justify`          | `align_items`, `justify_content`                 |
//! | `grow`, `shrink`, `width`…  | `flex_grow`, `flex_shrink`, `size`, `min_size`, `max_size` |
//!
//! Deliberate differences from CSS: `min_size` is always explicit (0 unless
//! set), so items may shrink below their content, as Rot's flex always did,
//! and a scroll area's classic scrollbar gutter is always reserved.

use taffy::prelude::{
    AlignItems, AlignSelf, Dimension, Display, FlexDirection, FlexWrap, GridPlacement,
    GridTemplateComponent, JustifyContent, LengthPercentage, LengthPercentageAuto, Line,
    MaxTrackSizingFunction, MinTrackSizingFunction, Rect, Size as TSize, Style, TaffyAuto,
    TrackSizingFunction, auto, fr, length, line, minmax, percent, span, zero,
};
use taffy::style::{Direction as TDirection, GridTemplateRepetition, Overflow};
use taffy::{Point, RepetitionCount};

use crate::theme::Metrics;
use crate::widget::Chrome;

/// A spacing value: a step of the theme's density scale, or explicit
/// logical pixels. Steps follow `appearance.density` live.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Space {
    #[default]
    None,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
    Px(f32),
}

impl Space {
    pub fn resolve(self, m: &Metrics) -> f32 {
        match self {
            Space::None => 0.0,
            Space::Xs => m.xs,
            Space::Sm => m.sm,
            Space::Md => m.md,
            Space::Lg => m.lg,
            Space::Xl => m.xl,
            Space::Xxl => m.xxl,
            Space::Px(v) => v,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    Row,
    #[default]
    Column,
}

/// Cross-axis alignment of children.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,
    /// Align the first text baselines of the children (a row of labels
    /// and controls). Items without a baseline use their bottom edge.
    Baseline,
}

/// Main-axis distribution of leftover space (when nothing grows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// A preferred size along one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    /// The content's intrinsic size.
    #[default]
    Auto,
    /// Fixed logical pixels.
    Px(f32),
}

/// One grid column ([`Layout::grid_cols`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Track {
    /// As wide as the widest cell needs.
    #[default]
    Auto,
    /// Fixed logical pixels.
    Px(f32),
    /// A share of the free width.
    Fr(f32),
    /// At least `min` logical px, at most `fr` shares of the free width.
    MinMax(f32, f32),
}

/// Most explicit columns a [`Layout`] can name (the description stays
/// `Copy`; further tracks are ignored).
pub const MAX_TRACKS: usize = 8;

/// How a node arranges its children.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Arrange {
    /// Flexbox line in one direction.
    #[default]
    Flex,
    /// Columns (equal unless [`Layout::grid_cols`] names them); rows as
    /// tall as their tallest cell.
    Grid { columns: u16 },
    /// Like `Flex` (column), with a vertical scroll offset and clipping.
    Scroll,
    /// Every child gets the inner bounds, placed at its measured size by
    /// its own [`Layout::anchor`] (`Stretch` fills that axis). Later
    /// children paint above earlier ones and are hit first: controls over
    /// a video, badges over an image.
    Overlay,
}

/// Where a child sits inside an overlay: horizontal, vertical.
pub type OverlayAnchor = (Align, Align);

/// Per-node layout properties. Builder methods keep call sites short:
/// `Layout::column().gap(Space::Sm).pad(Space::Md)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub arrange: Arrange,
    pub direction: Direction,
    pub gap: Space,
    pub pad_x: Space,
    pub pad_y: Space,
    pub align: Align,
    /// Overrides the parent's `align` for this node.
    pub align_self: Option<Align>,
    /// Where this node sits inside an [`Arrange::Overlay`] parent
    /// (horizontal, vertical).
    pub anchor: OverlayAnchor,
    pub justify: Justify,
    pub grow: f32,
    pub shrink: f32,
    pub width: Size,
    pub height: Size,
    pub min_w: f32,
    pub max_w: f32,
    pub min_h: f32,
    pub max_h: f32,
    /// Flex children wrap onto further lines when they do not fit.
    pub wrap: bool,
    /// Columns a grid cell spans.
    pub span: u16,
    tracks: [Track; MAX_TRACKS],
    track_count: u8,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            arrange: Arrange::Flex,
            direction: Direction::Column,
            gap: Space::None,
            pad_x: Space::None,
            pad_y: Space::None,
            align: Align::Stretch,
            align_self: None,
            anchor: (Align::Stretch, Align::Stretch),
            justify: Justify::Start,
            grow: 0.0,
            shrink: 1.0,
            width: Size::Auto,
            height: Size::Auto,
            min_w: 0.0,
            max_w: f32::INFINITY,
            min_h: 0.0,
            max_h: f32::INFINITY,
            wrap: false,
            span: 1,
            tracks: [Track::Auto; MAX_TRACKS],
            track_count: 0,
        }
    }
}

impl Layout {
    pub fn row() -> Layout {
        Layout {
            direction: Direction::Row,
            align: Align::Center,
            ..Layout::default()
        }
    }
    pub fn column() -> Layout {
        Layout::default()
    }
    /// `columns` equal columns.
    pub fn grid(columns: u16) -> Layout {
        Layout {
            arrange: Arrange::Grid {
                columns: columns.max(1),
            },
            ..Layout::default()
        }
    }
    /// Explicit columns, e.g. `[Track::Px(200.0), Track::Fr(1.0)]` for a
    /// form: a 200 px label column and controls filling the rest. Takes at
    /// most [`MAX_TRACKS`] tracks.
    pub fn grid_cols(tracks: &[Track]) -> Layout {
        let mut l = Layout::grid(u16::try_from(tracks.len().min(MAX_TRACKS)).unwrap_or(1));
        for (slot, t) in l.tracks.iter_mut().zip(tracks) {
            *slot = *t;
        }
        l.track_count = u8::try_from(tracks.len().min(MAX_TRACKS)).unwrap_or(0);
        l
    }
    /// Children stacked on top of each other (see [`Arrange::Overlay`]).
    pub fn overlay() -> Layout {
        Layout {
            arrange: Arrange::Overlay,
            ..Layout::default()
        }
    }
    /// A child of an overlay, placed at its measured size by this
    /// child-side anchor (`Stretch` fills that axis). Rows mirror `Start`
    /// and `End` horizontally for right-to-left.
    pub fn anchor(x: Align, y: Align) -> Layout {
        Layout {
            anchor: (x, y),
            ..Layout::default()
        }
    }
    /// Vertical scroll area.
    pub fn scroll() -> Layout {
        Layout {
            arrange: Arrange::Scroll,
            grow: 1.0,
            ..Layout::default()
        }
    }
    pub fn gap(mut self, g: Space) -> Layout {
        self.gap = g;
        self
    }
    pub fn pad(mut self, p: Space) -> Layout {
        self.pad_x = p;
        self.pad_y = p;
        self
    }
    pub fn pad_xy(mut self, x: Space, y: Space) -> Layout {
        self.pad_x = x;
        self.pad_y = y;
        self
    }
    pub fn align(mut self, a: Align) -> Layout {
        self.align = a;
        self
    }
    pub fn align_self(mut self, a: Align) -> Layout {
        self.align_self = Some(a);
        self
    }
    pub fn justify(mut self, j: Justify) -> Layout {
        self.justify = j;
        self
    }
    pub fn grow(mut self, g: f32) -> Layout {
        self.grow = g;
        self
    }
    pub fn shrink(mut self, s: f32) -> Layout {
        self.shrink = s;
        self
    }
    pub fn width(mut self, w: f32) -> Layout {
        self.width = Size::Px(w);
        self
    }
    pub fn height(mut self, h: f32) -> Layout {
        self.height = Size::Px(h);
        self
    }
    pub fn min_w(mut self, w: f32) -> Layout {
        self.min_w = w;
        self
    }
    pub fn max_w(mut self, w: f32) -> Layout {
        self.max_w = w;
        self
    }
    pub fn min_h(mut self, h: f32) -> Layout {
        self.min_h = h;
        self
    }
    pub fn max_h(mut self, h: f32) -> Layout {
        self.max_h = h;
        self
    }
    /// Let flex children wrap onto further lines (rows of chips, tags).
    pub fn wrap(mut self) -> Layout {
        self.wrap = true;
        self
    }
    /// A grid cell spanning `n` columns.
    pub fn span(mut self, n: u16) -> Layout {
        self.span = n.max(1);
        self
    }
    /// The explicit grid columns, if [`Layout::grid_cols`] named any.
    pub fn tracks(&self) -> &[Track] {
        self.tracks
            .get(..usize::from(self.track_count))
            .unwrap_or(&[])
    }
}

/// What a node's style depends on besides its own [`Layout`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct StyleCx<'a> {
    pub metrics: &'a Metrics,
    /// The surface mirrors rows (`direction: rtl` on every node).
    pub rtl: bool,
    /// Width reserved for a scroll area's classic scrollbar (0 for overlay
    /// bars).
    pub scrollbar: f32,
    /// The widget's own drawing space and minimum size.
    pub chrome: Chrome,
    /// Takes no space: hidden, or not the shown page of its parent.
    pub none: bool,
    /// How the parent arranges this node.
    pub parent: Option<Arrange>,
    /// The node is the root: it fills the surface.
    pub fill: Option<(f32, f32)>,
}

fn dim(v: f32) -> Dimension {
    length(v)
}

fn limit(v: f32) -> LengthPercentageAuto {
    length(v)
}

fn lp(v: f32) -> LengthPercentage {
    length(v)
}

/// A maximum size: the layout's own, else (for a child, when `bounded`) the
/// parent's size on that axis as far as the parent has a definite one, so a
/// box never outgrows its parent: wide content is clipped, not overflowed,
/// exactly as Rot's flex always clamped it.
fn max_limit(v: f32, bounded: bool) -> LengthPercentageAuto {
    if v.is_finite() {
        length(v)
    } else if bounded {
        percent(1.0)
    } else {
        auto()
    }
}

fn items(a: Align) -> AlignItems {
    match a {
        Align::Start => AlignItems::START,
        Align::Center => AlignItems::CENTER,
        Align::End => AlignItems::END,
        Align::Stretch => AlignItems::STRETCH,
        Align::Baseline => AlignItems::BASELINE,
    }
}

fn own(a: Align) -> AlignSelf {
    items(a)
}

fn justify_self(a: Align) -> AlignSelf {
    match a {
        Align::Baseline => AlignItems::STRETCH,
        a => items(a),
    }
}

fn content(j: Justify) -> JustifyContent {
    match j {
        Justify::Start => JustifyContent::START,
        Justify::Center => JustifyContent::CENTER,
        Justify::End => JustifyContent::END,
        Justify::SpaceBetween => JustifyContent::SPACE_BETWEEN,
    }
}

fn track(t: Track) -> GridTemplateComponent<String> {
    GridTemplateComponent::Single(match t {
        Track::Auto => TrackSizingFunction {
            min: MinTrackSizingFunction::AUTO,
            max: MaxTrackSizingFunction::AUTO,
        },
        Track::Px(v) => TrackSizingFunction {
            min: MinTrackSizingFunction::length(v),
            max: MaxTrackSizingFunction::length(v),
        },
        Track::Fr(f) => minmax(zero(), fr(f)),
        Track::MinMax(min, f) => minmax(length(min), fr(f)),
    })
}

/// The taffy style of a node. Pure: the same inputs give an equal style,
/// which is how the engine knows a restyle changed nothing.
pub(crate) fn style_of(l: &Layout, cx: &StyleCx<'_>) -> Style {
    let m = cx.metrics;
    let [il, it, ir, ib] = cx.chrome.inset;
    let (px, py) = (l.pad_x.resolve(m), l.pad_y.resolve(m));
    let in_scroll = cx.parent == Some(Arrange::Scroll);
    let mut s = Style {
        display: if cx.none {
            Display::None
        } else {
            Display::Flex
        },
        direction: if cx.rtl {
            TDirection::Rtl
        } else {
            TDirection::Ltr
        },
        size: TSize {
            width: match (cx.fill, l.width) {
                (Some((w, _)), _) => dim(w),
                (None, Size::Px(v)) => dim(v),
                (None, Size::Auto) => auto(),
            },
            height: match (cx.fill, l.height) {
                (Some((_, h)), _) => dim(h),
                (None, Size::Px(v)) => dim(v),
                (None, Size::Auto) => auto(),
            },
        },
        min_size: TSize {
            width: limit(l.min_w.max(cx.chrome.min.0 + 2.0 * px)),
            height: limit(l.min_h.max(cx.chrome.min.1 + 2.0 * py)),
        },
        max_size: TSize {
            width: max_limit(l.max_w, cx.parent.is_some()),
            // A scroll area's content is as tall as it wants.
            height: max_limit(l.max_h, cx.parent.is_some() && !in_scroll),
        },
        padding: Rect {
            left: lp(px + il),
            right: lp(px + ir),
            top: lp(py + it),
            bottom: lp(py + ib),
        },
        gap: TSize {
            width: lp(l.gap.resolve(m)),
            height: lp(l.gap.resolve(m)),
        },
        flex_grow: if in_scroll { 0.0 } else { l.grow },
        flex_shrink: if in_scroll { 0.0 } else { l.shrink },
        align_items: items(l.align),
        justify_content: content(l.justify),
        align_self: l.align_self.map(own),
        ..Style::DEFAULT
    };
    match l.arrange {
        Arrange::Flex | Arrange::Scroll => {
            s.flex_direction = match (l.arrange, l.direction) {
                (Arrange::Scroll, _) | (_, Direction::Column) => FlexDirection::Column,
                (_, Direction::Row) => FlexDirection::Row,
            };
            if l.wrap {
                s.flex_wrap = FlexWrap::Wrap;
            }
            if l.arrange == Arrange::Scroll {
                s.overflow = Point {
                    x: Overflow::Hidden,
                    y: Overflow::Scroll,
                };
                s.scrollbar_width = cx.scrollbar;
            }
        }
        Arrange::Grid { columns } => {
            s.display = if cx.none {
                Display::None
            } else {
                Display::Grid
            };
            s.grid_template_columns = match l.tracks() {
                [] => std::iter::once(GridTemplateComponent::Repeat(GridTemplateRepetition {
                    count: RepetitionCount::Count(columns.max(1)),
                    tracks: vec![minmax(zero(), fr(1.0))],
                    line_names: Vec::new(),
                }))
                .collect(),
                tracks => tracks.iter().map(|t| track(*t)).collect(),
            };
            s.justify_items = AlignItems::STRETCH;
        }
        Arrange::Overlay => {
            s.display = if cx.none {
                Display::None
            } else {
                Display::Grid
            };
            s.grid_template_columns
                .push(GridTemplateComponent::Single(minmax(zero(), fr(1.0))));
            s.grid_template_rows = s.grid_template_columns.clone();
        }
    }
    // What the parent's arrangement asks of this node.
    match cx.parent {
        Some(Arrange::Overlay) => {
            let cell = Line {
                start: line(1),
                end: GridPlacement::Auto,
            };
            s.grid_row = cell.clone();
            s.grid_column = cell;
            s.justify_self = Some(justify_self(l.anchor.0));
            s.align_self = Some(own(l.anchor.1));
        }
        Some(Arrange::Grid { .. }) if l.span > 1 => {
            s.grid_column = Line {
                start: GridPlacement::Auto,
                end: span(l.span),
            };
        }
        _ => {}
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> Metrics {
        Metrics::from_tokens(&crate::theme::builtin_tokens())
    }

    fn style(l: Layout, parent: Option<Arrange>) -> Style {
        let m = metrics();
        style_of(
            &l,
            &StyleCx {
                metrics: &m,
                rtl: false,
                scrollbar: 12.0,
                chrome: Chrome::default(),
                none: false,
                parent,
                fill: None,
            },
        )
    }

    #[test]
    fn row_and_column_map_to_flex() {
        let s = style(Layout::row().gap(Space::Px(5.0)), None);
        assert_eq!(s.display, Display::Flex);
        assert_eq!(s.flex_direction, FlexDirection::Row);
        assert_eq!(s.gap.width, lp(5.0));
        assert_eq!(
            style(Layout::column(), None).flex_direction,
            FlexDirection::Column
        );
    }

    #[test]
    fn min_size_is_explicit_zero() {
        let s = style(Layout::column(), None);
        assert_eq!(s.min_size.width, limit(0.0));
        assert_eq!(s.max_size.width, auto());
        let s = style(Layout::column().min_w(10.0).max_w(40.0), None);
        assert_eq!(
            (s.min_size.width, s.max_size.width),
            (limit(10.0), limit(40.0))
        );
    }

    #[test]
    fn scroll_reserves_a_stable_gutter_and_pins_children() {
        let s = style(Layout::scroll(), None);
        assert_eq!(s.overflow.y, Overflow::Scroll);
        assert_eq!(s.scrollbar_width, 12.0);
        let child = style(Layout::column().grow(1.0), Some(Arrange::Scroll));
        assert_eq!((child.flex_grow, child.flex_shrink), (0.0, 0.0));
    }

    #[test]
    fn grid_equal_and_explicit_columns() {
        let s = style(Layout::grid(3), None);
        assert_eq!(s.display, Display::Grid);
        assert_eq!(s.grid_template_columns.len(), 1, "one repeat()");
        let s = style(Layout::grid_cols(&[Track::Px(200.0), Track::Fr(1.0)]), None);
        assert_eq!(s.grid_template_columns.len(), 2);
        assert_eq!(
            Layout::grid_cols(&[Track::Auto; 12]).tracks().len(),
            MAX_TRACKS
        );
    }

    #[test]
    fn overlay_children_share_one_cell() {
        let child = style(
            Layout::anchor(Align::End, Align::Center),
            Some(Arrange::Overlay),
        );
        assert_eq!(child.grid_row.start, line(1));
        assert_eq!(child.grid_column.start, line(1));
        assert_eq!(child.justify_self, Some(AlignItems::END));
        assert_eq!(child.align_self, Some(AlignItems::CENTER));
    }

    #[test]
    fn hidden_and_rtl() {
        let m = metrics();
        let s = style_of(
            &Layout::row(),
            &StyleCx {
                metrics: &m,
                rtl: true,
                scrollbar: 0.0,
                chrome: Chrome::default(),
                none: true,
                parent: None,
                fill: None,
            },
        );
        assert_eq!(s.display, Display::None);
        assert_eq!(s.direction, TDirection::Rtl);
    }

    #[test]
    fn chrome_adds_padding_and_minimum() {
        let m = metrics();
        let s = style_of(
            &Layout::column().pad(Space::Px(2.0)),
            &StyleCx {
                metrics: &m,
                rtl: false,
                scrollbar: 0.0,
                chrome: Chrome {
                    inset: [0.0, 20.0, 0.0, 0.0],
                    min: (100.0, 20.0),
                },
                none: false,
                parent: None,
                fill: None,
            },
        );
        assert_eq!(s.padding.top, lp(22.0));
        assert_eq!(s.padding.left, lp(2.0));
        assert_eq!(s.min_size.width, limit(104.0));
    }
}
