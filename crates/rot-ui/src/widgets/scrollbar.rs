use crate::geom::{PxRect, px};
use crate::scrollbar::{self, Part, Thumb};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, PaintCx, Role, Widget};
use crate::widget::{Constraint, MeasureCx, Measured};

/// Standalone scrollbar for custom views: set the content and viewport
/// length (any unit) and read [`ScrollBar::offset`]; the user drags the
/// thumb or clicks the track to page. Emits [`Event::Changed`].
pub struct ScrollBar {
    vertical: bool,
    content: f32,
    viewport: f32,
    offset: f32,
    /// Line length for click-to-page overlap.
    line: f32,
    /// Distance from the thumb start to the grab point while dragging.
    grab: Option<i32>,
    /// Track/thumb geometry from the last paint (physical, window coords).
    geom: Option<(PxRect, Thumb)>,
}

impl ScrollBar {
    pub fn vertical() -> ScrollBar {
        ScrollBar::new(true)
    }
    pub fn horizontal() -> ScrollBar {
        ScrollBar::new(false)
    }
    fn new(vertical: bool) -> ScrollBar {
        ScrollBar {
            vertical,
            content: 0.0,
            viewport: 0.0,
            offset: 0.0,
            line: 20.0,
            grab: None,
            geom: None,
        }
    }
    pub fn set_range(&mut self, content: f32, viewport: f32) {
        self.content = content.max(0.0);
        self.viewport = viewport.max(0.0);
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }
    pub fn set_line(&mut self, line: f32) {
        self.line = line.max(1.0);
    }
    pub fn offset(&self) -> f32 {
        self.offset
    }
    pub fn set_offset(&mut self, o: f32) {
        self.offset = o.clamp(0.0, self.max_offset());
    }
    fn max_offset(&self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }
    fn axis(&self, x: f32, y: f32, scale: f32) -> i32 {
        px(if self.vertical { y } else { x }, scale)
    }
}

impl Widget for ScrollBar {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let t = cx.theme.metrics.scrollbar;
        if self.vertical {
            Measured::from((t, 0.0))
        } else {
            Measured::from((0.0, t))
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.scrollbar);
        let r = cx.px;
        let track = if self.vertical { r.h() } else { r.w() };
        let min = px(cx.theme.metrics.control_h / 2.0, cx.scale);
        self.geom = None;
        let Some(t) = scrollbar::thumb(track, self.viewport, self.content, self.offset, min) else {
            if !look.overlay
                && let Some(bg) = look.bg
            {
                cx.painter.fill(r, bg);
            }
            return;
        };
        let tr = if self.vertical {
            scrollbar::vertical_rects(r, t)
        } else {
            PxRect::new(r.x0 + t.pos, r.y0, r.x0 + t.pos + t.len, r.y1)
        };
        scrollbar::paint(
            cx.painter,
            &look,
            cx.line(cx.theme.metrics.bevel),
            r,
            tr,
            self.grab.is_some(),
        );
        self.geom = Some((r, t));
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let Some((track, t)) = self.geom else {
            return false;
        };
        let origin = if self.vertical { track.y0 } else { track.x0 };
        let len = if self.vertical { track.h() } else { track.w() };
        match ev {
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let at = self.axis(*x, *y, cx.scale) - origin;
                match scrollbar::part(t, at) {
                    Part::Thumb => self.grab = Some(at - t.pos),
                    p => {
                        let o = scrollbar::page_to(
                            self.offset,
                            self.viewport,
                            self.line,
                            self.max_offset(),
                            p,
                        );
                        if o != self.offset {
                            self.offset = o;
                            cx.emit(Event::Changed(cx.id));
                        }
                    }
                }
                cx.repaint();
                true
            }
            Input::PointerMove { x, y, .. } => {
                if let Some(g) = self.grab {
                    let at = self.axis(*x, *y, cx.scale) - origin;
                    let o = scrollbar::offset_at(len, t.len, at - g, self.max_offset());
                    if o != self.offset {
                        self.offset = o;
                        cx.emit(Event::Changed(cx.id));
                    }
                    cx.repaint();
                    return true;
                }
                false
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => {
                self.grab = None;
                cx.repaint();
                true
            }
            _ => false,
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::ScrollBar,
            value: Some(format!("{:.0}", self.offset)),
            ..Access::default()
        }
    }
}
