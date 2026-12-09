//! Small widgets the app needs on top of rot-ui.
//!
//! rot-ui hands clipboard requests and popup menus to widgets only, so the
//! app keeps one invisible [`Host`] and activates it (`Ui::activate`) with a
//! job to do (the same device as Rot Settings and Rot Monitor use for the
//! clipboard). A dialog's widgets cannot be read by the app, so [`Mirror`]
//! copies what is typed into a shared buffer.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rot_ui::{
    Access, ClipData, CursorShape, Cx, Event, ImeState, Input, Key, KeyPress, Menu, MenuPanel,
    PaintCx, PopupResult, PopupSpec, Request, TextInput, Widget, WidgetPopup,
};

pub enum Job {
    /// Put this on the clipboard.
    Clip(ClipData),
    /// Read the clipboard (file lists first); the text arrives as
    /// `Command("paste.text")`.
    Paste,
    /// Open this menu at a window position; the chosen item arrives as a
    /// command.
    Menu(Menu, f32, f32),
}

#[derive(Default)]
pub struct HostState {
    pub job: Option<Job>,
    pub inbox: Option<String>,
    open: Option<Menu>,
}

pub type Shared = Rc<RefCell<HostState>>;

pub struct Host(pub Shared);

impl Widget for Host {
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Key(k) if k.key == Key::Space => {
                let job = self.0.borrow_mut().job.take();
                match job {
                    Some(Job::Clip(t)) => cx.request(Request::SetClipboard(t)),
                    Some(Job::Paste) => cx.request(Request::PasteAs {
                        target: cx.id,
                        primary: false,
                        mimes: crate::clipboard::paste_mimes(),
                    }),
                    Some(Job::Menu(m, x, y)) => {
                        let panel = MenuPanel::new(m.with_accels(cx.shortcuts), false, false);
                        self.0.borrow_mut().open = Some(m);
                        cx.open_popup(PopupSpec::at_point(x, y, WidgetPopup::boxed(panel)));
                    }
                    None => {}
                }
                true
            }
            Input::PasteData { data, .. } => {
                self.0.borrow_mut().inbox = Some(String::from_utf8_lossy(data).into_owned());
                cx.emit(Event::Command("paste.text".into()));
                true
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                let menu = self.0.borrow_mut().open.take();
                if let Some(mut m) = menu
                    && let Some(cmd) = m.activate(path)
                {
                    cx.emit(Event::Command(cmd));
                }
                true
            }
            Input::Popup(_) => {
                self.0.borrow_mut().open = None;
                true
            }
            _ => false,
        }
    }
}

/// What a dialog's text field collects; the app keeps the other end.
pub type Text = Arc<Mutex<String>>;

/// A text field that copies what is typed into a shared buffer.
pub struct Mirror {
    inner: TextInput,
    shared: Text,
}

impl Mirror {
    pub fn new(shared: Text, initial: &str) -> Mirror {
        Mirror {
            inner: TextInput::new().with_text(initial),
            shared,
        }
    }

    fn mirror(&self) {
        if let Ok(mut s) = self.shared.lock() {
            *s = self.inner.text().to_string();
        }
    }
}

impl Widget for Mirror {
    fn measure(&mut self, cx: &mut Cx<'_>, max_w: Option<f32>) -> (f32, f32) {
        self.mirror();
        self.inner.measure(cx, max_w)
    }
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.inner.paint(cx);
    }
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let used = self.inner.input(cx, ev);
        self.mirror();
        used
    }
    fn global_key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        self.inner.global_key(cx, k)
    }
    fn focusable(&self) -> bool {
        self.inner.focusable()
    }
    fn cursor(&self) -> CursorShape {
        self.inner.cursor()
    }
    fn invalidate(&mut self) {
        self.inner.invalidate();
    }
    fn access(&self) -> Access {
        self.inner.access()
    }
    fn ime(&self) -> Option<ImeState> {
        self.inner.ime()
    }
}
