use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Id, WidgetId};
use crate::widgets::Label;

const FILL: f32 = 1000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormFill {
    Label,
    Control,
}

#[derive(Clone, Copy, Debug)]
pub struct FormRow {
    pub row: Id<Container>,
    pub label: Id<Container>,
    pub control: Id<Container>,
}

pub fn form_row(ui: &mut Ui, parent: impl Into<WidgetId>, fill: FormFill) -> FormRow {
    let m = ui.theme().metrics;
    let (label_grow, control_grow) = match fill {
        FormFill::Label => (FILL, 1.0),
        FormFill::Control => (0.0, 1.0),
    };
    let row = ui.add(
        parent,
        Container::new(),
        Layout::row().wrap().gap(Space::Md).align(Align::Baseline),
    );
    let label = ui.add(
        row,
        Container::new(),
        Layout::column()
            .gap(Space::Xs)
            .width(m.form_label_w)
            .grow(label_grow),
    );
    let control = ui.add(
        row,
        Container::new(),
        Layout::column()
            .gap(Space::Xs)
            .width(m.form_control_w)
            .grow(control_grow)
            .shrink(0.0),
    );
    FormRow {
        row,
        label,
        control,
    }
}

pub fn form_field(ui: &mut Ui, parent: impl Into<WidgetId>, text: &str) -> Id<Container> {
    let form = form_row(ui, parent, FormFill::Control);
    ui.add(form.label, Label::new(text), Layout::default());
    form.control
}
