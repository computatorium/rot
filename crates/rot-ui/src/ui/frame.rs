//! The frame clock: timers, animation frames and the tooltip delay.
//!
//! One mechanism serves every widget and the tree itself.
//!
//! - **Frames.** A widget asks for the next frame with
//!   [`Cx::request_frame`]; the platform draws it when the compositor's
//!   `wl_surface.frame` callback arrives and calls [`Ui::frame`], which runs
//!   [`Widget::frame`] for the widgets that asked (they ask again to
//!   continue). A hidden surface ([`Ui::set_visible`]) wants no frames.
//! - **Timers.** [`Cx::set_timer`] queues a deadline; the platform arms one
//!   timer for [`Ui::next_deadline`] over all trees and calls
//!   [`Ui::fire_timers`] when it expires.
//! - **Idle.** With no frame requested and no timer queued, nothing is
//!   armed and the process sleeps (core plan I7).
//!
//! [`Widget::changed`] runs after the app changed a widget
//! ([`Ui::add`], [`Ui::update`], [`Ui::get_mut`]) and after a theme change,
//! so a widget starts or stops animating from its own state.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::{Duration, Instant};

use super::*;
use crate::popup::PopupSpec;
use crate::theme::tooltip_delay_ms;

/// A timer set with [`Cx::set_timer`]; delivered to [`Widget::timer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TimerId(pub(crate) u64);

/// When a frame happens: its time and the time since the previous frame of
/// the same run of frames (zero for the first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTime {
    pub now: Instant,
    pub dt: Duration,
}

/// Who a timer belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Widget(WidgetId),
    Tooltip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    at: Instant,
    id: TimerId,
    owner: Owner,
}

impl Ord for Entry {
    fn cmp(&self, o: &Entry) -> std::cmp::Ordering {
        (self.at, self.id).cmp(&(o.at, o.id))
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, o: &Entry) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

/// The deadlines of one tree, earliest first.
#[derive(Default)]
pub(crate) struct Timers {
    heap: BinaryHeap<Reverse<Entry>>,
    next: u64,
}

impl Timers {
    fn add(&mut self, owner: Owner, at: Instant) -> TimerId {
        self.next += 1;
        let id = TimerId(self.next);
        self.heap.push(Reverse(Entry { at, id, owner }));
        id
    }

    /// A timer for widget `id` after `delay`.
    pub(crate) fn set(&mut self, id: WidgetId, delay: Duration) -> TimerId {
        self.add(Owner::Widget(id), Instant::now() + delay)
    }

    pub(crate) fn cancel(&mut self, id: TimerId) {
        self.heap.retain(|e| e.0.id != id);
    }

    fn cancel_owner(&mut self, owner: WidgetId) {
        self.heap.retain(|e| e.0.owner != Owner::Widget(owner));
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.heap.peek().map(|e| e.0.at)
    }

    /// The earliest timer due at `now` that was set before `horizon` (so a
    /// timer a handler sets for "now" waits for the next call).
    fn pop_due(&mut self, now: Instant, horizon: u64) -> Option<Entry> {
        let e = self.heap.peek()?.0;
        if e.at > now || e.id.0 > horizon {
            return None;
        }
        self.heap.pop().map(|r| r.0)
    }
}

/// The tooltip being waited for or shown on this tree.
pub(super) struct Tip {
    widget: WidgetId,
    text: String,
    anchor: Bounds,
    timer: Option<TimerId>,
    shown: bool,
}

impl Ui {
    // ── frames ──────────────────────────────────────────────────────────

    /// Some widget asked for another frame and the surface is visible: the
    /// platform requests a frame callback even without damage.
    pub fn wants_frame(&mut self) -> bool {
        self.flush_changed();
        self.visible && !self.animating.is_empty()
    }

    /// Run one frame at `now`: every widget that asked for it gets
    /// [`Widget::frame`]. A hidden surface runs none; its widgets keep
    /// asking from where they were when it shows again.
    pub fn frame(&mut self, now: Instant) {
        self.flush_changed();
        if !self.visible || self.animating.is_empty() {
            self.last_frame = None;
            return;
        }
        let dt = self
            .last_frame
            .map_or(Duration::ZERO, |l| now.saturating_duration_since(l));
        self.last_frame = Some(now);
        let t = FrameTime { now, dt };
        for id in std::mem::take(&mut self.animating) {
            self.call_with(id, false, |w, cx| {
                w.frame(cx, t);
                true
            });
        }
        if self.animating.is_empty() {
            self.last_frame = None;
        }
    }

    /// Register `id` for the next frame (once).
    pub(super) fn note_animating(&mut self, id: WidgetId) {
        if !self.animating.contains(&id) {
            self.animating.push(id);
        }
    }

    /// Queue `id` for [`Widget::changed`].
    pub(super) fn touch(&mut self, id: WidgetId) {
        if let Some(n) = self.node_mut(id)
            && !n.touched
        {
            n.touched = true;
            self.touched.push(id);
        }
    }

    /// Queue every widget (after a theme change: a switch of motion starts
    /// or stops animations).
    pub(super) fn touch_all(&mut self) {
        for i in 0..self.slots.len() {
            let id = self.slots.get(i).and_then(|s| {
                s.node.as_ref().map(|_| WidgetId {
                    index: i as u32,
                    generation: s.generation,
                })
            });
            if let Some(id) = id {
                self.touch(id);
            }
        }
    }

    /// Run [`Widget::changed`] for the widgets queued by [`Ui::touch`].
    pub(super) fn flush_changed(&mut self) {
        if self.touched.is_empty() {
            return;
        }
        for id in std::mem::take(&mut self.touched) {
            if let Some(n) = self.node_mut(id) {
                n.touched = false;
            }
            self.call_with(id, false, |w, cx| {
                w.changed(cx);
                true
            });
        }
    }

    // ── timers ──────────────────────────────────────────────────────────

    /// When the earliest timer of this tree expires; `None` when none is
    /// queued.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.timers.next_deadline()
    }

    /// Deliver every timer due at `now`: widget timers reach
    /// [`Widget::timer`], the tooltip delay opens the tooltip.
    pub fn fire_timers(&mut self, now: Instant) {
        let horizon = self.timers.next;
        while let Some(e) = self.timers.pop_due(now, horizon) {
            match e.owner {
                Owner::Widget(w) => {
                    self.call(w, |w, cx| {
                        w.timer(cx, e.id);
                        true
                    });
                }
                Owner::Tooltip => self.show_tooltip(e.id),
            }
        }
    }

    /// Cancel everything queued for a removed widget.
    pub(super) fn forget_widget(&mut self, id: WidgetId) {
        self.timers.cancel_owner(id);
        self.animating.retain(|a| *a != id);
        if self.tip.as_ref().is_some_and(|t| t.widget == id) {
            self.dismiss_tooltip();
        }
    }

    // ── tooltips ────────────────────────────────────────────────────────

    /// Arm, keep or drop the tooltip for what the pointer rests on. The
    /// platform calls it after every batch of input; `active` is false
    /// while the pointer is elsewhere or a menu holds the grab. The delay
    /// is a timer of this tree; when it fires, the popup is requested.
    pub fn sync_tooltip(&mut self, active: bool) {
        let want = if active { self.tooltip_target() } else { None };
        match (&self.tip, &want) {
            (None, None) => return,
            (Some(t), Some((w, text, _))) if t.widget == *w && t.text == *text => return,
            _ => {}
        }
        self.dismiss_tooltip();
        let Some((widget, text, anchor)) = want else {
            return;
        };
        let delay = Duration::from_millis(u64::from(tooltip_delay_ms(&self.theme().tokens)));
        let timer = self.timers.add(Owner::Tooltip, Instant::now() + delay);
        self.tip = Some(Tip {
            widget,
            text,
            anchor,
            timer: Some(timer),
            shown: false,
        });
    }

    /// Hide the tooltip now (a press, a key, a menu opening). The next
    /// [`Ui::sync_tooltip`] may arm it again.
    pub fn dismiss_tooltip(&mut self) {
        let Some(t) = self.tip.take() else { return };
        if let Some(id) = t.timer {
            self.timers.cancel(id);
        }
        if t.shown {
            self.surfaces.push(SurfaceRequest::CloseTooltip);
        }
    }

    fn show_tooltip(&mut self, timer: TimerId) {
        let Some(t) = self.tip.as_mut().filter(|t| t.timer == Some(timer)) else {
            return;
        };
        t.timer = None;
        t.shown = true;
        let spec = crate::widgets::tooltip_popup(&t.text, t.anchor);
        let owner = t.widget;
        self.surfaces
            .push(SurfaceRequest::OpenPopup { owner, spec });
    }

    // ── popups from the app ─────────────────────────────────────────────

    /// Open a popup owned by `owner` from the app (`App::event` or
    /// `App::message`); the outcome reaches the owner as [`Input::Popup`],
    /// like a popup the widget opened itself.
    pub fn open_popup(&mut self, owner: impl Into<WidgetId>, spec: PopupSpec) {
        let owner = owner.into();
        if self.node(owner).is_none() {
            return;
        }
        if !self.popup_owners.contains(&owner) {
            self.popup_owners.push(owner);
        }
        self.surfaces
            .push(SurfaceRequest::OpenPopup { owner, spec });
    }
}
