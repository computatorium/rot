//! The glue between the compositor and `rot-layout`.
//!
//! [`Wm`] owns the [`rot_layout::State`] plus what the configuration adds
//! to it (rules, tag names and layouts, border width) and turns
//! [`State::arrange`] into [`Frame`]s: physical rectangles for the border
//! and the client content of every visible window. It knows nothing about
//! Wayland, so the map → state → arrange path is unit-tested without a
//! display. The compositor only ever: allocates an id, calls a `State`
//! method, then applies `frames()`.

use std::collections::HashSet;

use rot_layout::{
    LayoutMode, OutputId, PxRect, Rect, Rule, State, Tags, WindowId, WindowProps, default_rules,
};

use crate::config::Validated;

/// Geometry of one visible window this frame, physical px relative to its
/// output's top-left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub id: WindowId,
    pub output: OutputId,
    /// Cell including the border.
    pub outer: PxRect,
    /// Client area (outer inset by `border`).
    pub content: PxRect,
    /// Border width in physical px (0 for fullscreen).
    pub border: i32,
    pub z: u64,
    pub floating: bool,
    pub fullscreen: bool,
    pub focused: bool,
}

pub struct Wm {
    pub state: State,
    rules: Vec<Rule>,
    border_width: f64,
    tag_names: Vec<String>,
    tag_layouts: Vec<LayoutMode>,
    params: rot_layout::LayoutParams,
    next_window: u64,
    next_output: u32,
}

/// The windows a user can see: every frame (bottom-most first) except those
/// under a fullscreen window on the same output; none while `dark` (session
/// locked or outputs powered off). Everything else is suspended
/// (xdg_toplevel `suspended`): hidden tags and inactive tabs have no frame
/// at all, so the caller suspends whatever is not in this set.
pub fn visible_windows(frames: &[Frame], dark: bool) -> HashSet<WindowId> {
    let mut seen = HashSet::with_capacity(frames.len());
    if dark {
        return seen;
    }
    for (i, f) in frames.iter().enumerate() {
        let covered = frames
            .get(i + 1..)
            .unwrap_or_default()
            .iter()
            .any(|g| g.fullscreen && g.output == f.output);
        if !covered {
            seen.insert(f.id);
        }
    }
    seen
}

/// Border width in whole physical pixels: never 0 unless configured 0.
pub fn border_px(logical: f64, scale: f64) -> i32 {
    if logical <= 0.0 {
        0
    } else {
        rot_base::px(logical, scale).max(1)
    }
}

fn inset(r: PxRect, b: i32) -> PxRect {
    PxRect::new(r.x + b, r.y + b, (r.w - 2 * b).max(1), (r.h - 2 * b).max(1))
}

impl Wm {
    pub fn new(cfg: &Validated) -> Wm {
        let mut wm = Wm {
            state: State::new(cfg.tag_count()),
            rules: Vec::new(),
            border_width: 0.0,
            tag_names: Vec::new(),
            tag_layouts: Vec::new(),
            params: cfg.params(),
            next_window: 1,
            next_output: 1,
        };
        wm.set_config(cfg, true);
        wm
    }

    /// Apply a (re)loaded configuration. Tag names, gaps and border always
    /// follow the config; a tag's layout and master parameters are reset
    /// only where the configured value changed, so runtime adjustments
    /// survive an unrelated reload. Returns a note if something needs a
    /// restart (the tag count is fixed per session).
    pub fn set_config(&mut self, cfg: &Validated, initial: bool) -> Option<String> {
        let mut rules = default_rules();
        rules.extend(cfg.raw.rule.iter().cloned());
        self.rules = rules;
        self.border_width = cfg.raw.general.border_width;
        let old_layouts = std::mem::replace(&mut self.tag_layouts, cfg.tag_layouts.clone());
        let old_params = std::mem::replace(&mut self.params, cfg.params());
        self.tag_names = cfg.raw.general.tags.clone();
        let outputs: Vec<OutputId> = self.state.outputs().iter().map(|o| o.id).collect();
        for o in outputs {
            for t in 0..self.state.tag_count() {
                let layout_changed = initial
                    || old_layouts.get(usize::from(t)) != self.tag_layouts.get(usize::from(t));
                self.configure_tag(
                    o,
                    t,
                    layout_changed,
                    initial
                        || (old_params.master_count, old_params.master_ratio)
                            != (self.params.master_count, self.params.master_ratio),
                );
            }
        }
        (usize::from(self.state.tag_count()) != cfg.raw.general.tags.len()).then(|| {
            format!(
                "general.tags: {} tags configured, {} in use; the tag count changes on the next start",
                cfg.raw.general.tags.len(),
                self.state.tag_count()
            )
        })
    }

    fn configure_tag(&mut self, o: OutputId, t: u8, layout: bool, params: bool) {
        let i = usize::from(t);
        let name = self.tag_names.get(i).cloned();
        self.state.set_tag_name(o, t, name);
        if layout && let Some(&mode) = self.tag_layouts.get(i) {
            self.state.set_layout(o, t, mode);
        }
        let Some(cur) = self
            .state
            .output(o)
            .and_then(|out| out.tags().get(i))
            .map(|ts| ts.params)
        else {
            return;
        };
        let p = if params {
            self.params
        } else {
            // Gaps always follow the config; master settings stay as adjusted.
            rot_layout::LayoutParams {
                gaps_inner: self.params.gaps_inner,
                gaps_outer: self.params.gaps_outer,
                smart_gaps: self.params.smart_gaps,
                ..cur
            }
        };
        self.state.set_params(o, t, p);
    }

    pub fn border_width(&self) -> f64 {
        self.border_width
    }

    /// Register an output and configure its tags.
    pub fn add_output(&mut self, name: &str, geometry: Rect, area: Rect, scale: f64) -> OutputId {
        let id = OutputId(self.next_output);
        self.next_output += 1;
        self.state.add_output(id, name, geometry, area, scale);
        for t in 0..self.state.tag_count() {
            self.configure_tag(id, t, true, true);
        }
        id
    }

    /// A fresh window id (never reused).
    pub fn next_window_id(&mut self) -> WindowId {
        let id = WindowId(self.next_window);
        self.next_window += 1;
        id
    }

    /// Manage a window with the configured rules.
    pub fn map(&mut self, id: WindowId, props: WindowProps) -> bool {
        self.state.add_window(id, props, &self.rules)
    }

    /// The output an action without an explicit target applies to.
    pub fn current_output(&self) -> Option<OutputId> {
        self.state
            .focused_output()
            .or_else(|| self.state.outputs().first().map(|o| o.id))
    }

    /// Every visible window's frame, bottom-most first.
    pub fn frames(&self) -> Vec<Frame> {
        let focused = self.state.focused();
        let mut out: Vec<Frame> = self
            .state
            .arrange()
            .into_iter()
            .filter(|p| p.visible)
            .filter_map(|p| {
                let output = p.output?;
                let scale = self.state.output(output)?.scale;
                let border = if p.fullscreen {
                    0
                } else {
                    border_px(self.border_width, scale)
                };
                Some(Frame {
                    id: p.id,
                    output,
                    outer: p.rect_px,
                    content: inset(p.rect_px, border),
                    border,
                    z: p.z,
                    floating: p.floating,
                    fullscreen: p.fullscreen,
                    focused: focused == Some(p.id),
                })
            })
            .collect();
        out.sort_by_key(|f| f.z);
        out
    }

    /// Visible tags of an output as a 1-based list (for IPC).
    pub fn tag_list(tags: Tags) -> Vec<u8> {
        tags.iter().map(|t| t + 1).collect()
    }
}

