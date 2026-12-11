use super::*;

#[derive(Clone, Copy)]
pub(super) struct Chosen {
    color: Rgba,
    cancelled: bool,
}

pub(super) struct ColorPopup {
    start: Rgba,
    alpha: bool,
    out: Rc<Cell<Chosen>>,
    picker: Option<crate::Id<ColorPicker>>,
}

impl PopupContent for ColorPopup {
    fn build(&mut self, ui: &mut Ui) {
        let root = ui.root();
        let id = ui.add(
            root,
            ColorPicker::new(self.start).alpha(self.alpha),
            Layout::default().grow(1.0),
        );
        ui.set_focus(Some(id.id()));
        self.picker = Some(id);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) -> Option<PopupResult> {
        if let Event::Changed(w) = e
            && let Some(p) = self.picker
            && w == p
            && let Some(picker) = ui.get(p)
        {
            let mut o = self.out.get();
            o.color = picker.value();
            self.out.set(o);
        }
        None
    }

    fn key(&mut self, _ui: &mut Ui, k: &KeyPress) -> KeyAction {
        if k.key == Key::Escape {
            let mut o = self.out.get();
            o.cancelled = true;
            self.out.set(o);
            return KeyAction::Close(PopupResult::Dismissed);
        }
        KeyAction::Pass
    }
}

pub struct ColorButton {
    value: Rgba,
    with_alpha: bool,
    open: Option<Rc<Cell<Chosen>>>,
    dismissed: Option<Instant>,
}

pub(super) const REOPEN_GUARD: Duration = Duration::from_millis(250);

impl ColorButton {
    pub fn new(c: Rgba) -> ColorButton {
        ColorButton {
            value: c,
            with_alpha: false,
            open: None,
            dismissed: None,
        }
    }

    pub fn alpha(mut self, on: bool) -> ColorButton {
        self.with_alpha = on;
        if !on {
            self.value.a = 255;
        }
        self
    }

    pub fn value(&self) -> Rgba {
        self.value
    }

    pub fn set_value(&mut self, c: Rgba) -> bool {
        let c = if self.with_alpha {
            c
        } else {
            c.with_alpha(255)
        };
        let changed = c != self.value;
        self.value = c;
        changed
    }

    pub(super) fn open(&mut self, cx: &mut Cx<'_>) {
        let out = Rc::new(Cell::new(Chosen {
            color: self.value,
            cancelled: false,
        }));
        self.open = Some(out.clone());
        let content = ColorPopup {
            start: self.value,
            alpha: self.with_alpha,
            out,
            picker: None,
        };
        cx.open_popup(PopupSpec::below(cx.bounds, Box::new(content)));
        cx.repaint();
    }
}

impl Widget for ColorButton {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let h = cx.theme.metrics.control_h;
        Measured::from((h * 2.2, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.button);
        let open = self.open.is_some();
        let bg = if open {
            look.bg_pressed
        } else if cx.hovered {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        let inner = control_frame(cx, &look, cx.px, open);
        let pad = crate::geom::px(cx.theme.metrics.xs, cx.scale).max(1);
        paint_swatch(cx, inner.inset(pad), self.value);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerEnter | Input::PointerLeave => {
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                ..
            } => {
                let again = self.dismissed.is_some_and(|t| t.elapsed() < REOPEN_GUARD);
                if self.open.is_none() && !again {
                    self.open(cx);
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Popup(_) => {
                if let Some(out) = self.open.take() {
                    let o = out.get();
                    if !o.cancelled && self.set_value(o.color) {
                        cx.emit(Event::Changed(cx.id));
                    }
                }
                self.dismissed = Some(Instant::now());
                cx.repaint();
                true
            }
            Input::Key(k) if !k.mods.ctrl && !k.mods.shift => {
                let open_key = matches!(k.key, Key::Enter | Key::Space | Key::F(4))
                    || (k.key == Key::Down && k.mods.alt);
                if open_key {
                    if self.open.is_none() {
                        self.open(cx);
                    }
                    return true;
                }
                false
            }
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Button,
            label: Some("Colour".into()),
            value: Some(self.value.hex()),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.value.hex()))
    }
}
