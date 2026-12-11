mod session;

use rot_desktop::session::Leave;
use rot_ui::{Align, Elide, Event, Label, Layout, LookOverride, Space, TextRole, Ui, WidgetId};

use crate::overlay::frame_root;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Session,
}

pub struct Cx {
    pub windows: Option<usize>,
}

pub enum Act {
    Leave(Leave),
}

pub enum View {
    Session(session::View),
}

impl View {
    pub fn new(pane: Pane) -> View {
        match pane {
            Pane::Session => View::Session(session::View::default()),
        }
    }

    pub fn pane(&self) -> Pane {
        match self {
            View::Session(_) => Pane::Session,
        }
    }

    pub fn sync(&mut self, ui: &mut Ui, cx: &Cx) {
        match self {
            View::Session(v) => v.sync(ui, cx),
        }
    }

    pub fn event(&mut self, e: &Event) -> Option<Act> {
        match self {
            View::Session(v) => v.event(e),
        }
    }
}

pub(crate) fn reset(ui: &mut Ui) -> WidgetId {
    for child in ui.children(ui.root()).to_vec() {
        ui.remove(child);
    }
    frame_root(
        ui,
        Layout::column()
            .pad(Space::Md)
            .gap(Space::Sm)
            .align(Align::Stretch),
    );
    ui.root()
}

pub(crate) fn heading(ui: &mut Ui, parent: WidgetId, text: &str) {
    let title = ui.add(
        parent,
        Label::new(text).elide(Elide::End),
        Layout::default(),
    );
    ui.set_look(
        title,
        LookOverride {
            text: Some(TextRole::Strong),
            ..LookOverride::default()
        },
    );
}
