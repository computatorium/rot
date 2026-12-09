use crate::geom::PxRect;
use crate::widget::{Access, PaintCx, Role, Widget};
use crate::widget::{Constraint, MeasureCx, Measured};

/// A 1 px rule in the `separator` colour, centred in its box. Horizontal
/// rules stretch across a column, vertical ones across a row.
pub struct Separator {
    vertical: bool,
}

impl Separator {
    pub fn horizontal() -> Separator {
        Separator { vertical: false }
    }
    pub fn vertical() -> Separator {
        Separator { vertical: true }
    }
}

impl Widget for Separator {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let t = cx.theme.metrics.border;
        if self.vertical {
            Measured::from((t, 0.0))
        } else {
            Measured::from((0.0, t))
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.separator);
        let Some(c) = look.bg else { return };
        let t = cx.line(cx.theme.metrics.border);
        let p = cx.px;
        let r = if self.vertical {
            let x = p.x0 + (p.w() - t) / 2;
            PxRect::new(x, p.y0, x + t, p.y1)
        } else {
            let y = p.y0 + (p.h() - t) / 2;
            PxRect::new(p.x0, y, p.x1, y + t)
        };
        cx.painter.fill(r, c);
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Separator,
            ..Access::default()
        }
    }
}
