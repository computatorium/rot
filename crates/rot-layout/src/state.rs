//! The window-manager state: outputs, tags, windows, focus.
//!
//! # Tags are workspaces
//!
//! Each output owns `tag_count` (≤ 32) tags. A tag has an optional name, a
//! [`LayoutMode`] and [`LayoutParams`]. A window belongs to one output and
//! carries a [`Tags`] mask; it is shown when the mask intersects the
//! output's visible tags (or it is sticky, or it is a shown scratchpad).
//! The layout used for an output is that of its *primary* tag — the tag
//! most recently selected with [`State::view`] (or the lowest visible one).
//! Outputs sharing a [`Output::group`] id switch tags together.
//!
//! # Focus
//!
//! Every focus bumps a monotonically increasing serial on the window, so
//! each output's focus history (MRU) is simply "windows on that output by
//! descending serial". Keyboard focus is the most recently focused *shown*
//! window on the focused output — so closing or hiding a window falls back
//! to the previous one with no bookkeeping. Floating windows stack above
//! tiled ones in focus order; fullscreen windows above both.
//!
//! # Mutations
//!
//! Methods mutate in place and return `bool` (whether anything applied).
//! After any change the compositor calls [`State::arrange`] and
//! [`State::focused`] and diffs against what it last applied.

use std::ops::{BitAnd, BitOr, BitXor};

use crate::floating::{Position, clamp_visible, place};
use crate::geom::{Dir, Orient, Point, PxRect, Rect, snap};
use crate::layout::{Frame, Layout, LayoutParams, cells};
use crate::rules::{Rule, Subject, WindowKind, resolve};
use crate::tree::{ContainerKind, Header, Tree, TreeParams};
use crate::{OutputId, WindowId};

/// How much of a floating window stays on its output, logical px.
const MIN_VISIBLE: f64 = 32.0;
/// z base for fullscreen windows (floating windows use `1 + serial`).
const FULLSCREEN_Z: u64 = 1 << 62;

/// A set of tags (bit `i` = tag `i`, up to 32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct Tags(pub u32);

impl Tags {
    /// The empty set.
    pub const NONE: Tags = Tags(0);

    /// Just tag `i` (empty if `i >= 32`).
    pub fn single(i: u8) -> Tags {
        Tags(1u32.checked_shl(u32::from(i)).unwrap_or(0))
    }

    /// Tags `0..n`.
    pub fn first_n(n: u8) -> Tags {
        Tags(if n >= 32 { u32::MAX } else { (1u32 << n) - 1 })
    }

    /// True if tag `i` is in the set.
    pub fn contains(self, i: u8) -> bool {
        !(self & Tags::single(i)).is_empty()
    }

    /// True if the sets share a tag.
    pub fn intersects(self, o: Tags) -> bool {
        !(self & o).is_empty()
    }

    /// True if no tag is set.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Lowest tag in the set.
    pub fn first(self) -> Option<u8> {
        (!self.is_empty()).then(|| self.0.trailing_zeros() as u8)
    }

    /// Number of tags in the set.
    pub fn count(self) -> u32 {
        self.0.count_ones()
    }

    /// Tag indices in ascending order.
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

/// How a tag lays out its tiled windows.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LayoutMode {
    /// An automatic layout over the tiling order.
    Auto(Layout),
    /// A manual [`Tree`] kept in sync with the tag's tiled windows.
    Tree,
}

impl Default for LayoutMode {
    fn default() -> Self {
        LayoutMode::Auto(Layout::default())
    }
}

/// Per-output, per-tag configuration and tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagState {
    /// Display name (e.g. "web"); `None` shows the 1-based index.
    pub name: Option<String>,
    /// Layout mode.
    pub mode: LayoutMode,
    /// Parameters for automatic layouts (gaps also apply to the tree).
    pub params: LayoutParams,
    tree: Tree,
}

impl TagState {
    /// The manual tree (populated only in [`LayoutMode::Tree`]).
    pub fn tree(&self) -> &Tree {
        &self.tree
    }
}

/// A monitor.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// Compositor id.
    pub id: OutputId,
    /// Connector name (`DP-1`), matched by rules.
    pub name: String,
    /// Full logical rectangle in the global space (fullscreen target).
    pub geometry: Rect,
    /// Usable logical rectangle (geometry minus exclusive zones).
    pub area: Rect,
    /// Output scale (1, 1.25, 2, …).
    pub scale: f64,
    /// Outputs with the same group id switch tags together.
    pub group: Option<u32>,
    visible: Tags,
    previous: Tags,
    primary: u8,
    tags: Vec<TagState>,
}

impl Output {
    /// Currently visible tags.
    pub fn visible(&self) -> Tags {
        self.visible
    }

    /// The tag whose layout is in effect.
    pub fn primary(&self) -> u8 {
        self.primary
    }

    /// Per-tag state, indexed by tag.
    pub fn tags(&self) -> &[TagState] {
        &self.tags
    }

    /// State of the primary tag (`None` only for an output without tags).
    fn primary_tag(&self) -> Option<&TagState> {
        self.tags.get(usize::from(self.primary))
    }
}

/// Facts the compositor knows when a window maps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowProps {
    /// app_id / class.
    pub app_id: String,
    /// Title.
    pub title: String,
    /// Window type.
    pub kind: WindowKind,
    /// Parent window (transient-for).
    pub parent: Option<WindowId>,
    /// Preferred floating size, logical px.
    pub size: Option<(f64, f64)>,
    /// Pointer position, for [`Position::UnderPointer`].
    pub pointer: Option<Point>,
}

/// A managed window.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// Compositor id.
    pub id: WindowId,
    /// Output it lives on (`None` only while no output exists).
    pub output: Option<OutputId>,
    /// Tag membership on that output.
    pub tags: Tags,
    /// Floating (not tiled).
    pub floating: bool,
    /// Floating rectangle, global logical coordinates.
    pub float_rect: Option<Rect>,
    /// Covers its whole output.
    pub fullscreen: bool,
    /// Demands attention; cleared on focus.
    pub urgent: bool,
    /// Shown on every tag of its output.
    pub sticky: bool,
    /// Never focused automatically.
    pub no_focus: bool,
    /// Scratchpad name, if it is one (scratchpads float and ignore tags).
    pub scratchpad: Option<String>,
    /// app_id / class.
    pub app_id: String,
    /// Title.
    pub title: String,
    /// Window type.
    pub kind: WindowKind,
    /// Parent window.
    pub parent: Option<WindowId>,
    scratch_shown: bool,
    focus_serial: u64,
    stack_serial: u64,
}

impl Window {
    fn tiled(&self) -> bool {
        !self.floating && self.scratchpad.is_none()
    }

    /// True if this is a scratchpad that is currently shown.
    pub fn scratchpad_shown(&self) -> bool {
        self.scratch_shown
    }
}

/// Where one window goes this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// The window.
    pub id: WindowId,
    /// Its output.
    pub output: Option<OutputId>,
    /// Logical rectangle, global coordinates.
    pub rect: Rect,
    /// Physical rectangle relative to the output's top-left.
    pub rect_px: PxRect,
    /// Map/render it; false for hidden tags, inactive tabs, monocle/deck
    /// background windows and hidden scratchpads.
    pub visible: bool,
    /// Floating (or scratchpad).
    pub floating: bool,
    /// Fullscreen.
    pub fullscreen: bool,
    /// Stacking key: higher is above. Tiled 0, floating 1+, fullscreen top.
    pub z: u64,
}

/// The whole window-manager state. See the module docs.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    windows: Vec<Window>,
    outputs: Vec<Output>,
    focused_output: Option<OutputId>,
    marks: Vec<(String, WindowId)>,
    tag_count: u8,
    serial: u64,
    /// Tab/stack header height for tree layouts, logical px.
    pub header_height: f64,
}

impl Default for State {
    fn default() -> Self {
        Self::new(9)
    }
}

impl State {
    /// Empty state with `tag_count` tags per output (clamped to 1..=32).
    pub fn new(tag_count: u8) -> Self {
        Self {
            windows: Vec::new(),
            outputs: Vec::new(),
            focused_output: None,
            marks: Vec::new(),
            tag_count: tag_count.clamp(1, 32),
            serial: 0,
            header_height: TreeParams::default().header_height,
        }
    }

    // ---- queries -------------------------------------------------------

    /// Windows in tiling order.
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// One window.
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// All outputs.
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    /// One output.
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs.iter().find(|o| o.id == id)
    }

    /// The output with keyboard focus.
    pub fn focused_output(&self) -> Option<OutputId> {
        self.focused_output
    }

    /// Number of tags per output.
    pub fn tag_count(&self) -> u8 {
        self.tag_count
    }

    /// The window with keyboard focus: the most recently focused shown
    /// window on the focused output.
    pub fn focused(&self) -> Option<WindowId> {
        let o = self.focused_output?;
        self.windows
            .iter()
            .filter(|w| w.output == Some(o) && w.focus_serial > 0 && self.shown(w))
            .max_by_key(|w| w.focus_serial)
            .map(|w| w.id)
    }

    /// Focus history of an output, most recent first (shown or not).
    pub fn focus_history(&self, output: OutputId) -> Vec<WindowId> {
        let mut v: Vec<&Window> = self
            .windows
            .iter()
            .filter(|w| w.output == Some(output) && w.focus_serial > 0)
            .collect();
        v.sort_by_key(|w| std::cmp::Reverse(w.focus_serial));
        v.into_iter().map(|w| w.id).collect()
    }

    /// True if the window is currently shown on its output.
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

    // ---- arrange -------------------------------------------------------

    /// One placement per window (in tiling order): the complete geometry
    /// the compositor applies. Pure; O(n) per output (O(n log n) with
    /// tree layouts).
    pub fn arrange(&self) -> Vec<Placement> {
        let mut out: Vec<Placement> = self.windows.iter().map(|w| self.base(w)).collect();
        let mut index: Option<Vec<(WindowId, usize)>> = None;
        for o in &self.outputs {
            self.tile(o, &mut out, &mut index);
        }
        out
    }

    /// Tab/stack headers of outputs whose primary tag is a tree.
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

    /// Placement of floating, fullscreen and hidden windows; tiled shown
    /// windows are filled in by `tile`.
    fn base(&self, w: &Window) -> Placement {
        let mut p = Placement {
            id: w.id,
            output: w.output,
            rect: Rect::default(),
            rect_px: PxRect::default(),
            visible: false,
            floating: !w.tiled(),
            fullscreen: w.fullscreen,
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
        } else if !w.tiled() {
            let r = w.float_rect.unwrap_or_else(|| default_float(o.area, None));
            p.rect = clamp_visible(r, o.area, MIN_VISIBLE);
            p.rect_px = to_px(p.rect);
            p.visible = true;
            p.z = 1 + w.stack_serial;
        }
        p
    }

    fn tile(&self, o: &Output, out: &mut [Placement], index: &mut Option<Vec<(WindowId, usize)>>) {
        let Some(tag) = o.primary_tag() else { return };
        let local = o.area.offset(-o.geometry.x, -o.geometry.y);
        let (gx, gy) = (o.geometry.x, o.geometry.y);
        let tiled = |w: &Window| w.output == Some(o.id) && w.tiled() && shown_on(w, o);
        let apply = |p: &mut Placement, r: Rect, px: PxRect, visible: bool| {
            if !p.fullscreen {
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
                // The one shown window of an overlapping group: most recently focused.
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
                    apply(
                        slot,
                        frame.logical(c, 0),
                        frame.px(c, 0, o.scale),
                        visible,
                    );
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

    // ---- outputs -------------------------------------------------------

    /// Add (or update) an output. Windows without an output adopt it.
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
        for w in self.windows.iter_mut().filter(|w| w.output.is_none()) {
            w.output = Some(id);
        }
        self.focused_output.get_or_insert(id);
        self.sync_trees();
    }

    /// Update geometry, usable area and scale. Returns false if unknown.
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

    /// Remove an output; its windows move to the first remaining output,
    /// keeping their tags.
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

    /// Put an output in a synchronized group (or none).
    pub fn set_group(&mut self, id: OutputId, group: Option<u32>) -> bool {
        let Some(o) = self.output_mut(id) else {
            return false;
        };
        o.group = group;
        true
    }

    /// Move keyboard focus to an output.
    pub fn focus_output(&mut self, id: OutputId) -> bool {
        let ok = self.oi(id).is_some();
        if ok {
            self.focused_output = Some(id);
        }
        ok
    }

    // ---- tags ----------------------------------------------------------

    /// Show exactly `tags` on `output` (and on every output in its group).
    pub fn view(&mut self, output: OutputId, tags: Tags) -> bool {
        self.set_visible(output, |_| tags)
    }

    /// Toggle `tags` in the visible set (never leaving it empty).
    pub fn toggle_view(&mut self, output: OutputId, tags: Tags) -> bool {
        self.set_visible(output, |v| v ^ tags)
    }

    /// Go back to the previously visible tags.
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
            // The newly selected tag becomes primary; otherwise keep it if still shown.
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

    /// Name a tag.
    pub fn set_tag_name(&mut self, output: OutputId, tag: u8, name: Option<String>) -> bool {
        self.tag_mut(output, tag).map(|t| t.name = name).is_some()
    }

    /// Set a tag's layout mode.
    pub fn set_layout(&mut self, output: OutputId, tag: u8, mode: LayoutMode) -> bool {
        let ok = self.tag_mut(output, tag).map(|t| t.mode = mode).is_some();
        self.sync_trees();
        ok
    }

    /// Replace a tag's layout parameters.
    pub fn set_params(&mut self, output: OutputId, tag: u8, params: LayoutParams) -> bool {
        self.tag_mut(output, tag)
            .map(|t| t.params = params)
            .is_some()
    }

    /// Add `delta` masters on the output's primary tag (floored at 0).
    pub fn inc_master(&mut self, output: OutputId, delta: i32) -> bool {
        self.primary_mut(output)
            .map(|t| {
                let mc = i64::from(t.params.master_count) + i64::from(delta);
                t.params.master_count = mc.clamp(0, i64::from(u32::MAX)) as u32;
            })
            .is_some()
    }

    /// Shorthand for `inc_master(output, -1)`.
    pub fn dec_master(&mut self, output: OutputId) -> bool {
        self.inc_master(output, -1)
    }

    /// Set the master ratio of the output's primary tag (clamped 0.05..=0.95).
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

    // ---- windows -------------------------------------------------------

    /// Manage a new window: apply `rules` (all matches, in order, later
    /// wins — prepend [`crate::default_rules`] for the built-ins), choose
    /// output and tags, place it if floating and focus it unless `no_focus`.
    /// New tiled windows go to the end of the tiling order.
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
                kind: props.kind,
                transient: props.parent.is_some(),
            },
        );
        let output = act
            .output
            .as_deref()
            .and_then(|n| self.outputs.iter().find(|o| o.name == n).map(|o| o.id))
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
                // Transients centre on their parent when it is shown.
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
        self.serial += 1;
        self.windows.push(Window {
            id,
            output,
            tags,
            floating,
            float_rect,
            fullscreen: act.fullscreen.unwrap_or(false),
            urgent: false,
            sticky: false,
            no_focus: act.no_focus.unwrap_or(false),
            scratchpad: scratch,
            app_id: props.app_id,
            title: props.title,
            kind: props.kind,
            parent: props.parent,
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

    /// Forget a window. Focus falls back to the output's previous window.
    pub fn remove_window(&mut self, id: WindowId) -> bool {
        let Some(i) = self.wi(id) else { return false };
        self.windows.remove(i);
        self.marks.retain(|m| m.1 != id);
        self.sync_trees();
        true
    }

    /// Set a window's tags (ignored if the result would be empty).
    pub fn tag_window(&mut self, id: WindowId, tags: Tags) -> bool {
        self.retag(id, |_| tags)
    }

    /// Toggle tags on a window (never leaving it with none).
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

    /// Send a window to another output, onto that output's primary tag. A
    /// floating rect keeps its offset from the area origin.
    pub fn move_to_output(&mut self, id: WindowId, output: OutputId) -> bool {
        let (Some(from), Some(to)) = (self.window(id), self.output(output)) else {
            return false;
        };
        let (to_area, to_tag) = (to.area, to.primary);
        let from_area = from.output.and_then(|o| self.output(o)).map(|o| o.area);
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        if let (Some(r), Some(fa)) = (w.float_rect.as_mut(), from_area) {
            *r = r.offset(to_area.x - fa.x, to_area.y - fa.y);
        }
        w.output = Some(output);
        w.tags = Tags::single(to_tag);
        self.sync_trees();
        true
    }

    /// Float or tile a window. A window floated for the first time keeps
    /// its current tiled rectangle.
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

    /// Toggle floating.
    pub fn toggle_floating(&mut self, id: WindowId) -> bool {
        let Some(f) = self.window(id).map(|w| w.floating) else {
            return false;
        };
        self.set_floating(id, !f)
    }

    /// Set a floating window's rectangle (interactive move/resize).
    pub fn move_floating(&mut self, id: WindowId, rect: Rect) -> bool {
        self.with(id, |w| w.float_rect = Some(rect))
    }

    /// Toggle fullscreen.
    pub fn toggle_fullscreen(&mut self, id: WindowId) -> bool {
        self.with(id, |w| w.fullscreen = !w.fullscreen)
    }

    /// Set fullscreen.
    pub fn set_fullscreen(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.fullscreen = on)
    }

    /// Set urgency (focus clears it).
    pub fn set_urgent(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.urgent = on)
    }

    /// Make a window visible on every tag of its output.
    pub fn set_sticky(&mut self, id: WindowId, on: bool) -> bool {
        self.with(id, |w| w.sticky = on)
    }

    /// Update the title.
    pub fn set_title(&mut self, id: WindowId, title: &str) -> bool {
        self.with(id, |w| w.title = title.to_owned())
    }

    fn with(&mut self, id: WindowId, f: impl FnOnce(&mut Window)) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        f(w);
        true
    }

    /// dwm `zoom`: swap the focused tiled window with the master; if it is
    /// the master, swap with the next tiled window.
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

    // ---- scratchpads and marks ----------------------------------------

    /// Make a window a named scratchpad (hidden, floating) or clear it.
    pub fn set_scratchpad(&mut self, id: WindowId, name: Option<String>) -> bool {
        let ok = self.with(id, |w| {
            w.scratch_shown = false;
            w.scratchpad = name;
        });
        self.sync_trees();
        ok
    }

    /// Show the named scratchpad on the focused output and focus it, or
    /// hide it if it is already shown there. Returns false if no window has
    /// that scratchpad name (the compositor may then spawn it).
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

    /// Name a window (a name marks one window; re-marking moves it).
    pub fn mark(&mut self, id: WindowId, name: &str) -> bool {
        if self.wi(id).is_none() {
            return false;
        }
        self.marks.retain(|m| m.0 != name);
        self.marks.push((name.to_owned(), id));
        true
    }

    /// Focus the marked window (viewing its tag if needed).
    pub fn focus_mark(&mut self, name: &str) -> bool {
        match self.marks.iter().find(|m| m.0 == name) {
            Some(&(_, id)) => self.focus(id),
            None => false,
        }
    }

    // ---- focus ---------------------------------------------------------

    /// Focus a window, viewing its lowest tag (or showing its scratchpad)
    /// if it is hidden.
    pub fn focus(&mut self, id: WindowId) -> bool {
        let Some(i) = self.wi(id) else { return false };
        let Some(w) = self.windows.get(i) else {
            return false;
        };
        let Some(o) = w.output else { return false };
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

    /// Focus the next (`forward`) or previous window on the focused output
    /// in tiling order (tiled first, then floating), wrapping.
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

    /// Focus the nearest shown window in `dir` (any output): candidates
    /// whose centre lies beyond the focused window's edge, preferring
    /// perpendicular overlap, then edge distance, then recency.
    pub fn focus_dir(&mut self, dir: Dir) -> bool {
        match self.neighbour(dir, false) {
            Some(id) => self.focus(id),
            None => false,
        }
    }

    /// Move the focused tiled window in `dir`: in a tree, via
    /// [`Tree::move_dir`]; in an automatic layout, swap places in the tiling
    /// order with the geometric neighbour on the same output.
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

    /// Resize the focused window: in a tree, grow along `orient` by `delta`
    /// (fraction of the container); in an automatic layout, add `delta` to
    /// the master ratio.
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

    /// Tree mode: split the focused window's cell along `orient`.
    pub fn tree_split(&mut self, orient: Orient) -> bool {
        self.focused_tree().map(|t| t.split(orient)).is_some()
    }

    /// Tree mode: set the focused window's container kind.
    pub fn tree_set_kind(&mut self, kind: ContainerKind) -> bool {
        self.focused_tree().map(|t| t.set_kind(kind)).is_some()
    }

    /// The primary tree of the focused window's output, focused on it.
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

    /// Keep every tree-mode tag's tree equal to its tiled windows.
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
    if w.scratchpad.is_some() {
        w.scratch_shown
    } else {
        w.sticky || w.tags.intersects(o.visible)
    }
}

/// Distance between two 1-D spans (0 when they overlap).
fn span_gap(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    (a0.max(b0) - a1.min(b1)).max(0.0)
}

/// A centred floating rect of `size` (default 60% of the area).
fn default_float(area: Rect, size: Option<(f64, f64)>) -> Rect {
    let size = size.unwrap_or((area.w * 0.6, area.h * 0.6));
    place(Position::Center, size, area, &[], None)
}
