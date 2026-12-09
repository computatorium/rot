//! The notification stack: a column of cards built from rot-ui widgets.
//! A card is a pointer area around a framed container holding the summary,
//! the application and time, the body and the action buttons; the stack
//! ends with an "N more" row when notifications wait. [`Notes::sync`]
//! rebuilds only from the first card that differs from what is shown.

use std::rc::Rc;

use rot_core::locale;
use rot_text::{Elide, Span};
use rot_theme::Roles;
use rot_ui::{
    Button, Container, Edge, Id, Label, Layout, LookOverride, PointerArea, Space, TextRole, Tone,
    Ui, WidgetId,
};

use crate::config;
use crate::notify::{Notification, Queue, Urgency};
use crate::target::Target;

/// One thing in the stack.
enum Shown {
    Card(Rc<Notification>),
    /// The "N more" row for this many waiting notifications.
    More(usize),
}

impl Shown {
    fn same(&self, other: &Shown) -> bool {
        match (self, other) {
            (Shown::Card(a), Shown::Card(b)) => Rc::ptr_eq(a, b),
            (Shown::More(a), Shown::More(b)) => a == b,
            _ => false,
        }
    }
}

struct Entry {
    what: Shown,
    root: WidgetId,
    /// The action buttons of a card with the action key each sends.
    actions: Vec<(WidgetId, String)>,
}

/// The cards on one notification surface.
#[derive(Default)]
pub struct Notes {
    entries: Vec<Entry>,
}

/// Style the stack's root: the gaps between cards are `surface`.
pub fn style_root(ui: &mut Ui) {
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    ui.set_layout(root, Layout::column().gap(Space::Xs));
    ui.set_look(
        root,
        LookOverride {
            bg: Some(Some(colors.surface)),
            ..LookOverride::default()
        },
    );
}

impl Notes {
    /// Drop every card (the theme changed: their frames carry colours).
    pub fn reset(&mut self, ui: &mut Ui) {
        for e in self.entries.drain(..) {
            ui.remove(e.root);
        }
    }

    /// Make the stack show the queue's visible notifications.
    pub fn sync(&mut self, ui: &mut Ui, queue: &Queue, cfg: &config::Notifications) {
        let mut want: Vec<Shown> = queue
            .visible()
            .iter()
            .map(|e| Shown::Card(Rc::clone(&e.n)))
            .collect();
        if queue.waiting() > 0 {
            want.push(Shown::More(queue.waiting()));
        }
        let keep = self
            .entries
            .iter()
            .zip(&want)
            .take_while(|(have, want)| have.what.same(want))
            .count();
        for e in self.entries.drain(keep..) {
            ui.remove(e.root);
        }
        let colors = ui.theme().tokens.colors.clone();
        for what in want.into_iter().skip(keep) {
            let entry = match what {
                Shown::Card(n) => card(ui, &colors, &n, cfg),
                Shown::More(n) => more(ui, &colors, n),
            };
            self.entries.push(entry);
        }
    }

    /// The root widget of the card for notification `id`.
    #[cfg(test)]
    pub fn card(&self, id: u32) -> Option<WidgetId> {
        self.entries.iter().find_map(|e| match &e.what {
            Shown::Card(n) if n.id == id => Some(e.root),
            _ => None,
        })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The notification and action key of the button `w`.
    pub fn action_of(&self, w: WidgetId) -> Option<(u32, &str)> {
        self.entries.iter().find_map(|e| {
            let Shown::Card(n) = &e.what else { return None };
            e.actions
                .iter()
                .find(|(b, _)| *b == w)
                .map(|(_, key)| (n.id, key.as_str()))
        })
    }
}

/// A container with `surface` fill and a 1 px frame in `border`.
fn framed(ui: &mut Ui, parent: WidgetId, border: rot_ui::Rgba, layout: Layout) -> Id<Container> {
    let colors = ui.theme().tokens.colors.clone();
    let frame = ui.add(parent, Container::new(), layout);
    ui.set_look(
        frame,
        LookOverride {
            bg: Some(Some(colors.surface)),
            edge: Some(Edge::Border),
            border: Some(border),
            ..LookOverride::default()
        },
    );
    frame
}

fn more(ui: &mut Ui, colors: &Roles, waiting: usize) -> Entry {
    let root = ui.root();
    let frame = framed(
        ui,
        root,
        colors.separator,
        Layout::column().pad_xy(Space::Md, Space::Sm),
    );
    ui.add(
        frame,
        Label::new(format!("{waiting} more")).tone(Tone::Muted),
        Layout::default(),
    );
    Entry {
        what: Shown::More(waiting),
        root: frame.id(),
        actions: Vec::new(),
    }
}

/// Text in the role `role`.
fn role(ui: &mut Ui, id: impl Into<WidgetId>, role: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(role),
            ..LookOverride::default()
        },
    );
}

/// The body's bold and italic runs as text spans.
fn spans(n: &Notification) -> Vec<Span> {
    n.spans
        .iter()
        .map(|s| Span {
            range: s.start..s.end,
            weight: s.bold.then_some(rot_theme::WEIGHT_STRONG),
            italic: s.italic.then_some(true),
            ..Span::default()
        })
        .collect()
}

fn card(ui: &mut Ui, colors: &Roles, n: &Rc<Notification>, cfg: &config::Notifications) -> Entry {
    let root = ui.root();
    let area = ui.add(
        root,
        PointerArea::new(Target::Card(n.id).tag()),
        Layout::column(),
    );
    let border = if n.urgency == Urgency::Critical {
        colors.urgent
    } else {
        colors.separator
    };
    let frame = framed(
        ui,
        area.id(),
        border,
        Layout::column().pad_xy(Space::Md, Space::Sm).gap(Space::Xs),
    );
    let tone = if n.urgency == Urgency::Low {
        Tone::Muted
    } else {
        Tone::Normal
    };
    // The summary, or the application when there is none.
    let title = if n.summary.is_empty() {
        &n.app
    } else {
        &n.summary
    };
    let summary = ui.add(
        frame,
        Label::new(title.clone()).tone(tone).elide(Elide::End),
        Layout::default(),
    );
    role(ui, summary, TextRole::Strong);

    let meta = ui.add(frame, Container::new(), Layout::row().gap(Space::Sm));
    if !n.summary.is_empty() {
        let app = ui.add(
            meta,
            Label::new(n.app.clone())
                .tone(Tone::Muted)
                .elide(Elide::End),
            Layout::default().grow(1.0),
        );
        role(ui, app, TextRole::Caption);
    }
    let when = ui.add(
        meta,
        Label::new(time_of(n)).tone(Tone::Muted),
        Layout::default().shrink(0.0),
    );
    role(ui, when, TextRole::Caption);

    if !n.body.is_empty() {
        ui.add(
            frame,
            Label::new(n.body.clone())
                .wrap(true)
                .tone(tone)
                .max_lines(cfg.body_lines)
                .spans(spans(n)),
            Layout::default(),
        );
    }
    let mut actions = Vec::new();
    if n.buttons().next().is_some() {
        let row = ui.add(frame, Container::new(), Layout::row().gap(Space::Xs).wrap());
        for a in n.buttons() {
            let b = ui.add(row, Button::new(a.label.clone()), Layout::default());
            actions.push((b.id(), a.key.clone()));
        }
    }
    Entry {
        what: Shown::Card(Rc::clone(n)),
        root: area.id(),
        actions,
    }
}

/// When the notification was sent, in the user's zone and clock style.
fn time_of(n: &Notification) -> String {
    let at = n.sent.to_zoned(locale::system_zone());
    let part = |v: i8| u8::try_from(v).unwrap_or(0);
    locale::format_time(part(at.hour()), part(at.minute()), None)
}
