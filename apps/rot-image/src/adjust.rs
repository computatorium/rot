use rot_codec::Frame;
use rot_ui::{
    Align, Button, ButtonStyle, Container, Id, Image, ImageView, Label, Layout, Separator, Slider,
    Space, Ui, WidgetId,
};

use crate::edit::{self, Adjust, Op};

const PREVIEW_PIXELS: u64 = 4_000_000;
const RANGE: f64 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Slider,
    Reset,
    Apply,
    Cancel,
}

struct Preview {
    original: Image,
    small: Frame,
}

pub struct Panel {
    rule: Id<Separator>,
    container: Id<Container>,
    sliders: [Id<Slider>; 5],
    reset: Id<Button>,
    apply: Id<Button>,
    cancel: Id<Button>,
    preview: Option<Preview>,
}

impl Panel {
    pub fn build(ui: &mut Ui, body: WidgetId) -> Panel {
        let width = ui.theme().metrics.dialog_narrow;
        let rule = ui.add(body, Separator::vertical(), Layout::default());
        let container = ui.add(
            body,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .pad(Space::Md)
                .align(Align::Stretch)
                .width(width),
        );
        ui.add(container, Label::new("Adjust colours"), Layout::default());
        let mut slider = |label: &str, low: f64| {
            ui.add(container, Label::new(label), Layout::default());
            ui.add(
                container,
                Slider::new(low, RANGE, 0.0).step(1.0).show_value(true),
                Layout::default(),
            )
        };
        let sliders = [
            slider("Brightness", -RANGE),
            slider("Contrast", -RANGE),
            slider("Saturation", -RANGE),
            slider("Sharpen", 0.0),
            slider("Reduce noise", 0.0),
        ];
        let row = ui.add(
            container,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let reset = ui.add(row, Button::new("Reset"), Layout::default());
        let cancel = ui.add(row, Button::new("Cancel"), Layout::default());
        let apply = ui.add(
            row,
            Button::new("Apply").style(ButtonStyle::Primary),
            Layout::default(),
        );
        ui.set_hidden(rule, true);
        ui.set_hidden(container, true);
        Panel {
            rule,
            container,
            sliders,
            reset,
            apply,
            cancel,
            preview: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.preview.is_some()
    }

    pub fn control(&self, w: WidgetId) -> Option<Control> {
        if self.sliders.iter().any(|s| s.id() == w) {
            Some(Control::Slider)
        } else if self.reset.id() == w {
            Some(Control::Reset)
        } else if self.apply.id() == w {
            Some(Control::Apply)
        } else if self.cancel.id() == w {
            Some(Control::Cancel)
        } else {
            None
        }
    }

    pub fn open(&mut self, ui: &mut Ui, view: Id<ImageView>) {
        let Some(original) = ui.get(view).and_then(|v| v.image().cloned()) else {
            return;
        };
        let Some(full) = Frame::new(
            original.width(),
            original.height(),
            original.to_straight_rgba(),
        ) else {
            return;
        };
        let pixels = u64::from(full.w) * u64::from(full.h);
        let small = if pixels > PREVIEW_PIXELS {
            let shrink = (PREVIEW_PIXELS as f64 / pixels as f64).sqrt();
            rot_codec::scale(
                &full,
                (f64::from(full.w) * shrink) as u32,
                (f64::from(full.h) * shrink) as u32,
            )
        } else {
            full
        };
        self.preview = Some(Preview { original, small });
        for s in self.sliders {
            ui.update(s, |s| s.set_value(0.0));
        }
        ui.set_hidden(self.rule, false);
        ui.set_hidden(self.container, false);
        ui.set_focus(Some(self.sliders[0].id()));
    }

    pub fn values(&self, ui: &Ui) -> Adjust {
        let level = |s: Id<Slider>| {
            ui.get(s)
                .map_or(0, |s| s.value().clamp(-RANGE, RANGE) as i8)
        };
        Adjust {
            brightness: level(self.sliders[0]),
            contrast: level(self.sliders[1]),
            saturation: level(self.sliders[2]),
            sharpen: level(self.sliders[3]).max(0) as u8,
            denoise: level(self.sliders[4]).max(0) as u8,
        }
    }

    pub fn show_preview(&self, ui: &mut Ui, view: Id<ImageView>) {
        let Some(p) = &self.preview else { return };
        let adjust = self.values(ui);
        let shown = if adjust.is_neutral() {
            Some(p.original.clone())
        } else {
            edit::apply(&p.small, &Op::Adjust(adjust))
                .ok()
                .and_then(|f| Image::from_rgba(f.w, f.h, f.rgba).ok())
        };
        if shown.is_some() {
            ui.update(view, |v| v.set_image(shown));
        }
    }

    pub fn reset(&mut self, ui: &mut Ui, view: Id<ImageView>) {
        for s in self.sliders {
            ui.update(s, |s| s.set_value(0.0));
        }
        self.show_preview(ui, view);
    }

    pub fn close(&mut self, ui: &mut Ui, view: Id<ImageView>) {
        if let Some(p) = self.preview.take() {
            ui.update(view, |v| v.set_image(Some(p.original)));
        }
        ui.set_hidden(self.rule, true);
        ui.set_hidden(self.container, true);
        ui.set_focus(Some(view.id()));
    }
}
