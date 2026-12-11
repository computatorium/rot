use std::collections::HashSet;

use rot_layout::{
    LayoutMode, OutputId, Pattern, Position, PxRect, Rect, Rule, RuleActions, RuleMatch, State,
    Tags, WindowId, WindowProps, default_rules,
};

use crate::config::Validated;

const NOTE_APP: &str = "org.rot.Sticky";
const NOTE_TAG: &str = "note-";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub id: WindowId,
    pub output: OutputId,

    pub outer: PxRect,

    pub content: PxRect,

    pub border: i32,
    pub z: u64,
    pub floating: bool,
    pub fullscreen: bool,
    pub focused: bool,
    pub maximized: bool,
    pub opacity: f32,
}

pub struct Wm {
    pub state: State,
    rules: Vec<Rule>,
    user_rules: Vec<Rule>,
    note: f64,
    border_width: f64,
    tag_names: Vec<String>,
    tag_layouts: Vec<LayoutMode>,
    output_layouts: Vec<(String, LayoutMode)>,
    params: rot_layout::LayoutParams,
    next_window: u64,
    next_output: u32,
}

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

fn note_rule(side: f64) -> Rule {
    Rule {
        matches: RuleMatch {
            app_id: Some(Pattern::Exact(NOTE_APP.into())),
            tag: Some(Pattern::Prefix(NOTE_TAG.into())),
            ..RuleMatch::default()
        },
        actions: RuleActions {
            floating: Some(true),
            no_border: Some(true),
            sticky: Some(true),
            remember: Some(true),
            skip_switcher: Some(true),
            position: Some(Position::Cascade),
            size: Some((side, side)),
            ..RuleActions::default()
        },
    }
}

impl Wm {
    pub fn new(cfg: &Validated, note: f64) -> Wm {
        let mut wm = Wm {
            state: State::new(cfg.tag_count()),
            rules: Vec::new(),
            user_rules: Vec::new(),
            note,
            border_width: 0.0,
            tag_names: Vec::new(),
            tag_layouts: Vec::new(),
            output_layouts: Vec::new(),
            params: cfg.params(),
            next_window: 1,
            next_output: 1,
        };
        wm.state.set_places(crate::places::load());
        wm.set_config(cfg, true);
        wm
    }

    fn rebuild_rules(&mut self) {
        let mut rules = default_rules();
        rules.push(note_rule(self.note));
        rules.extend(self.user_rules.iter().cloned());
        self.rules = rules;
    }

    pub fn set_note(&mut self, side: f64) {
        if side != self.note {
            self.note = side;
            self.rebuild_rules();
        }
    }

    pub fn set_config(&mut self, cfg: &Validated, initial: bool) {
        self.user_rules = cfg.rules.clone();
        self.rebuild_rules();
        self.border_width = cfg.raw.general.border_width;
        let old_layouts = std::mem::replace(&mut self.tag_layouts, cfg.tag_layouts.clone());
        let old_output_layouts = std::mem::replace(
            &mut self.output_layouts,
            cfg.outputs
                .iter()
                .filter_map(|(o, _)| Some((o.name.clone(), o.layout?.0)))
                .collect(),
        );
        let old_params = std::mem::replace(&mut self.params, cfg.params());
        self.tag_names = cfg.raw.general.tags.clone();
        self.state.set_tag_count(cfg.tag_count());
        let outputs: Vec<OutputId> = self.state.outputs().iter().map(|o| o.id).collect();
        for o in outputs {
            for t in 0..self.state.tag_count() {
                let name = self.state.output(o).map(|x| x.name.clone());
                let pinned = |l: &[(String, LayoutMode)]| {
                    name.as_ref()
                        .and_then(|n| l.iter().find(|(k, _)| k == n))
                        .map(|(_, m)| *m)
                };
                let layout_changed = initial
                    || old_layouts.get(usize::from(t)) != self.tag_layouts.get(usize::from(t))
                    || pinned(&old_output_layouts) != pinned(&self.output_layouts);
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
    }

    fn configure_tag(&mut self, o: OutputId, t: u8, layout: bool, params: bool) {
        let i = usize::from(t);
        let name = self.tag_names.get(i).cloned();
        self.state.set_tag_name(o, t, name);
        let pinned = self
            .state
            .output(o)
            .and_then(|x| self.output_layouts.iter().find(|(n, _)| *n == x.name))
            .map(|(_, m)| *m);
        if layout && let Some(mode) = pinned.or(self.tag_layouts.get(i).copied()) {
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

    pub fn add_output(&mut self, name: &str, geometry: Rect, area: Rect, scale: f64) -> OutputId {
        let id = OutputId(self.next_output);
        self.next_output += 1;
        self.state.add_output(id, name, geometry, area, scale);
        for t in 0..self.state.tag_count() {
            self.configure_tag(id, t, true, true);
        }
        id
    }

    pub fn next_window_id(&mut self) -> WindowId {
        let id = WindowId(self.next_window);
        self.next_window += 1;
        id
    }

    pub fn map(&mut self, id: WindowId, props: WindowProps) -> bool {
        self.state.add_window(id, props, &self.rules)
    }

    pub fn current_output(&self) -> Option<OutputId> {
        self.state
            .focused_output()
            .or_else(|| self.state.outputs().first().map(|o| o.id))
    }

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
                let win = self.state.window(p.id)?;
                let border = if p.fullscreen || win.no_border {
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
                    maximized: p.maximized,
                    opacity: win.opacity,
                })
            })
            .collect();
        out.sort_by_key(|f| f.z);
        out
    }

    pub fn tag_list(tags: Tags) -> Vec<u8> {
        tags.iter().map(|t| t + 1).collect()
    }
}
