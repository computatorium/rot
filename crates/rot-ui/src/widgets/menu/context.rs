use super::*;

pub struct ContextMenu {
    menu: Menu,
    pointer: Option<(f32, f32)>,
}

impl ContextMenu {
    pub fn new(menu: Menu) -> ContextMenu {
        ContextMenu {
            menu,
            pointer: None,
        }
    }

    pub fn menu_mut(&mut self) -> &mut Menu {
        &mut self.menu
    }

    pub fn set_checked(&mut self, command: &str, checked: bool) -> bool {
        self.menu.set_checked(command, checked)
    }

    pub(super) fn open_at(&mut self, cx: &mut Cx<'_>, x: f32, y: f32, keyboard: bool) {
        let mut panel = MenuPanel::new(self.menu.with_accels(cx.shortcuts), false, false);
        if keyboard {
            panel = panel.select_first();
        }
        cx.open_popup(PopupSpec::at_point(x, y, WidgetPopup::boxed(panel)));
    }
}

impl Widget for ContextMenu {
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                self.pointer = Some((*x, *y));
                false
            }
            Input::Press {
                button: BUTTON_RIGHT,
                x,
                y,
                ..
            } => {
                self.open_at(cx, *x, *y, false);
                true
            }
            Input::Key(k)
                if (k.key == Key::Menu && k.mods == Default::default())
                    || (k.key == Key::F(10) && k.mods.shift && !k.mods.ctrl && !k.mods.alt) =>
            {
                let b = cx.bounds;
                let (x, y) = match self.pointer {
                    Some((x, y)) if b.contains(x, y) => (x, y),
                    _ => {
                        let inset = cx.theme.metrics.sm;
                        (b.x0 + inset, b.y0 + inset)
                    }
                };
                self.open_at(cx, x, y, true);
                true
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(cmd) = self.menu.activate(path) {
                    cx.emit(Event::Command(cmd));
                }
                true
            }
            Input::Popup(_) => true,
            _ => false,
        }
    }
}
