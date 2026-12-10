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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,

    Baseline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    #[default]
    Auto,

    Px(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Track {
    #[default]
    Auto,

    Px(f32),

    Fr(f32),

    MinMax(f32, f32),
}

pub const MAX_TRACKS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Arrange {
    #[default]
    Flex,

    Grid {
        columns: u16,
    },

    Scroll,

    Overlay,
}

pub type OverlayAnchor = (Align, Align);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub arrange: Arrange,
    pub direction: Direction,
    pub gap: Space,
    pub pad_x: Space,
    pub pad_y: Space,
    pub align: Align,

    pub align_self: Option<Align>,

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

    pub wrap: bool,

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

    pub fn grid(columns: u16) -> Layout {
        Layout {
            arrange: Arrange::Grid {
                columns: columns.max(1),
            },
            ..Layout::default()
        }
    }

    pub fn grid_cols(tracks: &[Track]) -> Layout {
        let mut l = Layout::grid(u16::try_from(tracks.len().min(MAX_TRACKS)).unwrap_or(1));
        for (slot, t) in l.tracks.iter_mut().zip(tracks) {
            *slot = *t;
        }
        l.track_count = u8::try_from(tracks.len().min(MAX_TRACKS)).unwrap_or(0);
        l
    }

    pub fn overlay() -> Layout {
        Layout {
            arrange: Arrange::Overlay,
            ..Layout::default()
        }
    }

    pub fn anchor(x: Align, y: Align) -> Layout {
        Layout {
            anchor: (x, y),
            ..Layout::default()
        }
    }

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

    pub fn wrap(mut self) -> Layout {
        self.wrap = true;
        self
    }

    pub fn span(mut self, n: u16) -> Layout {
        self.span = n.max(1);
        self
    }

    pub fn tracks(&self) -> &[Track] {
        self.tracks
            .get(..usize::from(self.track_count))
            .unwrap_or(&[])
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StyleCx<'a> {
    pub metrics: &'a Metrics,

    pub rtl: bool,

    pub scrollbar: f32,

    pub chrome: Chrome,

    pub none: bool,

    pub parent: Option<Arrange>,

    pub parent_vertical: bool,

    pub fill: Option<(f32, f32)>,

    pub leaf: bool,
}

fn dim(v: f32) -> Dimension {
    length(v)
}

fn limit(v: f32, content: bool) -> LengthPercentageAuto {
    if content && v <= 0.0 {
        auto()
    } else {
        length(v)
    }
}

fn lp(v: f32) -> LengthPercentage {
    length(v)
}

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

pub(crate) fn style_of(l: &Layout, cx: &StyleCx<'_>) -> Style {
    let m = cx.metrics;
    let [il, it, ir, ib] = cx.chrome.inset;
    let (px, py) = (l.pad_x.resolve(m), l.pad_y.resolve(m));
    let in_scroll = cx.parent == Some(Arrange::Scroll);
    let rigid = cx.parent_vertical && !cx.leaf && l.arrange != Arrange::Scroll && l.grow <= 0.0;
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
            width: limit(l.min_w.max(cx.chrome.min.0 + 2.0 * px), cx.leaf),
            height: limit(l.min_h.max(cx.chrome.min.1 + 2.0 * py), cx.leaf),
        },
        max_size: TSize {
            width: max_limit(l.max_w, cx.parent.is_some()),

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
        flex_shrink: if in_scroll || rigid { 0.0 } else { l.shrink },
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
