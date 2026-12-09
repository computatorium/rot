use crate::geom::{Bounds, PxRect, snap};
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Event, ImeState, Input, Key, PaintCx, Role, Widget,
};
use crate::widget::{Constraint, MeasureCx, Measured};

use super::TextInput;

/// A [`TextInput`] for filtering and searching: "Search" placeholder, a
/// clear button (×) while it holds text, Esc clears (and, when already
/// empty, is not consumed, so it reaches the app as [`Event::Cancel`]).
/// Emits [`Event::Changed`] (typing and clearing) and
/// [`Event::Submitted`] (Enter). Up/Down are not consumed: they reach the
/// app as [`Event::Key`] to move into the results.
pub struct SearchField {
    input: TextInput,
    over_clear: bool,
    cross: super::Glyph,
}

impl Default for SearchField {
    fn default() -> Self {
        SearchField::new()
    }
}

impl SearchField {
    pub fn new() -> SearchField {
        SearchField {
            input: TextInput::new().placeholder("Search"),
            over_clear: false,
            cross: super::Glyph::default(),
        }
    }
    pub fn placeholder(mut self, p: impl Into<String>) -> SearchField {
        self.input = self.input.placeholder(p);
        self
    }
    pub fn value(&self) -> &str {
        self.input.value()
    }
    /// Replace the text; true if it changed.
    pub fn set_value(&mut self, t: impl Into<String>) -> bool {
        self.input.set_value(t)
    }
    /// The field inside (caret, selection).
    pub fn input(&self) -> &TextInput {
        &self.input
    }
    pub fn input_mut(&mut self) -> &mut TextInput {
        &mut self.input
    }

    /// The clear button: a square at the right end (logical).
    fn clear_box(b: Bounds) -> Bounds {
        Bounds::new((b.x1 - b.h()).max(b.x0), b.y0, b.x1, b.y1)
    }

    fn clear(&mut self, cx: &mut Cx<'_>) {
        if self.input.set_value("") {
            cx.emit(Event::Changed(cx.id));
        }
        self.over_clear = false;
        cx.repaint();
    }
}

/// The × in a `side` square: two diagonals `lw` wide, inset by half of it.
pub(super) fn cross(side: f32, lw: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    let (a, z) = (lw / 2.0, side - lw / 2.0);
    pb.move_to(a, a);
    pb.line_to(z, z);
    pb.move_to(z, a);
    pb.line_to(a, z);
    pb.finish()
}

impl Widget for SearchField {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        self.input.measure(cx, c)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let empty = self.input.value().is_empty();
        self.input.reserve_right = if empty { 0.0 } else { cx.bounds.h() };
        self.input.paint(cx);
        if empty {
            return;
        }
        let look = cx.look(&cx.theme.input);
        let r = snap(Self::clear_box(cx.bounds), cx.scale);
        let lw = cx.line(1.0);
        // The × : two diagonals in a centred square of ~30 % of the height.
        let side = (crate::geom::px(r.h() as f32 * 0.3, 1.0)).max(3);
        let x0 = r.x0 + (r.w() - side) / 2;
        let y0 = r.y0 + (r.h() - side) / 2;
        let area = PxRect::new(x0, y0, x0 + side, y0 + side);
        let c = if self.over_clear && !cx.disabled {
            look.fg
        } else {
            look.muted
        };
        self.cross
            .draw(cx.painter, area, c, Some(lw as f32), |side, _| {
                cross(side, lw as f32)
            });
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let empty = self.input.value().is_empty();
        let on_clear = |x: f32, y: f32| !empty && Self::clear_box(cx.bounds).contains(x, y);
        match ev {
            Input::PointerMove { x, y } => {
                let over = on_clear(*x, *y);
                if over != self.over_clear {
                    self.over_clear = over;
                    cx.repaint();
                }
                self.input.input(cx, ev) || over
            }
            Input::PointerLeave => {
                if self.over_clear {
                    self.over_clear = false;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if on_clear(*x, *y) => {
                self.clear(cx);
                cx.request_focus();
                true
            }
            Input::Key(k) if k.key == Key::Escape && k.mods == Default::default() => {
                if empty {
                    return false;
                }
                self.clear(cx);
                true
            }
            _ => self.input.input(cx, ev),
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        if self.over_clear {
            CursorShape::Pointer
        } else {
            CursorShape::Text
        }
    }

    fn invalidate(&mut self) {
        self.input.invalidate();
    }

    fn access(&self) -> Access {
        Access {
            role: Role::SearchInput,
            ..self.input.access()
        }
    }

    fn ime(&self) -> Option<ImeState> {
        self.input.ime()
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        self.input.form_value()
    }
}
