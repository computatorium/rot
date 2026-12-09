//! The shell's two custom widgets: the bar and the notification stack.
//! They paint with the model's `Painter` code inside a rot-ui `Ui` (one per
//! surface), turn pointer input into [`Touch`]es for the app, and open the
//! calendar popup themselves.

use rot_ui::{Constraint, MeasureCx, Measured};
use std::cell::RefCell;
use std::rc::Rc;

use rot_ui::{
    BUTTON_LEFT, BUTTON_RIGHT, Cx, Event, Input, Menu, MenuPanel, PaintCx, PopupResult, PopupSpec,
    Widget, WidgetPopup,
};

use crate::calendar::CalendarPopup;
use crate::proto::Protos;
use crate::shell::{Act, Card, Hit, Model};

/// What both views share with the app.
pub struct Shared {
    pub model: RefCell<Model>,
    pub protos: RefCell<Protos>,
    /// Pointer interactions waiting for the app (it is told with
    /// `Event::Clicked` of the view).
    pub touches: RefCell<Vec<Touch>>,
}

/// Where a touch happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// A bar, by its output key.
    Bar(Option<String>),
    Notes,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Touch {
    Press {
        origin: Origin,
        act: Act,
        button: u32,
        /// Where the press was, in the output's logical coordinates (the
        /// left edge and bottom of the pressed cell).
        at: (i32, i32),
    },
    Scroll {
        origin: Origin,
        act: Act,
        notches: f64,
    },
    /// The notification under the pointer changed.
    Hover(Option<u32>),
    /// The tray item under the pointer in a bar changed.
    TrayHover(Option<usize>),
    /// A tray menu is about to open: the item's `AboutToShow`.
    MenuAbout(String),
    /// A tray menu item was chosen (the dbusmenu item id as text).
    MenuChosen { item: String, command: String },
}

fn find(hits: &[Hit], x: f32, y: f32) -> Option<&Hit> {
    hits.iter().find(|h| h.b.contains(x, y))
}

/// Scroll notches of an input event (wheel clicks, or touchpad pixels).
fn notches(dy: f32, steps120: i32) -> f64 {
    if steps120 != 0 {
        f64::from(steps120) / 120.0
    } else {
        f64::from(dy) / 15.0
    }
}

/// One output's bar.
pub struct BarView {
    shared: Rc<Shared>,
    /// The output's key, to pick its tags and title.
    pub output: Option<String>,
    hits: Vec<Hit>,
    ptr: (f32, f32),
    tray_hover: Option<usize>,
    /// The tray menu that is open: the item and a copy of the menu.
    open_menu: Option<(String, Menu)>,
}

impl BarView {
    pub fn new(shared: Rc<Shared>, output: Option<String>) -> BarView {
        BarView {
            shared,
            output,
            hits: Vec::new(),
            ptr: (0.0, 0.0),
            tray_hover: None,
            open_menu: None,
        }
    }
}

impl Widget for BarView {
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let logical = (cx.bounds.w().round() as u32, cx.bounds.h().round() as u32);
        let mut m = self.shared.model.borrow_mut();
        let protos = self.shared.protos.borrow();
        self.hits = m.paint_bar(
            cx.painter,
            logical,
            cx.scale,
            &protos,
            self.output.as_deref(),
        );
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                self.ptr = (*x, *y);
                let under = match find(&self.hits, *x, *y).map(|h| &h.act) {
                    Some(Act::Tray(i)) => Some(*i),
                    _ => None,
                };
                if under != self.tray_hover {
                    self.tray_hover = under;
                    self.shared
                        .touches
                        .borrow_mut()
                        .push(Touch::TrayHover(under));
                    cx.emit(Event::Clicked(cx.id));
                }
                false
            }
            Input::PointerLeave if self.tray_hover.take().is_some() => {
                self.shared
                    .touches
                    .borrow_mut()
                    .push(Touch::TrayHover(None));
                cx.emit(Event::Clicked(cx.id));
                false
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some((item, mut menu)) = self.open_menu.take()
                    && let Some(command) = menu.activate(path)
                {
                    self.shared
                        .touches
                        .borrow_mut()
                        .push(Touch::MenuChosen { item, command });
                    cx.emit(Event::Clicked(cx.id));
                }
                true
            }
            Input::Popup(_) => {
                self.open_menu = None;
                true
            }
            Input::Press { button, x, y, .. } => {
                self.ptr = (*x, *y);
                let Some(hit) = find(&self.hits, *x, *y).cloned() else {
                    return false;
                };
                if let Act::Tray(i) = hit.act {
                    let item = self.shared.model.borrow().tray.get(i).cloned();
                    if let Some(item) = item
                        && (*button == BUTTON_RIGHT || (*button == BUTTON_LEFT && item.is_menu))
                    {
                        // ROT-GAP(shell-tray-menu-sync): the menu opens from what is cached; the item is
                        // asked to update it meanwhile (a popup can only be
                        // opened from here, not once the answer is in).
                        self.shared
                            .touches
                            .borrow_mut()
                            .push(Touch::MenuAbout(item.id.clone()));
                        if let Some(menu) = item.menu {
                            self.open_menu = Some((item.id, menu.clone()));
                            let panel = MenuPanel::new(menu, false, false);
                            cx.open_popup(PopupSpec::below(hit.b, WidgetPopup::boxed(panel)));
                        }
                        cx.emit(Event::Clicked(cx.id));
                        return true;
                    }
                }
                if hit.act == Act::Clock && *button == BUTTON_LEFT {
                    let start = self.shared.model.borrow().cfg.clock.week_start;
                    cx.open_popup(PopupSpec::below(hit.b, CalendarPopup::boxed(start)));
                    return true;
                }
                self.shared.touches.borrow_mut().push(Touch::Press {
                    origin: Origin::Bar(self.output.clone()),
                    act: hit.act,
                    button: *button,
                    at: (hit.b.x0 as i32, hit.b.y1 as i32),
                });
                cx.emit(Event::Clicked(cx.id));
                true
            }
            Input::Scroll { dy, steps120_y, .. } => {
                let Some(hit) = find(&self.hits, self.ptr.0, self.ptr.1).cloned() else {
                    return false;
                };
                self.shared.touches.borrow_mut().push(Touch::Scroll {
                    origin: Origin::Bar(self.output.clone()),
                    act: hit.act,
                    notches: notches(*dy, *steps120_y),
                });
                cx.emit(Event::Clicked(cx.id));
                true
            }
            _ => false,
        }
    }
}

/// The notification stack.
pub struct NotesView {
    shared: Rc<Shared>,
    hits: Vec<Hit>,
    cards: Vec<Card>,
    hover: Option<u32>,
}

impl NotesView {
    pub fn new(shared: Rc<Shared>) -> NotesView {
        NotesView {
            shared,
            hits: Vec::new(),
            cards: Vec::new(),
            hover: None,
        }
    }

    fn set_hover(&mut self, cx: &mut Cx<'_>, to: Option<u32>) {
        if to != self.hover {
            self.hover = to;
            self.shared.touches.borrow_mut().push(Touch::Hover(to));
            cx.emit(Event::Clicked(cx.id));
        }
    }
}

impl Widget for NotesView {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let mut m = self.shared.model.borrow_mut();
        let w = m.cfg.notifications.width as f32;
        Measured::from((w, m.layout_notes(cx.scale).1.ceil()))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        // The gaps between cards show what is behind the overlay.
        cx.painter.clear(cx.px);
        let (hits, cards) = self
            .shared
            .model
            .borrow_mut()
            .paint_notes(cx.painter, cx.scale);
        self.hits = hits;
        self.cards = cards;
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } | Input::Press { x, y, .. } => {
                let under = self
                    .cards
                    .iter()
                    .find(|c| c.id != 0 && c.b.contains(*x, *y))
                    .map(|c| c.id);
                self.set_hover(cx, under);
                if let Input::Press { button, .. } = ev
                    && let Some(hit) = find(&self.hits, *x, *y).cloned()
                {
                    self.shared.touches.borrow_mut().push(Touch::Press {
                        origin: Origin::Notes,
                        act: hit.act,
                        button: *button,
                        at: (0, 0),
                    });
                    cx.emit(Event::Clicked(cx.id));
                    return true;
                }
                false
            }
            Input::PointerLeave => {
                self.set_hover(cx, None);
                false
            }
            _ => false,
        }
    }
}
