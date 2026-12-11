use crate::geom::{PxRect, px};
use crate::image::Image;
use crate::theme::Tone;
use crate::widget::{Access, PaintCx, Role, Widget};
use crate::widget::{Constraint, MeasureCx, Measured};

enum Source {
    Named(String),
    Image(Image),
}

pub struct Icon {
    source: Source,
    size: f32,
    tone: Option<Tone>,
    label: String,
}

impl Icon {
    pub fn named(name: impl Into<String>, size: f32) -> Icon {
        let name = name.into();
        Icon {
            label: name.clone(),
            source: Source::Named(name),
            size,
            tone: None,
        }
    }

    pub fn image(img: Image, size: f32) -> Icon {
        Icon {
            source: Source::Image(img),
            size,
            tone: None,
            label: String::new(),
        }
    }

    pub fn tone(mut self, t: Option<Tone>) -> Icon {
        self.tone = t;
        self
    }

    pub fn label(mut self, l: impl Into<String>) -> Icon {
        self.label = l.into();
        self
    }

    pub fn set_name(&mut self, name: &str) -> bool {
        if matches!(&self.source, Source::Named(n) if n == name) {
            return false;
        }
        self.source = Source::Named(name.to_string());
        true
    }

    pub fn set_image(&mut self, img: Image) -> bool {
        if matches!(&self.source, Source::Image(i) if *i == img) {
            return false;
        }
        self.source = Source::Image(img);
        true
    }
}

pub(crate) fn paint_icon(
    cx: &mut PaintCx<'_, '_>,
    name: Option<&str>,
    img: Option<&Image>,
    size: f32,
    area: PxRect,
    tint: Option<rot_theme::Rgba>,
    fg: rot_theme::Rgba,
) -> bool {
    let p = px(size, cx.scale).max(1);
    let loaded;
    let img = match (img, name) {
        (Some(i), _) => i,
        (None, Some(n)) => match cx.icon(n, p as u32) {
            Some(i) => {
                loaded = i;
                &loaded
            }
            None => return false,
        },
        (None, None) => return false,
    };

    let tint = tint.or(img.symbolic().then_some(fg));
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let k = p as f32 / iw.max(ih).max(1.0);
    let (w, h) = (px(iw, k).max(1), px(ih, k).max(1));
    let x = area.x0 + (area.w() - w) / 2;
    let y = area.y0 + (area.h() - h) / 2;
    let dest = PxRect::new(x, y, x + w, y + h);
    match cx.scaled(img, w as u32, h as u32) {
        Some(fitted) => cx.painter.image(&fitted, dest, tint),
        None => cx.painter.image_nearest(img, dest, tint),
    }
    true
}

impl Widget for Icon {
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::from((self.size, self.size))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.label);
        let tint = self
            .tone
            .map(|t| cx.tone(&look, t))
            .or(cx.disabled.then_some(look.muted));
        let (name, img) = match &self.source {
            Source::Named(n) => (Some(n.as_str()), None),
            Source::Image(i) => (None, Some(i)),
        };
        paint_icon(cx, name, img, self.size, cx.px, tint, look.fg);
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Image,
            label: (!self.label.is_empty()).then(|| self.label.clone()),
            ..Access::default()
        }
    }
}
