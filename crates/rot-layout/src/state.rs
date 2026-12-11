use std::collections::HashMap;
use std::ops::{BitAnd, BitOr, BitXor};

use crate::floating::{Position, Snap, clamp_visible, place};
use crate::geom::{Dir, Orient, Point, PxRect, Rect, snap};
use crate::layout::{Frame, Layout, LayoutParams, cells};
use crate::rules::{Rule, Subject, WindowKind, resolve};
use crate::tree::{ContainerKind, Header, Tree, TreeParams};
use crate::{OutputId, WindowId};

const MIN_VISIBLE: f64 = 32.0;

const FULLSCREEN_Z: u64 = 1 << 62;

const ABOVE_Z: u64 = 1 << 61;

const MIN_SIZE: f64 = 48.0;

const MIN_OPACITY: f32 = 0.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct Tags(pub u32);

impl Tags {
    pub const NONE: Tags = Tags(0);

    pub fn single(i: u8) -> Tags {
        Tags(1u32.checked_shl(u32::from(i)).unwrap_or(0))
    }

    pub fn first_n(n: u8) -> Tags {
        Tags(if n >= 32 { u32::MAX } else { (1u32 << n) - 1 })
    }

    pub fn contains(self, i: u8) -> bool {
        !(self & Tags::single(i)).is_empty()
    }

    pub fn intersects(self, o: Tags) -> bool {
        !(self & o).is_empty()
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn first(self) -> Option<u8> {
        (!self.is_empty()).then(|| self.0.trailing_zeros() as u8)
    }

    pub fn count(self) -> u32 {
        self.0.count_ones()
    }

    pub fn iter(self) -> impl Iterator<Item = u8> {
        (0..32u8).filter(move |&i| self.contains(i))
    }
}

impl BitOr for Tags {
    type Output = Tags;
    fn bitor(self, o: Tags) -> Tags {
        Tags(self.0 | o.0)
    }
}

impl BitAnd for Tags {
    type Output = Tags;
    fn bitand(self, o: Tags) -> Tags {
        Tags(self.0 & o.0)
    }
}

impl BitXor for Tags {
    type Output = Tags;
    fn bitxor(self, o: Tags) -> Tags {
        Tags(self.0 ^ o.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LayoutMode {
    Auto(Layout),

    Tree,
}

impl Default for LayoutMode {
    fn default() -> Self {
        LayoutMode::Auto(Layout::default())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagState {
    pub name: Option<String>,

    pub mode: LayoutMode,

    pub params: LayoutParams,
    tree: Tree,
}

impl TagState {
    pub fn tree(&self) -> &Tree {
        &self.tree
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub id: OutputId,

    pub name: String,

    pub geometry: Rect,

    pub area: Rect,

    pub scale: f64,

    pub group: Option<u32>,
    visible: Tags,
    previous: Tags,
    primary: u8,
    tags: Vec<TagState>,
}

impl Output {
    pub fn visible(&self) -> Tags {
        self.visible
    }

    pub fn primary(&self) -> u8 {
        self.primary
    }

    pub fn tags(&self) -> &[TagState] {
        &self.tags
    }

    fn primary_tag(&self) -> Option<&TagState> {
        self.tags.get(usize::from(self.primary))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowProps {
    pub app_id: String,

    pub title: String,

    pub tag: String,

    pub kind: WindowKind,

    pub parent: Option<WindowId>,

    pub size: Option<(f64, f64)>,

    pub pointer: Option<Point>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: WindowId,

    pub output: Option<OutputId>,

    pub tags: Tags,

    pub floating: bool,

    pub float_rect: Option<Rect>,

    pub fullscreen: bool,

    pub urgent: bool,

    pub sticky: bool,

    pub no_focus: bool,

    pub scratchpad: Option<String>,

    pub above: bool,

    pub maximized: bool,

    pub minimized: Option<u64>,

    pub no_border: bool,

    pub opacity: f32,

    pub home: Option<String>,

    pub app_id: String,

    pub title: String,

    pub kind: WindowKind,

    pub parent: Option<WindowId>,

    pub tag: String,

    pub skip_switcher: bool,

    remember: Option<String>,
    desktop_hidden: bool,
    scratch_shown: bool,
    focus_serial: u64,
    stack_serial: u64,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Remembered {
    pub output: String,

    pub rect: Rect,

    pub above: bool,
}

impl Window {
    fn tiled(&self) -> bool {
        !self.floating && self.scratchpad.is_none() && self.minimized.is_none()
    }

    pub fn scratchpad_shown(&self) -> bool {
        self.scratch_shown
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub id: WindowId,

    pub output: Option<OutputId>,

    pub rect: Rect,

    pub rect_px: PxRect,

    pub visible: bool,

    pub floating: bool,

    pub fullscreen: bool,

    pub maximized: bool,

    pub z: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    windows: Vec<Window>,
    outputs: Vec<Output>,
    focused_output: Option<OutputId>,
    marks: Vec<(String, WindowId)>,
    tag_count: u8,
    serial: u64,
    places: HashMap<String, Remembered>,

    pub header_height: f64,
}

impl Default for State {
    fn default() -> Self {
        Self::new(9)
    }
}

impl State {
    pub fn new(tag_count: u8) -> Self {
        Self {
            windows: Vec::new(),
            outputs: Vec::new(),
            focused_output: None,
            marks: Vec::new(),
            tag_count: tag_count.clamp(1, 32),
            serial: 0,
            places: HashMap::new(),
            header_height: TreeParams::default().header_height,
        }
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs.iter().find(|o| o.id == id)
    }

    pub fn focused_output(&self) -> Option<OutputId> {
        self.focused_output
    }

    pub fn tag_count(&self) -> u8 {
        self.tag_count
    }

    pub fn set_tag_count(&mut self, count: u8) -> bool {
        let count = count.clamp(1, 32);
        if count == self.tag_count {
            return false;
        }
        self.tag_count = count;
        let valid = self.valid();
        let last = Tags::single(count - 1);
        for w in &mut self.windows {
            let kept = w.tags & valid;
            w.tags = if kept.is_empty() { last } else { kept };
        }
        for o in &mut self.outputs {
            o.tags.resize(usize::from(count), TagState::default());
            o.visible = if (o.visible & valid).is_empty() {
                Tags::single(0)
            } else {
                o.visible & valid
            };
            o.previous = if (o.previous & valid).is_empty() {
                o.visible
            } else {
                o.previous & valid
            };
            if !o.visible.contains(o.primary) {
                o.primary = o.visible.first().unwrap_or(0);
            }
        }
        self.sync_trees();
        true
    }

    pub fn focused(&self) -> Option<WindowId> {
        let o = self.focused_output?;
        self.windows
            .iter()
            .filter(|w| w.output == Some(o) && w.focus_serial > 0 && self.shown(w))
            .max_by_key(|w| w.focus_serial)
            .map(|w| w.id)
    }

    pub fn focus_history(&self, output: OutputId) -> Vec<WindowId> {
        let mut v: Vec<&Window> = self
            .windows
            .iter()
            .filter(|w| w.output == Some(output) && w.focus_serial > 0)
            .collect();
        v.sort_by_key(|w| std::cmp::Reverse(w.focus_serial));
        v.into_iter().map(|w| w.id).collect()
    }

    pub fn is_visible(&self, id: WindowId) -> bool {
        self.window(id).is_some_and(|w| self.shown(w))
    }

    fn wi(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.id == id)
    }

    fn output_mut(&mut self, id: OutputId) -> Option<&mut Output> {
        self.outputs.iter_mut().find(|o| o.id == id)
    }

    fn window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    fn oi(&self, id: OutputId) -> Option<usize> {
        self.outputs.iter().position(|o| o.id == id)
    }

    fn valid(&self) -> Tags {
        Tags::first_n(self.tag_count)
    }

    fn shown(&self, w: &Window) -> bool {
        w.output
            .and_then(|o| self.output(o))
            .is_some_and(|o| shown_on(w, o))
    }

    fn current_output(&self) -> Option<OutputId> {
        self.focused_output.or(self.outputs.first().map(|o| o.id))
    }

    pub fn arrange(&self) -> Vec<Placement> {
        let mut out: Vec<Placement> = self.windows.iter().map(|w| self.base(w)).collect();
        let mut index: Option<Vec<(WindowId, usize)>> = None;
        for o in &self.outputs {
            self.tile(o, &mut out, &mut index);
        }
        out
    }

    pub fn headers(&self) -> Vec<(OutputId, Header<PxRect>)> {
        let mut out = Vec::new();
        for o in &self.outputs {
            let Some(tag) = o.primary_tag() else { continue };
            if tag.mode == LayoutMode::Tree {
                let local = o.area.offset(-o.geometry.x, -o.geometry.y);
                let tl = tag.tree.arrange_px(local, &self.tree_params(tag), o.scale);
                out.extend(tl.headers.into_iter().map(|h| (o.id, h)));
            }
        }
        out
    }

    fn tree_params(&self, tag: &TagState) -> TreeParams {
        TreeParams {
            gaps_inner: tag.params.gaps_inner,
            gaps_outer: tag.params.gaps_outer,
            smart_gaps: tag.params.smart_gaps,
            header_height: self.header_height,
        }
    }

    fn base(&self, w: &Window) -> Placement {
        let mut p = Placement {
            id: w.id,
            output: w.output,
            rect: Rect::default(),
            rect_px: PxRect::default(),
            visible: false,
            floating: !w.tiled(),
            fullscreen: w.fullscreen,
            maximized: w.maximized,
            z: 0,
        };
        let Some(o) = w.output.and_then(|o| self.output(o)) else {
            return p;
        };
        let to_px = |r: Rect| snap(r.offset(-o.geometry.x, -o.geometry.y), o.scale);
        if !shown_on(w, o) {
            p.rect = w.float_rect.unwrap_or_default();
        } else if w.fullscreen {
            p.rect = o.geometry;
            p.rect_px = to_px(o.geometry);
            p.visible = true;
            p.z = FULLSCREEN_Z + w.stack_serial;
        } else if w.maximized {
            p.rect = o.area;
            p.rect_px = to_px(o.area);
            p.visible = true;
            p.z = self.layer_z(w);
        } else if !w.tiled() {
            let r = w.float_rect.unwrap_or_else(|| default_float(o.area, None));
            p.rect = clamp_visible(r, o.area, MIN_VISIBLE);
            p.rect_px = to_px(p.rect);
            p.visible = true;
            p.z = self.layer_z(w);
        }
        p
    }

    fn layer_z(&self, w: &Window) -> u64 {
        let own = 1 + w.stack_serial + if w.above { ABOVE_Z } else { 0 };
        match w.parent.and_then(|p| self.window(p)) {
            Some(p) => own.max(self.layer_z(p) + 1),
            None => own,
        }
    }

    fn tile(&self, o: &Output, out: &mut [Placement], index: &mut Option<Vec<(WindowId, usize)>>) {
        let Some(tag) = o.primary_tag() else { return };
        let local = o.area.offset(-o.geometry.x, -o.geometry.y);
        let (gx, gy) = (o.geometry.x, o.geometry.y);
        let tiled = |w: &Window| w.output == Some(o.id) && w.tiled() && shown_on(w, o);
        let apply = |p: &mut Placement, r: Rect, px: PxRect, visible: bool| {
            if !p.fullscreen && !p.maximized {
                p.rect = r.offset(gx, gy);
                p.rect_px = px;
                p.visible = visible;
            }
        };
        match tag.mode {
            LayoutMode::Auto(layout) => {
                let n = self.windows.iter().filter(|w| tiled(w)).count();
                let params = tag.params;
                let m = (params.master_count as usize).min(n);

                let first_hidden = if layout == Layout::Deck { m } else { 0 };
                let front = self
                    .windows
                    .iter()
                    .filter(|w| tiled(w))
                    .enumerate()
                    .skip(first_hidden)
                    .max_by_key(|(k, w)| (w.focus_serial, std::cmp::Reverse(*k)))
                    .map(|(k, _)| k);
                let frame = Frame::for_layout(layout, &params, local, n);
                let mut it = self.windows.iter().enumerate().filter(|(_, w)| tiled(w));
                let mut k = 0;
                cells(layout, &params, frame.inner, n, &mut |c| {
                    let Some((i, _)) = it.next() else { return };
                    let Some(slot) = out.get_mut(i) else { return };
                    let visible = !layout.overlapping() || k < first_hidden || Some(k) == front;
                    apply(slot, frame.logical(c, 0), frame.px(c, 0, o.scale), visible);
                    k += 1;
                });
            }
            LayoutMode::Tree => {
                let idx = index.get_or_insert_with(|| {
                    let mut v: Vec<_> = self
                        .windows
                        .iter()
                        .enumerate()
                        .map(|(i, w)| (w.id, i))
                        .collect();
                    v.sort_unstable();
                    v
                });
                let tp = self.tree_params(tag);
                let frame = tag.tree.frame(local, &tp);
                let tl = tag.tree.walk_all(&tp, frame, |e, ng| {
                    (frame.logical(e, ng), frame.px(e, ng, o.scale))
                });
                for tw in tl.windows {
                    let Some(&(_, i)) = idx
                        .binary_search_by_key(&tw.id, |e| e.0)
                        .ok()
                        .and_then(|j| idx.get(j))
                    else {
                        continue;
                    };
                    if let (Some(w), Some(slot)) = (self.windows.get(i), out.get_mut(i))
                        && tiled(w)
                    {
                        apply(slot, tw.rect.0, tw.rect.1, tw.visible);
                    }
                }
            }
        }
    }

    pub fn add_output(&mut self, id: OutputId, name: &str, geometry: Rect, area: Rect, scale: f64) {
        if let Some(o) = self.output_mut(id) {
            (o.name, o.geometry, o.area, o.scale) = (name.to_owned(), geometry, area, scale);
            return;
        }
        self.outputs.push(Output {
            id,
            name: name.to_owned(),
            geometry,
            area,
            scale,
            group: None,
            visible: Tags::single(0),
            previous: Tags::single(0),
            primary: 0,
            tags: vec![TagState::default(); usize::from(self.tag_count)],
        });
        for w in self
            .windows
            .iter_mut()
            .filter(|w| w.output.is_none() || w.home.as_deref() == Some(name))
        {
            w.output = Some(id);
        }
        self.focused_output.get_or_insert(id);
        self.sync_trees();
    }

    pub fn set_output_geometry(
        &mut self,
        id: OutputId,
        geometry: Rect,
        area: Rect,
        scale: f64,
    ) -> bool {
        let Some(o) = self.output_mut(id) else {
            return false;
        };
        (o.geometry, o.area, o.scale) = (geometry, area, scale);
        true
    }

    pub fn remove_output(&mut self, id: OutputId) -> bool {
        let Some(i) = self.oi(id) else { return false };
        self.outputs.remove(i);
        let to = self.outputs.first().map(|o| o.id);
        for w in self.windows.iter_mut().filter(|w| w.output == Some(id)) {
            w.output = to;
        }
        if self.focused_output == Some(id) {
            self.focused_output = to;
        }
        self.sync_trees();
        true
    }

    pub fn set_group(&mut self, id: OutputId, group: Option<u32>) -> bool {
        let Some(o) = self.output_mut(id) else {
            return false;
        };
        o.group = group;
        true
    }

    pub fn focus_output(&mut self, id: OutputId) -> bool {
        let ok = self.oi(id).is_some();
        if ok {
            self.focused_output = Some(id);
        }
        ok
    }

    pub fn view(&mut self, output: OutputId, tags: Tags) -> bool {
        self.set_visible(output, |_| tags)
    }

    pub fn toggle_view(&mut self, output: OutputId, tags: Tags) -> bool {
        self.set_visible(output, |v| v ^ tags)
    }

    pub fn view_previous(&mut self, output: OutputId) -> bool {
        let Some(prev) = self.output(output).map(|o| o.previous) else {
            return false;
        };
        self.view(output, prev)
    }

    fn set_visible(&mut self, output: OutputId, f: impl Fn(Tags) -> Tags) -> bool {
        let Some(group) = self.output(output).map(|o| o.group) else {
            return false;
        };
        let valid = self.valid();
        let mut changed = false;
        for o in &mut self.outputs {
            if o.id != output && (group.is_none() || o.group != group) {
                continue;
            }
            let new = f(o.visible) & valid;
            if new.is_empty() || new == o.visible {
                continue;
            }
            let added = new & Tags(!o.visible.0);
            o.previous = o.visible;
            o.visible = new;

            o.primary = match (added.count(), new.contains(o.primary)) {
                (1, _) => added.first().unwrap_or(0),
                (_, true) => o.primary,
                _ => new.first().unwrap_or(0),
            };
            changed = true;
        }
        self.focused_output = Some(output);
        changed
    }

    pub fn set_tag_name(&mut self, output: OutputId, tag: u8, name: Option<String>) -> bool {
        self.tag_mut(output, tag).map(|t| t.name = name).is_some()
    }

    pub fn set_layout(&mut self, output: OutputId, tag: u8, mode: LayoutMode) -> bool {
        let ok = self.tag_mut(output, tag).map(|t| t.mode = mode).is_some();
        self.sync_trees();
        ok
    }

    pub fn set_params(&mut self, output: OutputId, tag: u8, params: LayoutParams) -> bool {
        self.tag_mut(output, tag)
            .map(|t| t.params = params)
            .is_some()
    }

    pub fn inc_master(&mut self, output: OutputId, delta: i32) -> bool {
        self.primary_mut(output)
            .map(|t| {
                let mc = i64::from(t.params.master_count) + i64::from(delta);
                t.params.master_count = mc.clamp(0, i64::from(u32::MAX)) as u32;
            })
            .is_some()
    }

    pub fn dec_master(&mut self, output: OutputId) -> bool {
        self.inc_master(output, -1)
    }

    pub fn set_ratio(&mut self, output: OutputId, ratio: f64) -> bool {
        self.primary_mut(output)
            .map(|t| {
                t.params.master_ratio = LayoutParams {
                    master_ratio: ratio,
                    ..t.params
                }
                .ratio()
            })
            .is_some()
    }

    fn tag_mut(&mut self, output: OutputId, tag: u8) -> Option<&mut TagState> {
        self.output_mut(output)?.tags.get_mut(usize::from(tag))
    }

    fn primary_mut(&mut self, output: OutputId) -> Option<&mut TagState> {
        let o = self.output_mut(output)?;
        o.tags.get_mut(usize::from(o.primary))
    }

    pub fn add_window(&mut self, id: WindowId, props: WindowProps, rules: &[Rule]) -> bool {
        if self.wi(id).is_some() {
            return false;
        }
        let parent = props.parent.and_then(|p| self.window(p));
        let act = resolve(
            rules,
            &Subject {
                app_id: &props.app_id,
                title: &props.title,
                tag: &props.tag,
                kind: props.kind,
                transient: props.parent.is_some(),
            },
        );
        let remember = (act.remember == Some(true) && !props.tag.is_empty())
            .then(|| format!("{}\t{}", props.app_id, props.tag));
        let saved = remember.as_ref().and_then(|k| self.places.get(k)).cloned();
        let output = saved
            .as_ref()
            .and_then(|s| self.outputs.iter().find(|o| o.name == s.output))
            .map(|o| o.id)
            .or(act
                .output
                .as_deref()
                .and_then(|n| self.outputs.iter().find(|o| o.name == n).map(|o| o.id)))
            .or(parent.and_then(|p| p.output))
            .or(self.current_output());
        let out = output.and_then(|o| self.output(o));
        let tags = act
            .tags
            .map(|t| t & self.valid())
            .filter(|t| !t.is_empty())
            .or(parent.map(|p| p.tags))
            .or(out.map(|o| Tags::single(o.primary)))
            .unwrap_or(Tags::single(0));
        let scratch = act.scratchpad.clone();
        let floating = act.floating.unwrap_or(false) || scratch.is_some();
        let float_rect = match out {
            Some(o) if floating && let Some(s) = &saved => Some(clamp_visible(
                Rect::new(
                    o.area.x + s.rect.x,
                    o.area.y + s.rect.y,
                    s.rect.w.min(o.area.w),
                    s.rect.h.min(o.area.h),
                ),
                o.area,
                MIN_VISIBLE,
            )),
            Some(o) if floating => {
                let size = act
                    .size
                    .or(props.size)
                    .unwrap_or((o.area.w * 0.5, o.area.h * 0.5));
                let existing: Vec<Rect> = self
                    .windows
                    .iter()
                    .filter(|w| w.output == Some(o.id) && !w.tiled() && shown_on(w, o))
                    .filter_map(|w| w.float_rect)
                    .collect();
                let pos = act.position.unwrap_or_default();

                let parent_center = props
                    .parent
                    .filter(|_| pos == Position::Center)
                    .and_then(|p| {
                        self.arrange()
                            .into_iter()
                            .find(|pl| pl.id == p && pl.visible)
                    })
                    .map(|pl| pl.rect.center());
                Some(match parent_center {
                    Some(c) => place(Position::UnderPointer, size, o.area, &existing, Some(c)),
                    None => place(pos, size, o.area, &existing, props.pointer),
                })
            }
            _ => None,
        };
        let home = out.map(|o| o.name.clone());
        self.serial += 1;
        self.windows.push(Window {
            id,
            output,
            tags,
            floating,
            float_rect,
            fullscreen: act.fullscreen.unwrap_or(false),
            urgent: false,
            sticky: act.sticky.unwrap_or(false),
            no_focus: act.no_focus.unwrap_or(false),
            scratchpad: scratch,
            above: saved
                .as_ref()
                .map(|s| s.above)
                .or(act.above)
                .unwrap_or(false),
            maximized: act.maximized.unwrap_or(false),
            minimized: None,
            no_border: act.no_border.unwrap_or(false),
            opacity: act.opacity.map_or(1.0, |o| o.clamp(MIN_OPACITY, 1.0)),
            home,
            app_id: props.app_id,
            title: props.title,
            kind: props.kind,
            parent: props.parent,
            tag: props.tag,
            skip_switcher: act.skip_switcher.unwrap_or(false),
            remember,
            desktop_hidden: false,
            scratch_shown: false,
            focus_serial: 0,
            stack_serial: self.serial,
        });
        self.sync_trees();
        let i = self.windows.len().saturating_sub(1);
        let Some(w) = self.windows.get(i) else {
            return true;
        };
        if !w.no_focus && w.scratchpad.is_none() && self.shown(w) {
            self.raise_focus(i);
        }
        true
    }

    pub fn places(&self) -> &HashMap<String, Remembered> {
        &self.places
    }

    pub fn set_places(&mut self, places: HashMap<String, Remembered>) {
        self.places = places;
    }

    pub fn remember(&mut self) -> bool {
        let mut changed = false;
        for w in &self.windows {
            let (Some(key), Some(r), Some(o)) = (
                &w.remember,
                w.float_rect,
                w.output
                    .and_then(|o| self.outputs.iter().find(|x| x.id == o)),
            ) else {
                continue;
            };
            let now = Remembered {
                output: o.name.clone(),
                rect: Rect::new(r.x - o.area.x, r.y - o.area.y, r.w, r.h),
                above: w.above,
            };
            if self.places.get(key) != Some(&now) {
                self.places.insert(key.clone(), now);
                changed = true;
            }
        }
        changed
    }

    pub fn remove_window(&mut self, id: WindowId) -> bool {
        let Some(i) = self.wi(id) else { return false };
        self.windows.remove(i);
        self.marks.retain(|m| m.1 != id);
        self.sync_trees();
        true
    }

    pub fn tag_window(&mut self, id: WindowId, tags: Tags) -> bool {
        self.retag(id, |_| tags)
    }

    pub fn toggle_tag(&mut self, id: WindowId, tags: Tags) -> bool {
        self.retag(id, |t| t ^ tags)
    }

    fn retag(&mut self, id: WindowId, f: impl Fn(Tags) -> Tags) -> bool {
        let valid = self.valid();
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        let new = f(w.tags) & valid;
        if new.is_empty() {
            return false;
        }
        w.tags = new;
        self.sync_trees();
        true
    }

    pub fn move_to_output(&mut self, id: WindowId, output: OutputId) -> bool {
        let (Some(from), Some(to)) = (self.window(id), self.output(output)) else {
            return false;
        };
        let (to_area, to_tag, to_name) = (to.area, to.primary, to.name.clone());
        let from_area = from.output.and_then(|o| self.output(o)).map(|o| o.area);
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        if let (Some(r), Some(fa)) = (w.float_rect.as_mut(), from_area) {
            *r = r.offset(to_area.x - fa.x, to_area.y - fa.y);
        }
        w.output = Some(output);
        w.home = Some(to_name);
        w.tags = Tags::single(to_tag);
        self.sync_trees();
        true
    }

    pub fn set_floating(&mut self, id: WindowId, floating: bool) -> bool {
        let Some(w) = self.window(id) else {
            return false;
        };
        if floating && w.float_rect.is_none() {
            let area = w.output.and_then(|o| self.output(o)).map(|o| o.area);
            let current = self
                .arrange()
                .into_iter()
                .find(|p| p.id == id && p.visible)
                .map(|p| p.rect);
            if let Some(w) = self.window_mut(id) {
                w.float_rect = current.or(area.map(|a| default_float(a, None)));
            }
        }
        if let Some(w) = self.window_mut(id) {
            w.floating = floating;
        }
        self.sync_trees();
        true
    }

    pub fn toggle_floating(&mut self, id: WindowId) -> bool {
        let Some(f) = self.window(id).map(|w| w.floating) else {
            return false;
        };
        self.set_floating(id, !f)
    }

    pub fn move_floating(&mut self, id: WindowId, rect: Rect) -> bool {
        self.with(id, |w| w.float_rect = Some(rect))
    }

    pub fn toggle_fullscreen(&mut self, id: WindowId) -> bool {
        self.with(id, |w| w.fullscreen = !w.fullscreen)
    }

    pub fn set_fullscreen(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.fullscreen = on)
    }

    pub fn set_urgent(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.urgent = on)
    }

    pub fn set_sticky(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.sticky = on)
    }

    pub fn set_title(&mut self, id: WindowId, title: &str) -> bool {
        self.with(id, |w| w.title = title.to_owned())
    }

    pub fn set_above(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.above = on)
    }

    pub fn set_maximized(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.maximized = on)
    }

    pub fn toggle_maximized(&mut self, id: WindowId) -> bool {
        self.with(id, |w| w.maximized = !w.maximized)
    }

    pub fn set_no_border(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.no_border = on)
    }

    pub fn set_opacity(&mut self, id: WindowId, opacity: f32) -> bool {
        self.with(id, |w| w.opacity = opacity.clamp(MIN_OPACITY, 1.0))
    }

    pub fn set_minimized(&mut self, id: WindowId, on: bool) -> bool {
        self.serial += 1;
        let serial = self.serial;
        let ok = self.with(id, |w| {
            w.minimized = on.then_some(serial);
            w.desktop_hidden = false;
        });
        self.sync_trees();
        ok
    }

    pub fn restore_last(&mut self) -> bool {
        let last = self
            .windows
            .iter()
            .filter_map(|w| w.minimized.map(|s| (s, w.id)))
            .max()
            .map(|(_, id)| id);
        match last {
            Some(id) => self.focus(id),
            None => false,
        }
    }

    pub fn show_desktop(&mut self) -> bool {
        let Some(o) = self.current_output() else {
            return false;
        };
        let Some(visible) = self.output(o).map(|out| out.visible) else {
            return false;
        };
        self.serial += 1;
        let serial = self.serial;
        let on_output = |w: &Window| w.output == Some(o) && w.scratchpad.is_none();
        let any_shown = self.windows.iter().any(|w| {
            on_output(w) && w.minimized.is_none() && (w.sticky || w.tags.intersects(visible))
        });
        for w in self.windows.iter_mut().filter(|w| on_output(w)) {
            if any_shown {
                if w.minimized.is_none() && (w.sticky || w.tags.intersects(visible)) {
                    w.minimized = Some(serial);
                    w.desktop_hidden = true;
                }
            } else if w.desktop_hidden {
                w.minimized = None;
                w.desktop_hidden = false;
            }
        }
        self.sync_trees();
        true
    }

    pub fn snap(&mut self, id: WindowId, region: Snap) -> bool {
        let Some(area) = self
            .window(id)
            .and_then(|w| w.output)
            .and_then(|o| self.output(o))
            .map(|o| o.area)
        else {
            return false;
        };
        if region == Snap::Full {
            return self.toggle_maximized(id);
        }
        let rect = if region == Snap::Center {
            let size = self
                .arrange()
                .into_iter()
                .find(|p| p.id == id && p.visible)
                .map_or((area.w * 0.5, area.h * 0.5), |p| (p.rect.w, p.rect.h));
            place(Position::Center, size, area, &[], None)
        } else {
            region.rect(area)
        };
        self.with(id, |w| {
            w.maximized = false;
            w.float_rect = Some(rect);
        });
        self.set_floating(id, true)
    }

    pub fn move_by(&mut self, id: WindowId, dx: f64, dy: f64) -> bool {
        self.adjust_float(id, |r, _| r.offset(dx, dy))
    }

    pub fn resize_by(&mut self, id: WindowId, dw: f64, dh: f64) -> bool {
        self.adjust_float(id, |r, area| {
            Rect::new(
                r.x,
                r.y,
                (r.w + dw).clamp(MIN_SIZE, area.w.max(MIN_SIZE)),
                (r.h + dh).clamp(MIN_SIZE, area.h.max(MIN_SIZE)),
            )
        })
    }

    fn adjust_float(&mut self, id: WindowId, f: impl FnOnce(Rect, Rect) -> Rect) -> bool {
        let Some(w) = self.window(id) else {
            return false;
        };
        if w.tiled() || w.fullscreen || w.maximized {
            return false;
        }
        let Some(area) = w.output.and_then(|o| self.output(o)).map(|o| o.area) else {
            return false;
        };
        let cur = self
            .arrange()
            .into_iter()
            .find(|p| p.id == id && p.visible)
            .map(|p| p.rect);
        let Some(cur) = cur else { return false };
        self.move_floating(id, f(cur, area))
    }

    pub fn move_workspace(&mut self, from: OutputId, to: OutputId) -> bool {
        if from == to {
            return false;
        }
        let (Some(f), Some(t)) = (self.output(from), self.output(to)) else {
            return false;
        };
        let (tag, fa, ta, name) = (f.primary, f.area, t.area, t.name.clone());
        for w in self
            .windows
            .iter_mut()
            .filter(|w| w.output == Some(from) && w.tags.contains(tag) && !w.sticky)
        {
            if let Some(r) = w.float_rect.as_mut() {
                *r = r.offset(ta.x - fa.x, ta.y - fa.y);
            }
            w.output = Some(to);
            w.home = Some(name.clone());
        }
        self.sync_trees();
        self.view(to, Tags::single(tag));
        true
    }

    pub fn focus_recent(&mut self) -> bool {
        let Some(o) = self.current_output() else {
            return false;
        };
        let cur = self.focused();
        let next = self
            .focus_history(o)
            .into_iter()
            .find(|&id| Some(id) != cur && self.window(id).is_some_and(|w| w.scratchpad.is_none()));
        match next {
            Some(id) => self.focus(id),
            None => false,
        }
    }

    fn with(&mut self, id: WindowId, f: impl FnOnce(&mut Window)) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        f(w);
        true
    }

    pub fn swap_master(&mut self) -> bool {
        let Some(f) = self.focused() else {
            return false;
        };
        let o = self.window(f).and_then(|w| w.output);
        let order: Vec<usize> = (0..self.windows.len())
            .filter(|&i| {
                self.windows
                    .get(i)
                    .is_some_and(|w| w.output == o && w.tiled() && self.shown(w))
            })
            .collect();
        let Some(pos) = order
            .iter()
            .position(|&i| self.windows.get(i).is_some_and(|w| w.id == f))
        else {
            return false;
        };
        let other = if pos == 0 {
            order.get(1)
        } else {
            order.first()
        };
        let (Some(&j), Some(&k)) = (other, order.get(pos)) else {
            return false;
        };
        self.windows.swap(k, j);
        true
    }

    pub fn set_scratchpad(&mut self, id: WindowId, name: Option<String>) -> bool {
        let ok = self.with(id, |w| {
            w.scratch_shown = false;
            w.scratchpad = name;
        });
        self.sync_trees();
        ok
    }

    pub fn scratchpad_toggle(&mut self, name: &str) -> bool {
        let Some(i) = self
            .windows
            .iter()
            .position(|w| w.scratchpad.as_deref() == Some(name))
        else {
            return false;
        };
        let Some(fo) = self.current_output() else {
            return false;
        };
        let area = self.output(fo).map(|o| o.area).unwrap_or_default();
        let Some(w) = self.windows.get_mut(i) else {
            return false;
        };
        if w.scratch_shown && w.output == Some(fo) {
            w.scratch_shown = false;
            return true;
        }
        if w.output != Some(fo) || w.float_rect.is_none() {
            let size = w.float_rect.map(|r| (r.w, r.h));
            w.float_rect = Some(default_float(area, size));
        }
        w.output = Some(fo);
        w.scratch_shown = true;
        self.raise_focus(i);
        true
    }

    pub fn mark(&mut self, id: WindowId, name: &str) -> bool {
        if self.wi(id).is_none() {
            return false;
        }
        self.marks.retain(|m| m.0 != name);
        self.marks.push((name.to_owned(), id));
        true
    }

    pub fn focus_mark(&mut self, name: &str) -> bool {
        match self.marks.iter().find(|m| m.0 == name) {
            Some(&(_, id)) => self.focus(id),
            None => false,
        }
    }

    pub fn focus(&mut self, id: WindowId) -> bool {
        let Some(i) = self.wi(id) else { return false };
        let Some(w) = self.windows.get(i) else {
            return false;
        };
        let Some(o) = w.output else { return false };
        if w.minimized.is_some() {
            self.set_minimized(id, false);
        }
        let Some(w) = self.windows.get(i) else {
            return false;
        };
        if !self.shown(w) {
            if w.scratchpad.is_some() {
                if let Some(w) = self.windows.get_mut(i) {
                    w.scratch_shown = true;
                }
            } else if !w.sticky {
                let t = w.tags.first().unwrap_or(0);
                self.view(o, Tags::single(t));
            }
        }
        self.raise_focus(i);
        true
    }

    fn raise_focus(&mut self, i: usize) {
        self.serial += 1;
        let Some(w) = self.windows.get_mut(i) else {
            return;
        };
        w.focus_serial = self.serial;
        w.stack_serial = self.serial;
        w.urgent = false;
        let (id, out) = (w.id, w.output);
        self.focused_output = out.or(self.focused_output);
        if let Some(o) = out.and_then(|o| self.output_mut(o)) {
            for t in &mut o.tags {
                if t.mode == LayoutMode::Tree {
                    t.tree.set_focus(id);
                }
            }
        }
    }

    pub fn focus_next(&mut self, forward: bool) -> bool {
        let Some(o) = self.current_output() else {
            return false;
        };
        let order = self.cycle_order(o);
        if order.is_empty() {
            return false;
        }
        let cur = self
            .focused()
            .and_then(|f| order.iter().position(|&x| x == f));
        let n = order.len();
        let next = match cur {
            Some(p) if forward => (p + 1) % n,
            Some(p) => (p + n - 1) % n,
            None => 0,
        };
        match order.get(next) {
            Some(&id) => self.focus(id),
            None => false,
        }
    }

    fn cycle_order(&self, o: OutputId) -> Vec<WindowId> {
        let Some(out) = self.output(o) else {
            return Vec::new();
        };
        let Some(tag) = out.primary_tag() else {
            return Vec::new();
        };
        let on = |w: &&Window| w.output == Some(o) && shown_on(w, out);
        let mut v: Vec<WindowId> = match tag.mode {
            LayoutMode::Tree => tag.tree.leaves(),
            LayoutMode::Auto(_) => self
                .windows
                .iter()
                .filter(|w| on(w) && w.tiled())
                .map(|w| w.id)
                .collect(),
        };
        v.extend(
            self.windows
                .iter()
                .filter(|w| on(w) && !w.tiled())
                .map(|w| w.id),
        );
        v
    }

    pub fn focus_dir(&mut self, dir: Dir) -> bool {
        match self.neighbour(dir, false) {
            Some(id) => self.focus(id),
            None => false,
        }
    }

    pub fn move_dir(&mut self, dir: Dir) -> bool {
        let Some(f) = self.focused() else {
            return false;
        };
        if let Some(t) = self.focused_tree() {
            return t.move_dir(dir);
        }
        let Some(other) = self.neighbour(dir, true) else {
            return false;
        };
        let (Some(a), Some(b)) = (self.wi(f), self.wi(other)) else {
            return false;
        };
        self.windows.swap(a, b);
        true
    }

    pub fn resize(&mut self, orient: Orient, delta: f64) -> bool {
        if let Some(t) = self.focused_tree() {
            return t.resize(orient, delta);
        }
        let Some(o) = self.current_output() else {
            return false;
        };
        let Some(r) = self
            .output(o)
            .and_then(|out| out.primary_tag())
            .map(|tag| tag.params.ratio())
        else {
            return false;
        };
        self.set_ratio(o, r + delta)
    }

    pub fn tree_split(&mut self, orient: Orient) -> bool {
        self.focused_tree().map(|t| t.split(orient)).is_some()
    }

    pub fn tree_set_kind(&mut self, kind: ContainerKind) -> bool {
        self.focused_tree().map(|t| t.set_kind(kind)).is_some()
    }

    fn focused_tree(&mut self) -> Option<&mut Tree> {
        let f = self.focused()?;
        let w = self.window(f)?;
        if !w.tiled() {
            return None;
        }
        let oid = w.output?;
        let o = self.output_mut(oid)?;
        let tag = o.tags.get_mut(usize::from(o.primary))?;
        if tag.mode != LayoutMode::Tree || !tag.tree.set_focus(f) {
            return None;
        }
        Some(&mut tag.tree)
    }

    fn neighbour(&self, dir: Dir, same_output_tiled: bool) -> Option<WindowId> {
        let f = self.focused()?;
        let ps = self.arrange();
        let cur = ps.iter().find(|p| p.id == f && p.visible)?;
        let cr = cur.rect;
        let serial = |id| self.window(id).map_or(0, |w| w.focus_serial);
        ps.iter()
            .filter(|p| p.visible && p.id != f)
            .filter(|p| !same_output_tiled || (p.output == cur.output && !p.floating))
            .filter_map(|p| {
                let (c, cc) = (p.rect, p.rect.center());
                let (beyond, along, perp) = match dir {
                    Dir::Right => (
                        cc.x > cr.right(),
                        c.x - cr.right(),
                        span_gap(c.y, c.bottom(), cr.y, cr.bottom()),
                    ),
                    Dir::Left => (
                        cc.x < cr.x,
                        cr.x - c.right(),
                        span_gap(c.y, c.bottom(), cr.y, cr.bottom()),
                    ),
                    Dir::Down => (
                        cc.y > cr.bottom(),
                        c.y - cr.bottom(),
                        span_gap(c.x, c.right(), cr.x, cr.right()),
                    ),
                    Dir::Up => (
                        cc.y < cr.y,
                        cr.y - c.bottom(),
                        span_gap(c.x, c.right(), cr.x, cr.right()),
                    ),
                };
                beyond.then_some((along.max(0.0), perp, p.id))
            })
            .min_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then(a.0.total_cmp(&b.0))
                    .then(serial(b.2).cmp(&serial(a.2)))
            })
            .map(|c| c.2)
    }

    fn sync_trees(&mut self) {
        let windows = &self.windows;
        for o in &mut self.outputs {
            let oid = o.id;
            for (t, tag) in o.tags.iter_mut().enumerate() {
                if tag.mode != LayoutMode::Tree {
                    continue;
                }
                let member =
                    |w: &Window| w.output == Some(oid) && w.tiled() && w.tags.contains(t as u8);
                for id in tag.tree.leaves() {
                    if !windows.iter().any(|w| w.id == id && member(w)) {
                        tag.tree.remove(id);
                    }
                }
                for w in windows.iter().filter(|w| member(w)) {
                    tag.tree.insert(w.id);
                }
            }
        }
    }
}

fn shown_on(w: &Window, o: &Output) -> bool {
    if w.minimized.is_some() {
        false
    } else if w.scratchpad.is_some() {
        w.scratch_shown
    } else {
        w.sticky || w.tags.intersects(o.visible)
    }
}

fn span_gap(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    (a0.max(b0) - a1.min(b1)).max(0.0)
}

fn default_float(area: Rect, size: Option<(f64, f64)>) -> Rect {
    let size = size.unwrap_or((area.w * 0.6, area.h * 0.6));
    place(Position::Center, size, area, &[], None)
}
