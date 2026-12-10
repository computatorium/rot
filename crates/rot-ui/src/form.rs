use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Id, WidgetId};
use crate::widgets::Label;

const FILL: f32 = 1000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormFill {
    Label,
    Control,
    Stacked,
}

#[derive(Clone, Copy, Debug)]
pub struct FormRow {
    pub row: Id<Container>,
    pub label: Id<Container>,
    pub control: Id<Container>,
}

pub fn form_row(ui: &mut Ui, parent: impl Into<WidgetId>, fill: FormFill) -> FormRow {
    let m = ui.theme().metrics;
    let (row_layout, label_layout, control_layout) = match fill {
        FormFill::Label => (
            Layout::row().wrap().gap(Space::Md).align(Align::Baseline),
            Layout::column()
                .gap(Space::Xs)
                .width(m.form_label_w)
                .grow(FILL),
            Layout::column()
                .gap(Space::Xs)
                .width(m.form_control_w)
                .grow(1.0)
                .shrink(0.0),
        ),
        FormFill::Control => (
            Layout::row().wrap().gap(Space::Md).align(Align::Baseline),
            Layout::column()
                .gap(Space::Xs)
                .width(m.form_label_w)
                .shrink(0.0),
            Layout::column().gap(Space::Xs).grow(1.0).shrink(0.0),
        ),
        FormFill::Stacked => (
            Layout::column().gap(Space::Xs),
            Layout::column().gap(Space::Xs),
            Layout::column().gap(Space::Xs),
        ),
    };
    let row = ui.add(parent, Container::new(), row_layout);
    let label = ui.add(row, Container::new(), label_layout);
    let control = ui.add(row, Container::new(), control_layout);
    FormRow {
        row,
        label,
        control,
    }
}

pub fn form_field(ui: &mut Ui, parent: impl Into<WidgetId>, text: &str) -> Id<Container> {
    let form = form_row(ui, parent, FormFill::Control);
    ui.add(form.label, Label::new(text).wrap(true), Layout::default());
    form.control
}
