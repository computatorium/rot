//! The four pages of the window. Each is built once, kept while hidden and
//! updated in place; the app owns the data and passes it in as a [`Ctx`].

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

/// What a page needs to show itself.
pub struct Ctx<'a> {
    pub now: Timestamp,
    pub local: &'a TimeZone,
    pub cfg: &'a Config,
    pub state: &'a State,
    /// Whether a systemd user manager answers (alarms and timers can ring).
    pub systemd: bool,
}

impl Ctx<'_> {
    /// Unix seconds.
    pub fn unix(&self) -> i64 {
        self.now.as_second()
    }
}

/// A page of the sidebar stack: a padded column.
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

/// An action bar: buttons left, filters growing.
pub fn bar(ui: &mut Ui, parent: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::row().gap(Space::Sm).align(Align::Center),
    )
}

/// Draw a widget's text in one step of the type scale.
pub fn role(ui: &mut Ui, id: impl Into<WidgetId>, text: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(text),
            ..LookOverride::default()
        },
    );
}

/// A stable table key for a string.
pub fn key_of(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}
