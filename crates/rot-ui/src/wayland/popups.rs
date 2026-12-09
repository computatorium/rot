//! xdg_popup surfaces: menus, combo lists and tooltips.

use std::time::Duration;

use sctk::reexports::calloop::RegistrationToken;
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::client::{Connection, Proxy, QueueHandle};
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
    /// Anchor, gravity and constraints from the request.
    pub(super) place: Place,
    /// Geometry last sent to the compositor.
    pub(super) geom: PopupGeom,
    /// The owner widget's bounds when `geom` was computed.
    pub(super) owner_at: Option<Bounds>,
    /// Where the compositor put the popup (parent-relative, logical), from
    /// the last configure.
    pub(super) rect: Option<IRect>,
    /// Token of the last `xdg_popup.reposition`.
    pub(super) token: u32,
}

/// How a popup sits at its anchor (the fixed part of a [`PopupSpec`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub(super) anchor: Side,
    pub(super) gravity: Side,
    pub(super) adjust: Adjust,
    pub(super) offset: (i32, i32),
    pub(super) min_width: f32,
}

/// The changing part of a popup's placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PopupGeom {
    /// Anchor rectangle in the parent's logical coordinates.
    pub(super) anchor: Bounds,
    /// Popup size in logical pixels.
    pub(super) size: (i32, i32),
    /// The parent's logical size.
    pub(super) parent: (u32, u32),
}

/// The same rectangle to the whole logical pixel (layout noise is no move).
fn same_px(a: Bounds, b: Bounds) -> bool {
    let r = |b: Bounds| [b.x0, b.y0, b.x1, b.y1].map(f32::round);
    r(a) == r(b)
}

/// A popup's size for content preferring `pref`, at least `min_width` wide.
pub(super) fn popup_size(pref: (f32, f32), min_width: f32) -> (i32, i32) {
    (
        (pref.0.max(min_width).ceil() as i32).max(1),
        (pref.1.ceil() as i32).max(1),
    )
}

impl PopupGeom {
    /// The geometry after the owner widget went from `was` to `now`, the
    /// content asks for `size` and the parent is `parent` large; `None`
    /// when the compositor need not hear about it. An anchor that was the
    /// owner's bounds stays them; any other anchor (a point in the owner)
    /// moves with the owner.
    pub(super) fn update(
        &self,
        was: Option<Bounds>,
        now: Option<Bounds>,
        size: (i32, i32),
        parent: (u32, u32),
    ) -> Option<PopupGeom> {
        let anchor = match (was, now) {
            (Some(w), Some(n)) if same_px(w, self.anchor) => n,
            (Some(w), Some(n)) => self.anchor.translate(n.x0 - w.x0, n.y0 - w.y0),
            _ => self.anchor,
        };
        let same = same_px(anchor, self.anchor) && size == self.size && parent == self.parent;
        (!same).then_some(PopupGeom {
            anchor,
            size,
            parent,
        })
    }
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

    /// An `xdg_positioner` for a popup. With xdg_wm_base v3 it is
    /// reactive (the compositor re-places the popup when the parent moves)
    /// and knows the parent's size.
    fn positioner(&self, place: &Place, geom: &PopupGeom) -> Option<XdgPositioner> {
        let pos = XdgPositioner::new(self.xdg.as_ref()?).ok()?;
        let r = IRect::around(geom.anchor);
        pos.set_size(geom.size.0, geom.size.1);
        pos.set_anchor_rect(r.x, r.y, r.w, r.h);
        pos.set_anchor(map_anchor(place.anchor));
        pos.set_gravity(map_gravity(place.gravity));
        pos.set_constraint_adjustment(map_adjust(place.adjust));
        pos.set_offset(place.offset.0, place.offset.1);
        if pos.version() >= 3 {
            pos.set_reactive();
            let (pw, ph) = geom.parent;
            if pw > 0 && ph > 0 {
                pos.set_parent_size(pw as i32, ph as i32);
            }
        }
        Some(pos)
    }

    /// Keep open popups in step with their parents and content: when the
    /// owner widget moved, the parent changed size or the content wants
    /// another size, send `xdg_popup.reposition` with a new positioner
    /// (xdg_wm_base v3+; older compositors only get the new size). The
    /// popup's Ui takes the size of the configure that follows.
    pub(super) fn track_popups(&mut self) {
        let ids: Vec<WinId> = self
            .wins
            .iter()
            .filter(|w| matches!(w.kind, Kind::Popup(_)))
            .map(|w| w.id)
            .collect();
        for id in ids {
            let Some(i) = self.idx(id) else { continue };
            let Some(Kind::Popup(p)) = self.win(i).map(|w| &w.kind) else {
                continue;
            };
            let (parent, owner, min_width) = (p.parent, p.owner, p.place.min_width);
            let Some(parent_win) = self.idx(parent).and_then(|pi| self.win_mut(pi)) else {
                continue;
            };
            parent_win.ui.layout();
            let now = parent_win.ui.bounds(owner);
            let parent_size = parent_win.logical;
            let Some(w) = self.win_mut(i) else { continue };
            // The content's size only changes when something in it did.
            let content_changed = w.ui.has_damage();
            let pref = content_changed.then(|| w.ui.preferred_size(None));
            let Kind::Popup(p) = &mut w.kind else {
                continue;
            };
            let size = pref.map_or(p.geom.size, |s| popup_size(s, min_width));
            let Some(geom) = p.geom.update(p.owner_at, now, size, parent_size) else {
                continue;
            };
            p.geom = geom;
            p.owner_at = now;
            let place = p.place;
            let Surf::Popup(popup) = &w.surf else {
                continue;
            };
            let popup = popup.clone();
            if popup.xdg_popup().version() >= 3 {
                let Some(pos) = self.positioner(&place, &geom) else {
                    continue;
                };
                if let Some(Kind::Popup(p)) = self.win_mut(i).map(|w| &mut w.kind) {
                    p.token = p.token.wrapping_add(1);
                    popup.reposition(&pos, p.token);
                }
            } else {
                // No reposition before v3: the popup keeps its place, but
                // its surface still takes the content's new size.
                let new = (geom.size.0 as u32, geom.size.1 as u32);
                if let Some(w) = self.win_mut(i)
                    && w.logical != new
                {
                    w.logical = new;
                    w.apply_size();
                }
            }
        }
    }

    /// A popup (menu, combo list, tooltip) of window `from`, owned by widget
    /// `owner` of that window's Ui.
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
        let Some(from_win) = self.win(fi) else { return };
        let scale = from_win.scale();
        let (int_scale, frac_scale) = (from_win.int_scale, from_win.frac_scale);
        let (parent_size, owner_at) = (from_win.logical, from_win.ui.bounds(owner));
        let mut ui = from_win.ui.new_like();
        let pid = self.alloc_id();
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
        let (w, h) = popup_size(ui.preferred_size(None), min_width);
        ui.resize(w as f32, h as f32, scale);
        let place = Place {
            anchor,
            gravity,
            adjust,
            offset,
            min_width,
        };
        let geom = PopupGeom {
            anchor: anchor_rect,
            size: (w, h),
            parent: parent_size,
        };

        let Some(pos) = self.positioner(&place, &geom) else {
            return;
        };
        let Some(xdg) = self.xdg.as_ref() else { return };
        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, pid, qh);
        let Some(parent_surf) = self.win(fi).map(|w| &w.surf) else {
            return;
        };
        let parent = parent_surf.xdg_surface();
        let popup = match Popup::from_surface(parent.as_ref(), &pos, qh, wl.clone(), xdg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("rot-ui: cannot create a popup: {e}");
                return;
            }
        };
        if let Surf::Layer(l) = parent_surf {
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
                place,
                geom,
                owner_at,
                rect: None,
                token: 0,
            }),
            surf: Surf::Popup(popup),
            ui,
            viewport,
            fractional,
            int_scale,
            frac_scale,
            logical: (w as u32, h as u32),
            output: None,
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
        let Some(Kind::Popup(p)) = self.win(i).map(|w| &w.kind) else {
            return;
        };
        let (owner, parent, tooltip) = (p.owner, p.parent, p.tooltip);
        self.remove_tree(id);
        if tooltip {
            return;
        }
        if let Some(w) = self.idx(parent).and_then(|pi| self.win_mut(pi)) {
            w.ui.popup_result(owner, r);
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
                let w = self.win(i)?;
                w.ui.tooltip_target().map(|(wd, t, b)| (w.id, wd, t, b))
            })
        };
        match want {
            Some((win, widget, ref text, _))
                if self
                    .tip
                    .as_ref()
                    .is_some_and(|t| t.win == win && t.widget == widget && t.text == *text) => {}
            Some((win, widget, text, anchor)) => {
                self.hide_tooltip();
                let ms = self
                    .idx(win)
                    .and_then(|i| self.win(i))
                    .map_or(500, |w| tooltip_delay_ms(&w.ui.theme().tokens));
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
        let Some(w) = self.win_mut(i) else { return };
        if c.width > 0 && c.height > 0 {
            w.logical = (c.width as u32, c.height as u32);
        }
        w.configured = true;
        w.apply_size();
        // The final geometry (initial, reactive or after a reposition):
        // stored, and handed to the content with the resized Ui.
        let rect = IRect::new(
            c.position.0,
            c.position.1,
            w.logical.0 as i32,
            w.logical.1 as i32,
        );
        if let Kind::Popup(p) = &mut w.kind
            && p.rect != Some(rect)
        {
            p.rect = Some(rect);
            p.content.placed(&mut w.ui, rect);
        }
        self.draw_win(i, qh);
    }

    /// The compositor dismissed the popup (outside click, focus lost).
    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if let Some(id) = self
            .win_at(popup.wl_surface())
            .and_then(|i| self.win(i))
            .map(|w| w.id)
        {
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

#[cfg(test)]
mod geom_tests {
    use super::*;

    const BOX: Bounds = Bounds {
        x0: 10.0,
        y0: 20.0,
        x1: 110.0,
        y1: 44.0,
    };

    fn geom(anchor: Bounds) -> PopupGeom {
        PopupGeom {
            anchor,
            size: (120, 200),
            parent: (800, 600),
        }
    }

    #[test]
    fn size_covers_content_and_minimum_width() {
        assert_eq!(popup_size((99.2, 40.1), 0.0), (100, 41));
        assert_eq!(popup_size((80.0, 40.0), 150.5), (151, 40));
        assert_eq!(popup_size((0.0, 0.0), 0.0), (1, 1));
    }

    #[test]
    fn nothing_changed_needs_no_reposition() {
        let g = geom(BOX);
        assert_eq!(g.update(Some(BOX), Some(BOX), (120, 200), (800, 600)), None);
        // Sub-pixel layout noise is not a move.
        let noisy = BOX.translate(0.2, 0.0);
        assert_eq!(
            g.update(Some(BOX), Some(noisy), (120, 200), (800, 600)),
            None
        );
    }

    #[test]
    fn anchor_that_was_the_owner_follows_it() {
        let moved = Bounds::new(30.0, 60.0, 200.0, 84.0);
        let g = geom(BOX).update(Some(BOX), Some(moved), (120, 200), (900, 700));
        assert_eq!(
            g,
            Some(PopupGeom {
                anchor: moved,
                size: (120, 200),
                parent: (900, 700),
            })
        );
    }

    #[test]
    fn point_anchor_moves_with_the_owner() {
        let owner = Bounds::new(0.0, 0.0, 300.0, 300.0);
        let point = Bounds::new(50.0, 70.0, 51.0, 71.0);
        let g = geom(point)
            .update(
                Some(owner),
                Some(owner.translate(10.0, -5.0)),
                (120, 200),
                (800, 600),
            )
            .expect("moved");
        assert_eq!(g.anchor, Bounds::new(60.0, 65.0, 61.0, 66.0));
    }

    #[test]
    fn content_or_parent_size_changes_reposition() {
        let g = geom(BOX);
        // A filtered combo list got shorter.
        let shorter = g.update(Some(BOX), Some(BOX), (120, 80), (800, 600));
        assert_eq!(shorter.map(|g| g.size), Some((120, 80)));
        // The parent was resized; the owner is unknown: the anchor stays.
        let resized = g
            .update(None, None, (120, 200), (640, 480))
            .expect("resized");
        assert_eq!((resized.anchor, resized.parent), (BOX, (640, 480)));
    }
}
