use std::time::Duration;

use rot_core::locale::{self, DateStyle};
use rot_theme::TextRole;

use crate::form::{FormFill, form_row};
use crate::layout::{Align, Justify, Layout, Space};
use crate::theme::{Edge, LookOverride, Tone};
use crate::ui::Ui;
use crate::widget::{Container, Id, WidgetId};
use crate::widgets::{Ansi, Canvas, Label};

pub struct Stage {
    canvas: Id<Canvas<Ansi>>,
    time: Id<Label>,
    date: Id<Label>,
    note: Id<Label>,
    pub body: Id<Container>,
    pub foot: Id<Container>,
}

pub fn text_role(ui: &mut Ui, id: impl Into<WidgetId>, role: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(role),
            ..LookOverride::default()
        },
    );
}

impl Stage {
    pub fn build(ui: &mut Ui, animate: bool) -> Stage {
        let m = ui.theme().metrics;
        let root = ui.root();
        ui.set_layout(root, Layout::overlay());
        let canvas = ui.add(root, Canvas::new(Ansi::new(animate)), Layout::default());
        ui.update(canvas, |c| {
            c.update(|_| ());
            true
        });
        let shell = ui.add(
            root,
            Container::new(),
            Layout::column()
                .align(Align::Center)
                .justify(Justify::Center)
                .pad(Space::Xl),
        );
        let panel = ui.add(
            shell,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .pad(Space::Lg)
                .gap(Space::Lg)
                .width(m.dialog_normal + 2.0 * m.lg),
        );
        ui.set_themed_look(panel, |t| LookOverride {
            bg: Some(Some(t.tokens.colors.surface)),
            edge: Some(Edge::Border),
            border: Some(t.tokens.colors.separator),
            ..LookOverride::default()
        });
        let head = ui.add(
            panel,
            Container::new(),
            Layout::column().align(Align::Center).gap(Space::Xs),
        );
        let time = ui.add(head, Label::new(""), Layout::default());
        text_role(ui, time, TextRole::Title);
        let date = ui.add(head, Label::new("").tone(Tone::Muted), Layout::default());
        let body = ui.add(panel, Container::new(), Layout::column().gap(Space::Sm));
        let note = ui.add(
            panel,
            Label::new("").wrap(true).tone(Tone::Urgent),
            Layout::default(),
        );
        ui.set_hidden(note, true);
        let foot = ui.add(panel, Container::new(), Layout::row().gap(Space::Sm));
        let stage = Stage {
            canvas,
            time,
            date,
            note,
            body,
            foot,
        };
        stage.tick(ui);
        stage
    }

    pub fn tick(&self, ui: &mut Ui) -> Duration {
        let (date, h, m, s) = locale::unix_to_local(rot_core::fmt::now());
        ui.update(self.time, |l| l.set_text(locale::format_time(h, m, None)));
        ui.update(self.date, |l| {
            l.set_text(locale::format_date(date, DateStyle::Long))
        });
        Duration::from_secs(60 - u64::from(s.min(59)))
    }

    pub fn say(&self, ui: &mut Ui, text: &str, tone: Tone) {
        ui.update(self.note, |l| {
            let a = l.set_tone(tone);
            let b = l.set_text(text);
            a | b
        });
        ui.set_hidden(self.note, text.is_empty());
    }

    pub fn set_animate(&self, ui: &mut Ui, on: bool) {
        ui.update(self.canvas, |c| {
            c.update(|a| a.set_animate(on));
            true
        });
    }

    pub fn field(&self, ui: &mut Ui, text: &str) -> (Id<Label>, Id<Container>) {
        let row = form_row(ui, self.body, FormFill::Stacked);
        let label = ui.add(
            row.label,
            Label::new(text).tone(Tone::Muted),
            Layout::default(),
        );
        (label, row.control)
    }

    pub fn spacer(&self, ui: &mut Ui) {
        ui.add(self.foot, Container::new(), Layout::default().grow(1.0));
    }
}
