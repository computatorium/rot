pub mod alarms;
pub mod stopwatch;
pub mod timers;
pub mod world;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rot_ui::{
    Align, Container, Id, Layout, LookOverride, SidebarStack, Space, TextRole, Ui, WidgetId,
};

use crate::config::Config;
use crate::state::State;

pub struct Ctx<'a> {
    pub now: Timestamp,
    pub local: &'a TimeZone,
    pub cfg: &'a Config,
    pub state: &'a State,

    pub systemd: bool,
}

impl Ctx<'_> {
    pub fn unix(&self) -> i64 {
        self.now.as_second()
    }
}

pub fn page(ui: &mut Ui, stack: Id<SidebarStack>) -> Id<Container> {
    ui.add(
        stack,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .gap(Space::Sm)
            .pad(Space::Md)
            .grow(1.0),
    )
}

pub fn bar(ui: &mut Ui, parent: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::row().gap(Space::Sm).align(Align::Center),
    )
}

pub fn role(ui: &mut Ui, id: impl Into<WidgetId>, text: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(text),
            ..LookOverride::default()
        },
    );
}

pub fn key_of(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}
