use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Plane,
    Hue,
    Alpha,
    Hex,
    Red,
    Green,
    Blue,
    Opacity,
}

impl Part {
    pub(super) fn is_text(self) -> bool {
        !matches!(self, Part::Plane | Part::Hue | Part::Alpha)
    }

    pub(super) fn tip(self) -> &'static str {
        match self {
            Part::Plane => "Saturation and value",
            Part::Hue => "Hue",
            Part::Alpha => "Opacity",
            Part::Hex => "Colour as hex, rgb(), hsl() or oklch()",
            Part::Red => "Red",
            Part::Green => "Green",
            Part::Blue => "Blue",
            Part::Opacity => "Opacity (0 to 255)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerGeometry {
    pub plane: Bounds,
    pub hue: Bounds,

    pub alpha: Bounds,
    pub hex: Bounds,
    pub swatch: Bounds,
    pub channels: [Bounds; 4],
    pub with_alpha: bool,
    pub size: (f32, f32),
}

impl PickerGeometry {
    pub fn new(at: Bounds, m: &crate::theme::Metrics, with_alpha: bool) -> PickerGeometry {
        let (h, gap) = (m.control_h, m.sm);
        let side = h * 8.0;
        let strip = m.chip_h;
        let w = side + gap + strip;
        let (x0, mut y) = (at.x0, at.y0);
        let plane = Bounds::new(x0, y, x0 + side, y + side);
        let hue = Bounds::new(x0 + side + gap, y, x0 + w, y + side);
        y += side + gap;
        let alpha = if with_alpha {
            let a = Bounds::new(x0, y, x0 + w, y + strip);
            y += strip + gap;
            a
        } else {
            Bounds::new(x0, y, x0, y)
        };
        let swatch_w = m.swatch_w;
        let hex = Bounds::new(x0, y, x0 + w - swatch_w - gap, y + h);
        let swatch = Bounds::new(x0 + w - swatch_w, y, x0 + w, y + h);
        y += h + gap;
        let n = if with_alpha { 4.0 } else { 3.0 };
        let cw = ((w - (n - 1.0) * gap) / n).floor();
        let mut channels = [Bounds::new(x0, y, x0, y); 4];
        for (i, c) in channels.iter_mut().enumerate() {
            let cx0 = x0 + (cw + gap) * i as f32;
            *c = Bounds::new(cx0, y, cx0 + cw, y + h);
        }
        PickerGeometry {
            plane,
            hue,
            alpha,
            hex,
            swatch,
            channels,
            with_alpha,
            size: (w, y + h - at.y0),
        }
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let n = if self.with_alpha { 4 } else { 3 };
        let chan = [Part::Red, Part::Green, Part::Blue, Part::Opacity];
        if self.plane.contains(x, y) {
            Some(Part::Plane)
        } else if self.hue.contains(x, y) {
            Some(Part::Hue)
        } else if self.with_alpha && self.alpha.contains(x, y) {
            Some(Part::Alpha)
        } else if self.hex.contains(x, y) {
            Some(Part::Hex)
        } else {
            self.channels
                .iter()
                .zip(chan)
                .take(n)
                .find(|(b, _)| b.contains(x, y))
                .map(|(_, p)| p)
        }
    }

    pub fn bounds_of(&self, p: Part) -> Bounds {
        match p {
            Part::Plane => self.plane,
            Part::Hue => self.hue,
            Part::Alpha => self.alpha,
            Part::Hex => self.hex,
            Part::Red => self.channels[0],
            Part::Green => self.channels[1],
            Part::Blue => self.channels[2],
            Part::Opacity => self.channels[3],
        }
    }
}
