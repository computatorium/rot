//! A read-only level meter drawn with the painter: sunken trough, a bar
//! that turns warning and urgent colour with the level.
//! ROT-GAP(monitor-history): no history yet; rot-ui's `LevelMeter`
//! (same features as this widget), `Sparkline` and `LineChart` replace it.

use rot_ui::geom::PxRect;
use rot_ui::{Access, Cx, PaintCx, Role, Widget};

pub struct Meter {
    frac: f32,
    label: String,
}

impl Meter {
    pub fn new(label: impl Into<String>) -> Meter {
        Meter {
            frac: 0.0,
            label: label.into(),
        }
    }

    /// 0.0 to 1.0. Returns whether the picture changes.
    pub fn set(&mut self, frac: f32) -> bool {
        let f = if frac.is_finite() {
            frac.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let changed = (f - self.frac).abs() > 0.002;
        if changed {
            self.frac = f;
        }
        changed
    }

    #[cfg(test)]
    pub fn frac(&self) -> f32 {
        self.frac
    }
}

/// How full the bar is in whole pixels of an inner width.
pub fn fill_px(frac: f32, inner: i32) -> i32 {
    ((frac.clamp(0.0, 1.0) * inner as f32).round() as i32).clamp(0, inner.max(0))
}

impl Widget for Meter {
    fn measure(&mut self, cx: &mut Cx<'_>, _max_w: Option<f32>) -> (f32, f32) {
        (80.0, (cx.theme.metrics.control_h * 0.6).round())
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let c = &cx.theme.tokens.colors;
        let p = cx.px;
        let b = cx.line(cx.theme.metrics.border);
        cx.painter.fill(p, c.sunken);
        cx.painter.frame(p, b, c.separator);
        let inner = PxRect::new(p.x0 + b, p.y0 + b, p.x1 - b, p.y1 - b);
        let w = fill_px(self.frac, inner.w());
        if w > 0 {
            let col = if self.frac >= 0.9 {
                c.urgent
            } else if self.frac >= 0.75 {
                c.warning
            } else {
                c.selection
            };
            cx.painter
                .fill(PxRect::new(inner.x0, inner.y0, inner.x0 + w, inner.y1), col);
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Label,
            label: Some(self.label.clone()),
            value: Some(format!("{:.0}%", self.frac * 100.0)),
            ..Access::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_is_whole_pixels_and_clamped() {
        assert_eq!(fill_px(0.0, 100), 0);
        assert_eq!(fill_px(0.5, 100), 50);
        assert_eq!(fill_px(0.333, 100), 33);
        assert_eq!(fill_px(2.0, 100), 100);
        assert_eq!(fill_px(-1.0, 100), 0);
        assert_eq!(fill_px(0.5, 0), 0);
    }

    #[test]
    fn set_ignores_noise_and_bad_numbers() {
        let mut m = Meter::new("cpu");
        assert!(m.set(0.5));
        assert!(!m.set(0.5001));
        assert!(m.set(f32::NAN));
        assert_eq!(m.frac(), 0.0);
        assert!(m.set(7.0));
        assert_eq!(m.frac(), 1.0);
    }
}
