use rot_desktop::session::Leave;
use rot_ui::{
    Align, Button, ButtonStyle, Container, Event, Justify, Label, Layout, Space, Ui, WidgetId,
};

use super::{Act, Cx, heading, reset};

#[derive(Default)]
pub struct View {
    asking: Option<Leave>,
    buttons: Vec<(WidgetId, Leave)>,
    go: Option<WidgetId>,
    back: Option<WidgetId>,
    built: bool,
}

fn question(what: Leave, windows: Option<usize>) -> String {
    let open = match windows {
        Some(0) => "No windows are open.".to_string(),
        Some(1) => "1 window is open; unsaved work in it will be lost.".to_string(),
        Some(n) => format!("{n} windows are open; unsaved work in them will be lost."),
        None => "Open apps will close; unsaved work in them will be lost.".to_string(),
    };
    format!("{}? {open}", what.label())
}

impl View {
    pub fn sync(&mut self, ui: &mut Ui, cx: &Cx) {
        if self.built {
            return;
        }
        self.built = true;
        let root = reset(ui);
        self.buttons.clear();
        self.go = None;
        self.back = None;
        heading(ui, root, "Session");
        match self.asking {
            Some(what) => {
                ui.add(
                    root,
                    Label::new(question(what, cx.windows)).wrap(true),
                    Layout::default(),
                );
                let row = ui.add(
                    root,
                    Container::new(),
                    Layout::row().gap(Space::Sm).justify(Justify::End),
                );
                let back = ui.add(row, Button::new("Cancel"), Layout::default());
                let go = ui.add(
                    row,
                    Button::new(what.label()).style(ButtonStyle::Destructive),
                    Layout::default(),
                );
                ui.set_focus(Some(back.id()));
                self.back = Some(back.id());
                self.go = Some(go.id());
            }
            None => {
                let list = ui.add(
                    root,
                    Container::new(),
                    Layout::column().gap(Space::Xs).align(Align::Stretch),
                );
                for what in Leave::ALL {
                    let b = ui.add(
                        list,
                        Button::icon(what.icon()).caption(what.label()),
                        Layout::default(),
                    );
                    self.buttons.push((b.id(), what));
                }
                if let Some((first, _)) = self.buttons.first() {
                    ui.set_focus(Some(*first));
                }
            }
        }
    }

    pub fn event(&mut self, e: &Event) -> Option<Act> {
        let Event::Clicked(w) = e else { return None };
        if Some(*w) == self.back {
            self.asking = None;
            self.built = false;
            return None;
        }
        if Some(*w) == self.go {
            return self.asking.map(Act::Leave);
        }
        let what = self.buttons.iter().find(|(b, _)| b == w)?.1;
        if what.loses_work() {
            self.asking = Some(what);
            self.built = false;
            None
        } else {
            Some(Act::Leave(what))
        }
    }
}
