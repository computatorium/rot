//! Input.

use super::*;

impl Ui {
    // ── focus ───────────────────────────────────────────────────────────

    pub fn focused(&self) -> Option<WidgetId> {
        self.focus
    }

    /// Focusable nodes in tree order. Controls scrolled out of view stay in
    /// the chain (focusing one scrolls it into view); only widgets without
    /// any area (hidden) are skipped.
    pub(super) fn focus_chain(&self) -> Vec<WidgetId> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                if n.disabled {
                    continue;
                }
                if n.widget.focusable() && !n.px.is_empty() {
                    out.push(id);
                }
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    pub fn set_focus(&mut self, id: Option<WidgetId>) {
        if self.focus == id {
            return;
        }
        if let Some(old) = self.focus.take() {
            self.deliver(old, &Input::FocusOut);
            self.damage_node(old);
            if self.node(old).is_some() {
                self.events.push_back(Event::FocusLost(old));
            }
        }
        self.focus = id;
        if let Some(new) = id {
            self.deliver(new, &Input::FocusIn);
            self.damage_node(new);
            self.scroll_into_view(new);
        }
        self.access.focus = true;
    }

    /// F6: focus moves to the next (or, backwards, previous) pane of the
    /// nearest split pane around the focus: its first focusable widget.
    /// False when the focus is in none or the other pane has nothing to
    /// focus.
    pub(super) fn cycle_panes(&mut self, forward: bool) -> bool {
        let Some(f) = self.focus else { return false };
        let mut child = f;
        let mut at = self.node(f).and_then(|n| n.parent);
        while let Some(p) = at {
            let Some(pn) = self.node(p) else {
                return false;
            };
            if pn.widget.cycles_panes() {
                let panes: Vec<WidgetId> = pn
                    .children
                    .iter()
                    .copied()
                    .filter(|c| self.is_shown(*c))
                    .collect();
                let Some(i) = panes.iter().position(|c| *c == child) else {
                    return false;
                };
                let n = panes.len();
                let Some(&target) = panes.get((i + if forward { 1 } else { n - 1 }) % n) else {
                    return false;
                };
                let first = self
                    .focus_chain()
                    .into_iter()
                    .find(|c| self.is_within(*c, target));
                if let Some(t) = first
                    && t != f
                {
                    self.set_focus(Some(t));
                    return true;
                }
                return false;
            }
            child = p;
            at = pn.parent;
        }
        false
    }

    /// `id` is `ancestor` or below it.
    pub(super) fn is_within(&self, id: WidgetId, ancestor: WidgetId) -> bool {
        let mut at = Some(id);
        while let Some(i) = at {
            if i == ancestor {
                return true;
            }
            at = self.node(i).and_then(|n| n.parent);
        }
        false
    }

    /// Move focus along the chain (`forward` = Tab). Returns false when the
    /// chain is empty.
    pub fn focus_next(&mut self, forward: bool) -> bool {
        self.layout();
        let chain = self.focus_chain();
        if chain.is_empty() {
            return false;
        }
        let pos = self.focus.and_then(|f| chain.iter().position(|c| *c == f));
        let next = match (pos, forward) {
            (None, true) => 0,
            (None, false) => chain.len() - 1,
            (Some(i), true) => (i + 1) % chain.len(),
            (Some(i), false) => (i + chain.len() - 1) % chain.len(),
        };
        self.set_focus(chain.get(next).copied());
        true
    }

    pub(super) fn scroll_into_view(&mut self, id: WidgetId) {
        let Some(b) = self.node(id).map(|n| n.bounds) else {
            return;
        };
        let mut p = self.node(id).and_then(|n| n.parent);
        let m = self.metrics();
        while let Some(pid) = p {
            let Some(pn) = self.node(pid) else { return };
            if pn.layout.arrange == Arrange::Scroll {
                let inner = pn
                    .bounds
                    .inset(pn.layout.pad_x.resolve(&m), pn.layout.pad_y.resolve(&m));
                let mut s = pn.scroll;
                if b.y0 < inner.y0 {
                    s -= inner.y0 - b.y0;
                } else if b.y1 > inner.y1 {
                    s += b.y1 - inner.y1;
                }
                if s != pn.scroll
                    && let Some(pn) = self.node_mut(pid)
                {
                    pn.scroll = s.max(0.0);
                    self.mark(pid, Dirty::PLACE);
                }
                return;
            }
            p = pn.parent;
        }
    }

    /// The surface gained or lost keyboard focus (focus rings follow).
    /// Keyboard modifiers now held, for pointer gestures (Ctrl/Shift click).
    pub fn set_modifiers(&mut self, m: crate::widget::Mods) {
        self.mods = m;
    }

    pub fn set_visible(&mut self, v: bool) {
        if self.visible != v {
            self.visible = v;
            self.events.push_back(Event::Visible(v));
        }
    }

    pub fn set_window_focused(&mut self, f: bool) {
        if self.window_focused != f {
            self.window_focused = f;
            if let Some(id) = self.focus {
                self.damage_node(id);
            }
        }
    }

    // ── input ───────────────────────────────────────────────────────────

    /// Deliver input to one widget and apply what it asked for.
    pub(super) fn deliver(&mut self, id: WidgetId, ev: &Input) -> bool {
        if !matches!(ev, Input::FocusOut | Input::PointerLeave) && self.is_disabled(id) {
            return false;
        }
        // Hovering cannot change what a widget tells assistive technology
        // (only a drag, which has the pointer captured, can).
        let hover_only = matches!(ev, Input::PointerEnter | Input::PointerLeave)
            || (matches!(ev, Input::PointerMove { .. }) && self.capture.is_none());
        self.call_with(id, !hover_only, |w, cx| w.input(cx, ev))
    }

    /// Run `f` on a widget with its context, then apply what it asked for
    /// (repaint, relayout, focus).
    pub(super) fn call(
        &mut self,
        id: WidgetId,
        f: impl FnOnce(&mut dyn Widget, &mut Cx<'_>) -> bool,
    ) -> bool {
        self.call_with(id, true, f)
    }

    /// [`Ui::call`]; `access`: a repaint it asks for may have changed what
    /// the widget exports for accessibility.
    pub(super) fn call_with(
        &mut self,
        id: WidgetId,
        access: bool,
        f: impl FnOnce(&mut dyn Widget, &mut Cx<'_>) -> bool,
    ) -> bool {
        let before = self.surfaces.len();
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return false;
        };
        let Some((w, mut cx)) = self.cx_parts(id, &mut g) else {
            return false;
        };
        let used = f(&mut **w, &mut cx);
        let (repaint, relayout, focus_me, frame) = (cx.repaint, cx.relayout, cx.focus_me, cx.frame);
        let mut rects = std::mem::take(&mut cx.repaint_rects);
        drop(g);
        if self
            .surfaces
            .get(before..)
            .unwrap_or_default()
            .iter()
            .any(|s| matches!(s, SurfaceRequest::OpenPopup { owner, .. } if *owner == id))
            && !self.popup_owners.contains(&id)
        {
            self.popup_owners.push(id);
        }
        if frame {
            self.note_animating(id);
        }
        if relayout {
            self.relayout(id);
        }
        if repaint || relayout {
            self.damage_node(id);
        }
        let partial = !rects.is_empty();
        for b in rects.drain(..) {
            self.damage_bounds(id, b);
        }
        self.scratch_rects = rects;
        if access && (repaint || relayout || partial) {
            self.mark_access(id);
        }
        if focus_me {
            self.set_focus(Some(id));
        }
        used
    }

    pub(super) fn hit(&self, x: f32, y: f32) -> Option<WidgetId> {
        let p = (
            crate::geom::hit_px(x, self.scale),
            crate::geom::hit_px(y, self.scale),
        );
        let inside = |n: &Node| {
            let r = n.px.intersect(&n.clip);
            p.0 >= r.x0 && p.0 < r.x1 && p.1 >= r.y0 && p.1 < r.y1
        };
        let mut cur = self.root;
        if !self.node(cur).is_some_and(inside) {
            return None;
        }
        'down: loop {
            let n = self.node(cur)?;
            for c in n.children.iter().rev() {
                if self.node(*c).is_some_and(inside) {
                    cur = *c;
                    continue 'down;
                }
            }
            return Some(cur);
        }
    }

    /// Cursor shape for the hovered widget.
    pub fn cursor(&self) -> CursorShape {
        self.hover
            .and_then(|h| self.node(h))
            .map_or(CursorShape::Default, |n| n.widget.cursor())
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.layout();
        self.pointer = Some((x, y));
        if let Some((id, grab)) = self.sb_drag {
            self.drag_scrollbar(id, y, grab);
            return;
        }
        if let Some((c, _)) = self.capture {
            self.deliver(c, &Input::PointerMove { x, y });
            return;
        }
        let h = self.hit(x, y);
        if h != self.hover {
            let old = std::mem::replace(&mut self.hover, h);
            self.move_hover(old, h);
        }
        if let Some(h) = h {
            self.deliver(h, &Input::PointerMove { x, y });
        }
    }

    pub fn pointer_leave(&mut self) {
        self.pointer = None;
        if self.capture.is_none()
            && let Some(old) = self.hover.take()
        {
            self.move_hover(Some(old), None);
        }
    }

    /// The pointer went from the subtree of `old` to the one of `new`:
    /// every widget it left gets `PointerLeave` and every widget it
    /// entered `PointerEnter`, innermost first. The hit nodes themselves
    /// repaint (hover looks); their ancestors only hear about it.
    fn move_hover(&mut self, old: Option<WidgetId>, new: Option<WidgetId>) {
        let mut cur = old;
        while let Some(id) = cur {
            if new.is_some_and(|n| self.is_within(n, id)) {
                break;
            }
            self.deliver(id, &Input::PointerLeave);
            if Some(id) == old {
                self.damage_node(id);
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
        let mut cur = new;
        while let Some(id) = cur {
            if old.is_some_and(|o| self.is_within(o, id)) {
                break;
            }
            self.deliver(id, &Input::PointerEnter);
            if Some(id) == new {
                self.damage_node(id);
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
    }

    /// Where a press of `button` on `hit` goes first: the outermost
    /// ancestor that claims it, else `hit` itself.
    fn press_target(&self, hit: WidgetId, button: u32) -> WidgetId {
        let mut target = hit;
        let mut cur = Some(hit);
        while let Some(id) = cur {
            let Some(n) = self.node(id) else { break };
            if n.widget.claims_press(button) && !n.disabled {
                target = id;
            }
            cur = n.parent;
        }
        target
    }

    /// Button press/release at the last pointer position. `time_ms` is the
    /// event timestamp (for double clicks).
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time_ms: u32) {
        self.layout();
        let Some((x, y)) = self.pointer else { return };
        if pressed {
            if self.capture.is_some() || self.sb_drag.is_some() {
                return;
            }
            if button == BUTTON_LEFT && self.press_scrollbar(x, y) {
                return;
            }
            let Some(hit) = self.hit(x, y) else { return };
            let t = self.press_target(hit, button);
            let repeat = matches!(self.last_click, Some((lt, lb, lx, ly, _))
                if lt == t
                    && lb == button
                    && (x - lx).abs() <= MULTI_CLICK_PX
                    && (y - ly).abs() <= MULTI_CLICK_PX)
                && self.click_time_ok(time_ms);
            let count = match self.last_click {
                Some((.., n)) if repeat => (n + 1).min(3),
                _ => 1,
            };
            self.last_click = Some((t, button, x, y, count));
            self.last_click_time = Some(time_ms);
            self.capture = Some((t, button));
            if self.node(t).is_some_and(|n| n.widget.focusable()) && !self.is_disabled(t) {
                self.set_focus(Some(t));
            }
            if self.node(t).is_none_or(|n| n.widget.press_feedback()) {
                self.damage_node(t);
            }
            let ev = Input::Press {
                button,
                x,
                y,
                count,
            };
            // A press nobody uses goes up to the ancestors until one does:
            // a context-menu container sees right clicks on its children,
            // a pointer area every press on its content.
            let mut target = t;
            if !self.deliver(t, &ev) {
                let mut up = self.node(t).and_then(|n| n.parent);
                while let Some(p) = up {
                    if self.deliver(p, &ev) {
                        target = p;
                        break;
                    }
                    up = self.node(p).and_then(|n| n.parent);
                }
            }
            self.capture = Some((target, button));
        } else if self.sb_drag.is_some() && button == BUTTON_LEFT {
            if let Some((id, _)) = self.sb_drag.take() {
                self.damage_node(id);
            }
        } else if let Some((c, b)) = self.capture
            && b == button
        {
            self.capture = None;
            let inside = self.hit(x, y).is_some_and(|h| self.is_within(h, c));
            if self.node(c).is_none_or(|n| n.widget.press_feedback()) {
                self.damage_node(c);
            }
            self.deliver(
                c,
                &Input::Release {
                    button,
                    x,
                    y,
                    inside,
                },
            );
            // Hover may have changed while captured.
            self.pointer_move(x, y);
        }
    }

    /// Scroll at the pointer. Bubbles from the hovered widget to the first
    /// ancestor that consumes it; scroll areas consume vertical scrolling.
    pub fn scroll(&mut self, dx: f32, dy: f32, steps120_x: i32, steps120_y: i32) {
        self.layout();
        let Some((x, y)) = self.pointer else { return };
        let mut cur = self.hit(x, y);
        let ev = Input::Scroll {
            dx,
            dy,
            steps120_x,
            steps120_y,
        };
        let step = self.metrics().control_h * 3.0;
        while let Some(id) = cur {
            if self.deliver(id, &ev) {
                return;
            }
            let Some(n) = self.node_mut(id) else { return };
            if n.layout.arrange == Arrange::Scroll && dy != 0.0 {
                let delta = if steps120_y != 0 {
                    step * steps120_y as f32 / 120.0
                } else {
                    dy
                };
                n.scroll = (n.scroll + delta).max(0.0);
                self.mark(id, Dirty::PLACE);
                return;
            }
            cur = n.parent;
        }
    }

    /// Keyboard input after the application's own key handling: the
    /// focused widget first, then Tab/Shift+Tab focus movement, then Escape
    /// as [`Event::Cancel`]; anything left becomes [`Event::Key`].
    /// Route one key press: global shortcuts, widgets that listen to every
    /// key (menu bar), the focused widget and its ancestors, focus-scoped
    /// shortcuts, then Tab and Escape.
    pub fn key(&mut self, k: KeyPress) {
        self.layout();
        if let Some(cmd) = self.shortcuts.lookup(&k, Scope::Global) {
            let cmd = cmd.to_string();
            self.events.push_back(Event::Command(cmd));
            return;
        }
        for i in 0.. {
            let Some(&id) = self.global_keys.get(i) else {
                break;
            };
            if !self.is_disabled(id) && self.call(id, |w, cx| w.global_key(cx, &k)) {
                return;
            }
        }
        // The focused widget first, then up through its ancestors (a context
        // menu container sees the Menu key pressed in a child).
        let mut at = self.focus;
        while let Some(id) = at {
            if self.deliver(id, &Input::Key(k.clone())) {
                return;
            }
            at = self.node(id).and_then(|n| n.parent);
        }
        if let Some(cmd) = self.shortcuts.lookup(&k, Scope::Focused) {
            let cmd = cmd.to_string();
            self.events.push_back(Event::Command(cmd));
            return;
        }
        match k.key {
            Key::F(6) if !k.mods.ctrl && !k.mods.alt && self.cycle_panes(!k.mods.shift) => {}
            Key::Tab if !k.mods.ctrl && !k.mods.alt && self.focus_next(!k.mods.shift) => {}
            Key::Escape if k.mods == crate::widget::Mods::default() => {
                self.events.push_back(Event::Cancel)
            }
            _ => self.events.push_back(Event::Key(k)),
        }
    }

    pub fn paste(&mut self, target: WidgetId, text: String) {
        self.deliver(target, &Input::Paste(text));
    }

    /// Clipboard data for `target`: the widget's if it takes it, the app's
    /// ([`Event::Pasted`]) otherwise.
    pub fn paste_data(&mut self, target: WidgetId, mime: String, data: Vec<u8>) {
        let ev = Input::PasteData { mime, data };
        if !self.deliver(target, &ev)
            && let Input::PasteData { mime, data } = ev
        {
            self.events.push_back(Event::Pasted(target, mime, data));
        }
    }

    /// A paste into `target` could not be delivered (too large); the app
    /// gets [`Event::PasteFailed`] instead of truncated data.
    pub fn paste_failed(&mut self, target: WidgetId, message: String) {
        self.events.push_back(Event::PasteFailed(target, message));
    }

    /// Input-method input for the focused widget.
    pub fn ime_input(&mut self, ev: Input) {
        if let Some(f) = self.focus {
            self.deliver(f, &ev);
        }
    }

    /// IME state of the focused widget (caret rect in window coordinates).
    pub fn ime(&self) -> Option<ImeState> {
        self.focus
            .and_then(|f| self.node(f))
            .and_then(|n| n.widget.ime())
    }

    /// Tell the application the surface was closed.
    pub fn close_requested(&mut self) {
        self.events.push_back(Event::CloseRequested);
    }
}
