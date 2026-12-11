use rot_layout::WindowId;
use serde_json::{Value, json};
use smithay::desktop::{WindowSurfaceType, layer_map_for_output};
use smithay::input::keyboard::{Layout, ModifiersState};
use smithay::input::pointer::GrabStartData;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::action::{LayoutStep, Mods};
use crate::input::BTN_LEFT;
use crate::ipc::EventKind;
use crate::state::Rot;

use rot_desktop::wm::POPUP_NAMESPACE as MENU_NAMESPACE;

pub struct Switcher {
    list: Vec<WindowId>,
    index: usize,
    hold: Mods,
}

impl Switcher {
    fn released(&self, m: &ModifiersState) -> bool {
        (self.hold.alt && !m.alt) || (self.hold.ctrl && !m.ctrl) || (self.hold.logo && !m.logo)
    }
}

#[derive(Default)]
pub struct ShellUi {
    switcher: Option<Switcher>,
    release: bool,
    keyboard: Value,
}

impl ShellUi {
    pub fn switching(&self) -> bool {
        self.switcher.is_some()
    }

    pub fn note_modifiers(&mut self, m: &ModifiersState) {
        if self.switcher.as_ref().is_some_and(|s| s.released(m)) {
            self.release = true;
        }
    }

    pub fn take_release(&mut self) -> bool {
        std::mem::take(&mut self.release)
    }
}

impl Rot {
    pub fn popup_open(&self) -> bool {
        self.c.outputs.iter().any(|e| {
            layer_map_for_output(&e.output)
                .layers()
                .any(|l| l.namespace() == MENU_NAMESPACE)
        })
    }

    pub fn is_menu_surface(&self, root: &WlSurface) -> bool {
        self.c.outputs.iter().any(|e| {
            layer_map_for_output(&e.output)
                .layer_for_surface(root, WindowSurfaceType::TOPLEVEL)
                .is_some_and(|l| l.namespace() == MENU_NAMESPACE)
        })
    }

    pub fn frame_at(&self, pos: Point<f64, Logical>) -> Option<WindowId> {
        self.c
            .wm
            .state
            .arrange()
            .into_iter()
            .filter(|p| {
                p.visible
                    && !p.fullscreen
                    && (p.rect.x..p.rect.right()).contains(&pos.x)
                    && (p.rect.y..p.rect.bottom()).contains(&pos.y)
            })
            .max_by_key(|p| p.z)
            .map(|p| p.id)
    }

    pub fn window_menu(&mut self, id: WindowId, at: Option<Point<f64, Logical>>) {
        let st = &self.c.wm.state;
        let Some(w) = st.window(id) else { return };
        let Some(o) = w.output.and_then(|o| st.output(o)) else {
            return;
        };
        let origin = st
            .arrange()
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| (p.rect.x, p.rect.y));
        let (x, y) = at
            .map(|p| (p.x, p.y))
            .or(origin)
            .unwrap_or((o.geometry.x, o.geometry.y));
        let names = &self.c.config.raw.general.tags;
        let tags: Vec<String> = (0..usize::from(st.tag_count()))
            .map(|i| {
                names
                    .get(i)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| (i + 1).to_string())
            })
            .collect();
        let outputs: Vec<String> = st.outputs().iter().map(|o| o.name.clone()).collect();
        let data = json!({
            "open": true,
            "window": self.c.window_json(id),
            "output": o.name,
            "x": x - o.geometry.x,
            "y": y - o.geometry.y,
            "tags": tags,
            "outputs": outputs,
        });
        self.c.broadcast(EventKind::Menu, data);
    }

    pub fn close_menu(&mut self) {
        self.c.broadcast(EventKind::Menu, json!({"open": false}));
    }

    fn switcher_json(&self, s: &Switcher) -> Value {
        let st = &self.c.wm.state;
        let windows: Vec<Value> = s
            .list
            .iter()
            .filter_map(|id| {
                st.window(*id).map(|w| {
                    json!({
                        "id": id.0,
                        "app_id": w.app_id,
                        "title": w.title,
                        "identifier": self.c.toplevels.identifier(*id).unwrap_or_default(),
                        "minimized": w.minimized.is_some(),
                    })
                })
            })
            .collect();
        let output = self
            .c
            .wm
            .current_output()
            .and_then(|o| st.output(o))
            .map(|o| o.name.clone());
        json!({"open": true, "index": s.index, "windows": windows, "output": output})
    }

    pub fn switcher_step(&mut self, next: bool) {
        if let Some(s) = &mut self.c.shell.switcher {
            let n = s.list.len().max(1);
            s.index = if next {
                (s.index + 1) % n
            } else {
                (s.index + n - 1) % n
            };
        } else {
            let Some(o) = self.c.wm.current_output() else {
                return;
            };
            let list: Vec<WindowId> = {
                let st = &self.c.wm.state;
                st.focus_history(o)
                    .into_iter()
                    .filter(|id| {
                        st.window(*id)
                            .is_some_and(|w| w.scratchpad.is_none() && !w.skip_switcher)
                    })
                    .collect()
            };
            if list.len() < 2 {
                return;
            }
            let held = self
                .c
                .seat
                .get_keyboard()
                .map(|k| k.modifier_state())
                .unwrap_or_default();
            let hold = Mods {
                logo: held.logo,
                ctrl: held.ctrl,
                alt: held.alt,
                shift: false,
            };
            let index = if next { 1 } else { list.len() - 1 };
            if !(hold.logo || hold.ctrl || hold.alt) {
                if let Some(id) = list.get(index).copied() {
                    self.c.wm.state.focus(id);
                }
                return;
            }
            self.c.shell.switcher = Some(Switcher { list, index, hold });
        }
        if let Some(s) = self.c.shell.switcher.take() {
            let v = self.switcher_json(&s);
            self.c.shell.switcher = Some(s);
            self.c.broadcast(EventKind::Switcher, v);
        }
    }

    pub fn switcher_commit(&mut self) {
        let Some(s) = self.c.shell.switcher.take() else {
            return;
        };
        self.c
            .broadcast(EventKind::Switcher, json!({"open": false}));
        if let Some(id) = s.list.get(s.index).copied() {
            self.c.wm.state.focus(id);
            self.apply();
        }
    }

    pub fn switcher_cancel(&mut self) {
        if self.c.shell.switcher.take().is_some() {
            self.c
                .broadcast(EventKind::Switcher, json!({"open": false}));
        }
    }

    pub fn keyboard_json(&mut self) -> Value {
        let Some(kb) = self.c.seat.get_keyboard() else {
            return Value::Null;
        };
        let codes: Vec<String> = self
            .c
            .config
            .raw
            .input
            .keyboard
            .layouts
            .iter()
            .map(|p| p.layout.trim().to_owned())
            .collect();
        kb.with_xkb_state(self, |ctx| {
            let Ok(x) = ctx.xkb().lock() else {
                return Value::Null;
            };
            let all: Vec<Layout> = x.layouts().collect();
            let named = codes.len() == all.len() && codes.iter().all(|c| !c.is_empty());
            let layouts: Vec<String> = if named {
                codes.clone()
            } else {
                all.iter().map(|l| x.layout_name(*l).to_owned()).collect()
            };
            json!({"layouts": layouts, "active": x.active_layout().0})
        })
    }

    pub fn emit_keyboard(&mut self) {
        let v = self.keyboard_json();
        if v != self.c.shell.keyboard {
            self.c.shell.keyboard = v.clone();
            self.c.broadcast(EventKind::Keyboard, v);
        }
    }

    pub fn step_layout(&mut self, step: LayoutStep) -> Result<(), String> {
        let Some(kb) = self.c.seat.get_keyboard() else {
            return Err("no keyboard".into());
        };
        let next = kb.with_xkb_state(self, |mut ctx| {
            let (n, cur) = {
                let Ok(x) = ctx.xkb().lock() else {
                    return None;
                };
                (
                    u32::try_from(x.layouts().count()).ok()?,
                    x.active_layout().0,
                )
            };
            if n < 2 {
                return None;
            }
            let next = match step {
                LayoutStep::Next => (cur + 1) % n,
                LayoutStep::Prev => (cur + n - 1) % n,
                LayoutStep::Index(i) if i < n => i,
                LayoutStep::Index(_) => return None,
            };
            ctx.set_layout(Layout(next));
            Some(next)
        });
        next.map(|_| ())
            .ok_or_else(|| "no such keyboard layout".into())
    }

    pub fn grab_focused(&mut self, resize: bool) {
        let Some(id) = self.c.wm.state.focused() else {
            return;
        };
        let floating = self
            .c
            .wm
            .state
            .window(id)
            .is_some_and(|w| w.floating || w.scratchpad.is_some());
        if !floating {
            self.c.wm.state.set_floating(id, true);
            self.apply();
        }
        let start = GrabStartData {
            focus: None,
            button: BTN_LEFT,
            location: self.c.pointer.current_location(),
        };
        self.start_float_grab(id, start, SERIAL_COUNTER.next_serial(), resize);
    }
}
