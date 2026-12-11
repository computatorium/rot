use taffy::Cache;

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Dirty(u8);

impl Dirty {
    pub(super) const STYLE: Dirty = Dirty(1);

    pub(super) const LAYOUT: Dirty = Dirty(2);

    pub(super) const PLACE: Dirty = Dirty(4);

    pub(super) const BELOW: Dirty = Dirty(8);

    pub(super) fn has(self, d: Dirty) -> bool {
        self.0 & d.0 != 0
    }
    pub(super) fn any(self) -> bool {
        self.0 != 0
    }
    pub(super) fn set(&mut self, d: Dirty) {
        self.0 |= d.0;
    }
    pub(super) fn clear(&mut self, d: Dirty) {
        self.0 &= !d.0;
    }
}

pub(super) struct Node {
    pub(super) parent: Option<WidgetId>,
    pub(super) children: Vec<WidgetId>,
    pub(super) layout: Layout,
    pub(super) look: Option<LookOverride>,
    pub(super) widget: Box<dyn Widget>,
    pub(super) bounds: Bounds,
    pub(super) px: PxRect,

    pub(super) clip: PxRect,

    pub(super) style: taffy::Style,

    pub(super) chrome: Chrome,

    pub(super) cache: Cache,

    pub(super) local: taffy::Layout,

    pub(super) pad_top: f32,
    pub(super) dirty: Dirty,

    pub(super) shown: bool,

    pub(super) scroll: f32,

    pub(super) placed_scroll: f32,

    pub(super) content_h: f32,
    pub(super) tooltip: Option<String>,

    pub(super) disabled: bool,

    pub(super) name: Option<String>,

    pub(super) hidden: bool,

    pub(super) drops: Vec<String>,
    pub(super) drop_actions: (crate::widget::DragActions, crate::widget::DragAction),

    pub(super) access_dirty: bool,

    pub(super) access_shown: bool,

    pub(super) touched: bool,
}

pub(super) struct Slot {
    pub(super) generation: u32,
    pub(super) node: Option<Node>,
}

impl Ui {
    pub(super) fn insert_node(
        &mut self,
        parent: Option<WidgetId>,
        index: Option<usize>,
        w: Box<dyn Widget>,
        layout: Layout,
    ) -> WidgetId {
        let global = w.wants_global_keys();
        let native = w.native_surface();
        let node = Node {
            parent,
            children: Vec::new(),
            layout,
            look: None,
            widget: w,
            bounds: Bounds::default(),
            px: PxRect::default(),
            clip: PxRect::default(),
            style: taffy::Style::DEFAULT,
            chrome: Chrome::default(),
            cache: Cache::new(),
            local: taffy::Layout::new(),
            pad_top: 0.0,
            dirty: Dirty::default(),
            shown: true,
            scroll: 0.0,
            placed_scroll: 0.0,
            content_h: 0.0,
            tooltip: None,
            disabled: false,
            name: None,
            hidden: false,
            drops: Vec::new(),
            drop_actions: (
                crate::widget::DragActions::COPY,
                crate::widget::DragAction::Copy,
            ),
            access_dirty: false,
            access_shown: false,
            touched: false,
        };
        let id = if let Some(i) = self.free.pop() {
            let generation = self.slots.get_mut(i as usize).map_or(0, |s| {
                s.generation += 1;
                s.node = Some(node);
                s.generation
            });
            WidgetId {
                index: i,
                generation,
            }
        } else {
            self.slots.push(Slot {
                generation: 0,
                node: Some(node),
            });
            WidgetId {
                index: (self.slots.len() - 1) as u32,
                generation: 0,
            }
        };
        if let Some(p) = parent
            && let Some(pn) = self.node_mut(p)
        {
            let at = index.map_or(pn.children.len(), |i| i.min(pn.children.len()));
            pn.children.insert(at, id);
        }
        if global {
            self.global_keys.push(id);
        }
        if native {
            self.native.push((id, None));
        }
        self.mark_access(id);
        self.touch(id);
        if let Some(p) = parent {
            self.mark_access(p);
        }

        self.mark(id, Dirty::STYLE);
        self.invalidate(id);
        if let Some(p) = parent {
            self.relayout(p);
        }
        id
    }

    pub(super) fn node(&self, id: WidgetId) -> Option<&Node> {
        let s = self.slots.get(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.node.as_ref()
    }

    pub(super) fn node_mut(&mut self, id: WidgetId) -> Option<&mut Node> {
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.node.as_mut()
    }

    pub fn root(&self) -> WidgetId {
        self.root
    }

    pub fn add<W: Widget>(&mut self, parent: impl Into<WidgetId>, w: W, layout: Layout) -> Id<W> {
        Id::new(self.insert_node(Some(parent.into()), None, Box::new(w), layout))
    }

    pub fn insert<W: Widget>(
        &mut self,
        parent: impl Into<WidgetId>,
        index: usize,
        w: W,
        layout: Layout,
    ) -> Id<W> {
        Id::new(self.insert_node(Some(parent.into()), Some(index), Box::new(w), layout))
    }

    pub fn remove(&mut self, id: impl Into<WidgetId>) -> bool {
        let id = id.into();
        if id == self.root {
            return false;
        }
        let Some(n) = self.node(id) else {
            return false;
        };
        let (parent, px) = (n.parent, n.px);
        if self.hover.is_some_and(|h| self.is_within(h, id)) {
            self.release_hover(parent);
        }

        let heir = self.focus.and_then(|f| {
            let mut sub = vec![id];
            let mut k = 0;
            while let Some(&at) = sub.get(k) {
                if let Some(n) = self.node(at) {
                    sub.extend(n.children.iter().copied());
                }
                k += 1;
            }
            if !sub.contains(&f) {
                return None;
            }
            let chain = self.focus_chain();
            let pos = chain.iter().position(|c| *c == f)?;
            let (before, after) = chain.split_at(pos);
            after
                .iter()
                .skip(1)
                .chain(before.iter().rev())
                .find(|c| !sub.contains(c))
                .copied()
        });
        if let Some(p) = parent
            && let Some(pn) = self.node_mut(p)
        {
            pn.children.retain(|c| *c != id);
        }
        self.damage.add(px);
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            if let Some(n) = self
                .slots
                .get_mut(i.index as usize)
                .and_then(|s| s.node.take())
            {
                stack.extend(n.children);
                self.free.push(i.index);
            }
            if self.focus == Some(i) {
                self.focus = None;
            }
            if self.capture.is_some_and(|(c, _)| c == i) {
                self.capture = None;
            }
            self.forget_widget(i);
            self.global_keys.retain(|g| *g != i);
            if self.native.iter().any(|(n, _)| *n == i) {
                self.native.retain(|(n, _)| *n != i);
                self.surfaces.push(SurfaceRequest::RemoveVideo(i));
            }
            if self.popup_owners.contains(&i) {
                self.popup_owners.retain(|o| *o != i);
                self.surfaces.push(SurfaceRequest::ClosePopupsOf(i));
            }
        }
        if let Some(h) = heir
            && self.focus.is_none()
        {
            self.set_focus(Some(h));
        }
        if let Some(p) = parent {
            self.relayout(p);
            self.mark_access(p);
        }
        self.order_stale = true;
        true
    }

    pub fn children(&self, id: impl Into<WidgetId>) -> &[WidgetId] {
        self.node(id.into()).map_or(&[], |n| &n.children)
    }

    pub fn get<W: Widget>(&self, id: Id<W>) -> Option<&W> {
        let any: &dyn Any = self.node(id.id)?.widget.as_ref();
        any.downcast_ref()
    }

    pub fn update<W: Widget, C: Into<Change>>(
        &mut self,
        id: Id<W>,
        f: impl FnOnce(&mut W) -> C,
    ) -> bool {
        let Some(n) = self.node_mut(id.id) else {
            return false;
        };
        let any: &mut dyn Any = n.widget.as_mut();
        let Some(w) = any.downcast_mut::<W>() else {
            return false;
        };
        match f(w).into() {
            Change::None => return false,
            Change::Paint => {}
            Change::Layout => self.relayout(id.id),
        }
        self.mark_access(id.id);
        self.touch(id.id);
        self.damage_node(id.id);
        true
    }

    pub fn get_mut<W: Widget>(&mut self, id: Id<W>) -> Option<&mut W> {
        self.mark_access(id.id);
        self.touch(id.id);
        let n = self.node_mut(id.id)?;
        let (px, clip) = (n.px, n.clip);
        self.damage.add(px.intersect(&clip));
        self.relayout(id.id);
        let n = self.node_mut(id.id)?;
        let any: &mut dyn Any = n.widget.as_mut();
        any.downcast_mut()
    }

    pub fn get_mut_quiet<W: Widget>(&mut self, id: Id<W>) -> Option<&mut W> {
        self.mark_access(id.id);
        self.touch(id.id);
        let any: &mut dyn Any = self.node_mut(id.id)?.widget.as_mut();
        any.downcast_mut()
    }

    pub fn layout_of(&self, id: impl Into<WidgetId>) -> Option<Layout> {
        self.node(id.into()).map(|n| n.layout)
    }

    pub fn set_layout(&mut self, id: impl Into<WidgetId>, l: Layout) -> bool {
        let id = id.into();
        if let Some(n) = self.node_mut(id)
            && n.layout != l
        {
            n.layout = l;
            self.relayout(id);
            return true;
        }
        false
    }

    pub fn set_look(&mut self, id: impl Into<WidgetId>, o: LookOverride) -> bool {
        let id = id.into();
        if let Some(n) = self.node_mut(id)
            && n.look.as_ref() != Some(&o)
        {
            n.look = Some(o);
            self.relayout(id);
            self.damage_node(id);
            return true;
        }
        false
    }

    pub fn set_disabled(&mut self, id: impl Into<WidgetId>, disabled: bool) -> bool {
        let id = id.into();
        let Some(n) = self.node_mut(id) else {
            return false;
        };
        if n.disabled == disabled {
            return false;
        }
        n.disabled = disabled;

        self.mark_access_subtree(id);
        self.order_stale = true;
        self.damage_node(id);
        if disabled
            && let Some(f) = self.focus
            && self.is_disabled(f)
        {
            self.set_focus(None);
        }
        true
    }

    pub fn set_hidden(&mut self, id: impl Into<WidgetId>, hidden: bool) -> bool {
        let id = id.into();
        if let Some(n) = self.node_mut(id)
            && n.hidden != hidden
        {
            n.hidden = hidden;
            self.mark(id, Dirty::STYLE);
            return true;
        }
        false
    }

    pub(super) fn is_shown(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| n.shown)
    }

    pub fn is_disabled(&self, id: impl Into<WidgetId>) -> bool {
        let mut at = Some(id.into());
        while let Some(i) = at {
            let Some(n) = self.node(i) else { return false };
            if n.disabled {
                return true;
            }
            at = n.parent;
        }
        false
    }

    pub fn set_name(&mut self, id: impl Into<WidgetId>, name: impl Into<String>) -> bool {
        let name = name.into();
        match self.node_mut(id.into()) {
            Some(n) if n.name.as_deref() != Some(&name) => {
                n.name = Some(name);
                true
            }
            _ => false,
        }
    }

    pub fn named(&self, name: &str) -> Option<WidgetId> {
        self.slots.iter().enumerate().find_map(|(i, s)| {
            let n = s.node.as_ref()?;
            (n.name.as_deref() == Some(name)).then_some(WidgetId {
                index: i as u32,
                generation: s.generation,
            })
        })
    }

    pub fn form_values(&self) -> Vec<(String, crate::dialog::Value)> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                if let (Some(name), Some(v)) = (&n.name, n.widget.form_value()) {
                    out.push((name.clone(), v));
                }
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    pub fn bounds(&self, id: impl Into<WidgetId>) -> Option<Bounds> {
        self.node(id.into()).map(|n| n.bounds)
    }
}
