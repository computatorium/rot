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
        ((logical * scale).round() as i32).max(1)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Validated, from_layers};
    use rot_layout::WindowKind;

    fn wm(extra: &str) -> (Wm, OutputId) {
        let cfg = if extra.is_empty() {
            Validated::defaults()
        } else {
            from_layers(&[(None, extra)]).unwrap()
        };
        let mut wm = Wm::new(&cfg);
        let r = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let o = wm.add_output("TEST-1", r, r, 1.0);
        (wm, o)
    }

    fn open(wm: &mut Wm, app: &str) -> WindowId {
        let id = wm.next_window_id();
        assert!(wm.map(
            id,
            WindowProps {
                app_id: app.into(),
                ..Default::default()
            }
        ));
        id
    }

    #[test]
    fn single_window_fills_output_inside_its_border() {
        let (mut wm, o) = wm("");
        let a = open(&mut wm, "foot");
        let f = wm.frames();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, a);
        assert_eq!(f[0].output, o);
        // Smart gaps: no gaps with one window; border 2 inside the cell.
        assert_eq!(f[0].outer, PxRect::new(0, 0, 1000, 800));
        assert_eq!(f[0].content, PxRect::new(2, 2, 996, 796));
        assert!(f[0].focused);
    }

    #[test]
    fn master_stack_splits_without_overlap_and_focuses_newest() {
        let (mut wm, _) = wm("");
        let a = open(&mut wm, "a");
        let b = open(&mut wm, "b");
        let f = wm.frames();
        assert_eq!(f.len(), 2);
        let fa = f.iter().find(|x| x.id == a).unwrap();
        let fb = f.iter().find(|x| x.id == b).unwrap();
        // Master (first) on the left, stack on the right, 4px outer gap.
        assert_eq!(fa.outer.x, 4);
        assert!(fa.outer.right() <= fb.outer.x);
        assert_eq!(fb.outer.right(), 996);
        // Exactly the inner gap between them.
        assert_eq!(fb.outer.x - fa.outer.right(), 4);
        assert!(
            fa.outer.w > fb.outer.w,
            "master_ratio 0.55 favours the master"
        );
        assert!(fb.focused && !fa.focused);
        for x in &f {
            assert_eq!(x.content, inset(x.outer, 2));
        }
    }

    #[test]
    fn dialogs_float_above_tiles_and_tags_hide_windows() {
        let (mut wm, o) = wm("");
        let a = open(&mut wm, "a");
        let d = wm.next_window_id();
        wm.map(
            d,
            WindowProps {
                app_id: "a".into(),
                kind: WindowKind::Dialog,
                size: Some((400.0, 300.0)),
                ..Default::default()
            },
        );
        let f = wm.frames();
        assert_eq!(f.last().unwrap().id, d, "floating stacks on top");
        let fd = f.last().unwrap();
        assert!(fd.floating);
        assert_eq!(fd.outer, PxRect::new(300, 250, 400, 300), "centred");
        // The tiled window alone still fills the output (smart gaps).
        assert_eq!(f[0].id, a);
        assert_eq!(f[0].outer, PxRect::new(0, 0, 1000, 800));

        wm.state.view(o, Tags::single(1));
        assert!(wm.frames().is_empty());
        assert_eq!(wm.state.focused(), None);
        wm.state.view(o, Tags::single(0));
        assert_eq!(wm.frames().len(), 2);
    }

    fn suspended(wm: &Wm, dark: bool, ids: &[WindowId]) -> Vec<bool> {
        let vis = visible_windows(&wm.frames(), dark);
        ids.iter().map(|i| !vis.contains(i)).collect()
    }

    #[test]
    fn hidden_tags_and_darkness_suspend_windows() {
        let (mut wm, o) = wm("");
        let a = open(&mut wm, "a");
        let b = open(&mut wm, "b");
        assert_eq!(suspended(&wm, false, &[a, b]), [false, false]);
        // Dark outputs (DPMS) or a locked session: everything is suspended.
        assert_eq!(suspended(&wm, true, &[a, b]), [true, true]);
        // Tag switch: both windows are on tag 1, which is no longer shown.
        wm.state.view(o, Tags::single(1));
        assert_eq!(suspended(&wm, false, &[a, b]), [true, true]);
        let c = open(&mut wm, "c");
        assert_eq!(suspended(&wm, false, &[a, c]), [true, false]);
        wm.state.view(o, Tags::single(0));
        assert_eq!(suspended(&wm, false, &[a, b, c]), [false, false, true]);
    }

    #[test]
    fn fullscreen_occludes_what_is_below_it_on_its_output_only() {
        let (mut wm, o) = wm("");
        let r2 = Rect::new(1000.0, 0.0, 1000.0, 800.0);
        let o2 = wm.add_output("TEST-2", r2, r2, 1.0);
        wm.state.focus_output(o);
        let a = open(&mut wm, "a");
        let b = open(&mut wm, "b");
        wm.state.focus_output(o2);
        let other = open(&mut wm, "other");
        wm.state.focus_output(o);
        assert_eq!(suspended(&wm, false, &[a, b, other]), [false, false, false]);
        wm.state.focus(b);
        wm.state.set_fullscreen(b, true);
        // `a` is fully covered by fullscreen `b`; the other output is not.
        assert_eq!(suspended(&wm, false, &[a, b, other]), [true, false, false]);
        wm.state.set_fullscreen(b, false);
        assert_eq!(suspended(&wm, false, &[a, b, other]), [false, false, false]);
    }

    #[test]
    fn fullscreen_stacks_above_floating_windows_and_covers_them() {
        let (mut wm, _) = wm("");
        let a = open(&mut wm, "a");
        wm.state.set_fullscreen(a, true);
        let d = wm.next_window_id();
        wm.map(
            d,
            WindowProps {
                app_id: "d".into(),
                kind: WindowKind::Dialog,
                size: Some((400.0, 300.0)),
                ..Default::default()
            },
        );
        let frames = wm.frames();
        assert_eq!(frames.last().unwrap().id, a, "fullscreen stacks above");
        assert_eq!(suspended(&wm, false, &[a, d]), [false, true]);
        wm.state.set_fullscreen(a, false);
        assert_eq!(suspended(&wm, false, &[a, d]), [false, false]);
    }

    #[test]
    fn border_snaps_to_physical_pixels_and_fullscreen_has_none() {
        let (mut wm, o) = wm("");
        let r = Rect::new(0.0, 0.0, 1000.0, 800.0);
        wm.state.set_output_geometry(o, r, r, 1.5);
        let a = open(&mut wm, "a");
        let f = wm.frames()[0];
        assert_eq!(f.border, 3);
        assert_eq!(f.outer, PxRect::new(0, 0, 1500, 1200));
        assert_eq!(f.content, PxRect::new(3, 3, 1494, 1194));
        wm.state.set_fullscreen(a, true);
        let f = wm.frames()[0];
        assert!(f.fullscreen);
        assert_eq!(f.border, 0);
        assert_eq!(f.content, f.outer);
        assert_eq!(border_px(0.0, 2.0), 0);
        assert_eq!(border_px(0.2, 1.0), 1);
    }

    #[test]
    fn config_rules_and_tag_layouts_apply() {
        let (mut wm, o) = wm("[general]\ntag_layouts = { 1 = \"monocle\" }\n\
             [[rule]]\nmatch = { app_id = \"mpv\" }\nactions = { tags = 4 }\n");
        let a = open(&mut wm, "a");
        let b = open(&mut wm, "b");
        // Monocle: only the focused window is visible, full size.
        let f = wm.frames();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, b);
        assert_eq!(f[0].outer, PxRect::new(0, 0, 1000, 800));
        let m = open(&mut wm, "mpv");
        assert_eq!(wm.state.window(m).unwrap().tags, Tags::single(2));
        assert!(!wm.state.is_visible(m));
        wm.state.focus(a);
        assert_eq!(wm.frames()[0].id, a);
        assert_eq!(
            wm.state.output(o).unwrap().tags()[0].name.as_deref(),
            Some("1")
        );
    }

    #[test]
    fn reload_keeps_runtime_master_ratio_but_follows_gaps() {
        let cfg = Validated::defaults();
        let mut w = Wm::new(&cfg);
        let r = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let o = w.add_output("X", r, r, 1.0);
        w.state.set_ratio(o, 0.7);
        let cfg2 = from_layers(&[(None, "[general]\ngaps_inner = 10\n")]).unwrap();
        assert_eq!(w.set_config(&cfg2, false), None);
        let p = w.state.output(o).unwrap().tags()[0].params;
        assert_eq!(p.gaps_inner, 10.0);
        assert!((p.master_ratio - 0.7).abs() < 1e-9);
        let cfg3 = from_layers(&[(None, "[general]\ntags = [\"a\"]\n[bindings]\n\"Super+2\" = \"none\"\n\"Super+3\" = \"none\"\n\"Super+4\" = \"none\"\n\"Super+5\" = \"none\"\n\"Super+6\" = \"none\"\n\"Super+7\" = \"none\"\n\"Super+8\" = \"none\"\n\"Super+9\" = \"none\"\n\"Super+Shift+2\" = \"none\"\n\"Super+Shift+3\" = \"none\"\n\"Super+Shift+4\" = \"none\"\n\"Super+Shift+5\" = \"none\"\n\"Super+Shift+6\" = \"none\"\n\"Super+Shift+7\" = \"none\"\n\"Super+Shift+8\" = \"none\"\n\"Super+Shift+9\" = \"none\"\n\"Super+Ctrl+2\" = \"none\"\n\"Super+Ctrl+3\" = \"none\"\n\"Super+Ctrl+4\" = \"none\"\n\"Super+Ctrl+5\" = \"none\"\n\"Super+Ctrl+6\" = \"none\"\n\"Super+Ctrl+7\" = \"none\"\n\"Super+Ctrl+8\" = \"none\"\n\"Super+Ctrl+9\" = \"none\"\n")]).unwrap();
        assert!(w.set_config(&cfg3, false).unwrap().contains("next start"));
    }
}
