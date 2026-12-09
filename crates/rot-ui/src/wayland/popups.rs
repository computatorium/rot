//! xdg_popup surfaces: menus, combo lists and tooltips.

use std::time::Duration;

use sctk::reexports::calloop::RegistrationToken;
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::xdg::shell::client::xdg_positioner;
use sctk::shell::xdg::XdgPositioner;
use sctk::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit as sctk;

use crate::geom::{Bounds, Damage};
use crate::popup::{Adjust, IRect, PopupContent, PopupResult, PopupSpec, Side};
use crate::theme::tooltip_delay_ms;
use crate::widget::WidgetId;
use crate::widgets::tooltip_popup;

use super::State;
use super::win::{Kind, Surf, Win, WinId};

pub(super) struct PopupInfo {
    /// The widget (in the parent's Ui) that asked for it.
    pub(super) owner: WidgetId,
    pub(super) parent: WinId,
    pub(super) content: Box<dyn PopupContent>,
    pub(super) tooltip: bool,
    pub(super) grab: bool,
}

/// The tooltip being waited for or shown.
pub(super) struct Tip {
    pub(super) win: WinId,
    pub(super) widget: WidgetId,
    pub(super) text: String,
    pub(super) anchor: Bounds,
    pub(super) timer: Option<RegistrationToken>,
    pub(super) shown: bool,
}

impl State {
    // ── popups ──────────────────────────────────────────────────────────

    /// A popup (menu, combo list, tooltip) of window `from`, owned by widget
    /// `owner` of that window's Ui.
    // ROT-GAP(ui-popups): popups are placed once when opened — no
    // xdg_popup.reposition / set_reactive when the parent moves or resizes
    // and no resize afterwards.
    pub(super) fn open_popup(
        &mut self,
        qh: &QueueHandle<State>,
        from: WinId,
        owner: WidgetId,
        spec: PopupSpec,
    ) {
        let Some(fi) = self.idx(from) else { return };
        if self.xdg.is_none() {
            eprintln!("rot-ui: popups need xdg_wm_base, which the compositor does not offer");
            return;
        }
        let tooltip = !spec.grab;
        if spec.grab {
            // A new menu replaces the open ones of the same window.
            self.hide_tooltip();
            self.close_children(from);
        }
        let scale = self.wins[fi].scale();
        let (int_scale, frac_scale) = (self.wins[fi].int_scale, self.wins[fi].frac_scale);
        let pid = self.alloc_id();
        let text = self.text_pool.pop().unwrap_or_default();
        let mut ui = self.wins[fi].ui.new_like(text);
        let PopupSpec {
            anchor_rect,
            anchor,
            gravity,
            adjust,
            offset,
            min_width,
            grab,
            mut content,
        } = spec;
        content.build(&mut ui);
        let (pw, ph) = ui.preferred_size(None);
        let (w, h) = (
            (pw.max(min_width).ceil() as i32).max(1),
            (ph.ceil() as i32).max(1),
        );
        ui.resize(w as f32, h as f32, scale);

        let Some(xdg) = self.xdg.as_ref() else { return };
        let Ok(pos) = XdgPositioner::new(xdg) else {
            return;
        };
        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, pid, qh);
        let r = IRect::around(anchor_rect);
        pos.set_size(w, h);
        pos.set_anchor_rect(r.x, r.y, r.w, r.h);
        pos.set_anchor(map_anchor(anchor));
        pos.set_gravity(map_gravity(gravity));
        pos.set_constraint_adjustment(map_adjust(adjust));
        pos.set_offset(offset.0, offset.1);

        let parent = self.wins[fi].surf.xdg_surface();
        let popup = match Popup::from_surface(parent.as_ref(), &pos, qh, wl.clone(), xdg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("rot-ui: cannot create a popup: {e}");
                return;
            }
        };
        if let Surf::Layer(l) = &self.wins[fi].surf {
            l.get_popup(popup.xdg_popup());
        }
        if grab && let Some(seat) = &self.seat {
            popup.xdg_popup().grab(seat, self.serial);
        }
        if fractional.is_none() && int_scale != 1 {
            wl.set_buffer_scale(int_scale);
        }
        popup.wl_surface().commit();
        self.wins.push(Win {
            id: pid,
            kind: Kind::Popup(PopupInfo {
                owner,
                parent: from,
                content,
                tooltip,
                grab,
            }),
            surf: Surf::Popup(popup),
            ui,
            viewport,
            fractional,
            int_scale,
            frac_scale,
            logical: (w as u32, h as u32),
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
            pool: None,
        });
    }

    /// Close every popup opened from `parent` (and what they opened).
    pub(super) fn close_children(&mut self, parent: WinId) {
        let kids: Vec<WinId> = self
            .wins
            .iter()
            .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.parent == parent))
            .map(|w| w.id)
            .collect();
        for k in kids {
            self.remove_tree(k);
        }
    }

    /// The widget `owner` of window `parent` is gone: close its popups.
    pub(super) fn close_popups_of(&mut self, parent: WinId, owner: WidgetId) {
        let kids: Vec<WinId> = self
            .wins
            .iter()
            .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.parent == parent && p.owner == owner))
            .map(|w| w.id)
            .collect();
        for k in kids {
            self.remove_tree(k);
        }
    }

    /// The popup ended: close it and what it opened, and tell its owner.
    pub(super) fn finish_popup(&mut self, id: WinId, r: PopupResult) {
        let Some(i) = self.idx(id) else { return };
        let Kind::Popup(p) = &self.wins[i].kind else {
            return;
        };
        let (owner, parent, tooltip) = (p.owner, p.parent, p.tooltip);
        self.remove_tree(id);
        if tooltip {
            return;
        }
        if let Some(pi) = self.idx(parent) {
            self.wins[pi].ui.popup_result(owner, r);
        }
    }

    pub(super) fn has_grab_popup(&self) -> bool {
        self.wins
            .iter()
            .any(|w| matches!(&w.kind, Kind::Popup(p) if p.grab))
    }

    // ── tooltips ────────────────────────────────────────────────────────

    /// Arm, keep or drop the tooltip for what the pointer rests on.
    pub(super) fn update_tooltip(&mut self) {
        let want = if self.has_grab_popup() {
            None
        } else {
            self.ptr_focus.and_then(|id| self.idx(id)).and_then(|i| {
                let w = &self.wins[i];
                w.ui.tooltip_target().map(|(wd, t, b)| (w.id, wd, t, b))
            })
        };
        match want {
            Some((win, widget, ..))
                if self
                    .tip
                    .as_ref()
                    .is_some_and(|t| t.win == win && t.widget == widget) => {}
            Some((win, widget, text, anchor)) => {
                self.hide_tooltip();
                let ms = self
                    .idx(win)
                    .map_or(500, |i| tooltip_delay_ms(&self.wins[i].ui.theme().tokens));
                let timer = self
                    .handle
                    .insert_source(
                        Timer::from_duration(Duration::from_millis(u64::from(ms))),
                        |_, _, st: &mut State| {
                            st.tooltip_fire();
                            TimeoutAction::Drop
                        },
                    )
                    .ok();
                self.tip = Some(Tip {
                    win,
                    widget,
                    text,
                    anchor,
                    timer,
                    shown: false,
                });
            }
            None => self.hide_tooltip(),
        }
    }

    pub(super) fn hide_tooltip(&mut self) {
        let Some(t) = self.tip.take() else { return };
        if let Some(tok) = t.timer {
            self.handle.remove(tok);
        }
        if t.shown {
            let tips: Vec<WinId> = self
                .wins
                .iter()
                .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.tooltip))
                .map(|w| w.id)
                .collect();
            for id in tips {
                self.remove_tree(id);
            }
        }
    }

    pub(super) fn tooltip_fire(&mut self) {
        let Some(t) = self.tip.as_mut() else { return };
        t.timer = None;
        if t.shown {
            return;
        }
        t.shown = true;
        let (win, widget, text, anchor) = (t.win, t.widget, t.text.clone(), t.anchor);
        let qh = self.qh.clone();
        self.open_popup(&qh, win, widget, tooltip_popup(&text, anchor));
    }
}

impl PopupHandler for State {
    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        popup: &Popup,
        c: PopupConfigure,
    ) {
        let Some(i) = self.win_at(popup.wl_surface()) else {
            return;
        };
        let w = &mut self.wins[i];
        if c.width > 0 && c.height > 0 {
            w.logical = (c.width as u32, c.height as u32);
        }
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
    }

    /// The compositor dismissed the popup (outside click, focus lost).
    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if let Some(i) = self.win_at(popup.wl_surface()) {
            let id = self.wins[i].id;
            self.finish_popup(id, PopupResult::Dismissed);
        }
    }
}

pub(super) fn map_anchor(s: Side) -> xdg_positioner::Anchor {
    use xdg_positioner::Anchor as A;
    match s {
        Side::None => A::None,
        Side::Top => A::Top,
        Side::Bottom => A::Bottom,
        Side::Left => A::Left,
        Side::Right => A::Right,
        Side::TopLeft => A::TopLeft,
        Side::TopRight => A::TopRight,
        Side::BottomLeft => A::BottomLeft,
        Side::BottomRight => A::BottomRight,
    }
}

pub(super) fn map_gravity(s: Side) -> xdg_positioner::Gravity {
    use xdg_positioner::Gravity as G;
    match s {
        Side::None => G::None,
        Side::Top => G::Top,
        Side::Bottom => G::Bottom,
        Side::Left => G::Left,
        Side::Right => G::Right,
        Side::TopLeft => G::TopLeft,
        Side::TopRight => G::TopRight,
        Side::BottomLeft => G::BottomLeft,
        Side::BottomRight => G::BottomRight,
    }
}

pub(super) fn map_adjust(a: Adjust) -> xdg_positioner::ConstraintAdjustment {
    use xdg_positioner::ConstraintAdjustment as C;
    let mut c = C::None;
    if a.slide_x {
        c |= C::SlideX;
    }
    if a.slide_y {
        c |= C::SlideY;
    }
    if a.flip_x {
        c |= C::FlipX;
    }
    if a.flip_y {
        c |= C::FlipY;
    }
    c
}
