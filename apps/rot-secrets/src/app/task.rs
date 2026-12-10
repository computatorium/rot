use rot_sys::cancel::CancelToken;
use rot_ui::{Align, Button, Container, Id, Label, Layout, Progress, Space, Tone, Ui, WidgetId};

pub struct Task {
    root: Id<Container>,
    label: Id<Label>,
    bar: Id<Progress>,
    cancel: Id<Button>,
    token: Option<CancelToken>,
}

impl Task {
    pub fn build(ui: &mut Ui, parent: Id<Container>) -> Task {
        let root = ui.add(
            parent,
            Container::with_background(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let label = ui.add(root, Label::new("").tone(Tone::Muted), Layout::default());
        let bar = ui.add(
            root,
            Progress::new().indeterminate(true),
            Layout::default().grow(1.0),
        );
        let cancel = ui.add(root, Button::new("Cancel"), Layout::default());
        ui.set_hidden(root, true);
        Task {
            root,
            label,
            bar,
            cancel,
            token: None,
        }
    }

    pub fn running(&self) -> bool {
        self.token.is_some()
    }

    pub fn cancel_id(&self) -> WidgetId {
        self.cancel.id()
    }

    pub fn start(&mut self, ui: &mut Ui, text: &str, token: CancelToken) {
        self.token = Some(token);
        ui.update(self.label, |l| l.set_text(text));
        ui.update(self.bar, |b| {
            b.set_value(0.0);
            b.set_indeterminate(true)
        });
        ui.set_disabled(self.cancel, false);
        ui.set_hidden(self.root, false);
    }

    pub fn progress(&mut self, ui: &mut Ui, done: usize, total: usize) {
        if total == 0 {
            return;
        }
        let value = done as f32 / total as f32;
        ui.update(self.bar, |b| {
            let a = b.set_indeterminate(false);
            let c = b.set_value(value);
            a || c
        });
    }

    pub fn cancel(&mut self, ui: &mut Ui) {
        if let Some(token) = &self.token {
            token.cancel();
            ui.set_disabled(self.cancel, true);
        }
    }

    pub fn finish(&mut self, ui: &mut Ui) {
        self.token = None;
        ui.set_hidden(self.root, true);
    }
}
