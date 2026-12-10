use toml::{Table, Value};

use crate::arrange::Tile;
use crate::backends::outputs::{Head, HeadCfg, Mode, Transform};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use crate::store::{self, Env, Layers, Target};
use rot_base::round_step;
use rot_ui::prefs::controls::NumberSpec;

pub const ID: &str = "displays";

pub const KEEP_SECONDS: u64 = 15;

pub const SCALE_PRESETS: [f64; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];
pub const SCALE_MIN: f64 = 0.25;
pub const SCALE_MAX: f64 = 8.0;
const SCALE_STEP: f64 = 0.05;
const DEFAULT_SCALE: f64 = 1.0;
const POS_LIMIT: f64 = 32_768.0;

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayState {
    pub heads: Vec<Head>,
    pub draft: Vec<HeadCfg>,
}

impl DisplayState {
    pub fn new(heads: Vec<Head>) -> DisplayState {
        let draft = heads.iter().map(HeadCfg::of).collect();
        DisplayState { heads, draft }
    }

    pub fn update(&mut self, heads: Vec<Head>, keep_draft: bool) {
        if !keep_draft || !self.dirty() {
            *self = DisplayState::new(heads);
            return;
        }
        let mut draft: Vec<HeadCfg> = heads
            .iter()
            .map(|h| {
                self.draft
                    .iter()
                    .find(|d| d.name == h.name)
                    .cloned()
                    .unwrap_or_else(|| HeadCfg::of(h))
            })
            .collect();
        std::mem::swap(&mut self.draft, &mut draft);
        self.heads = heads;
    }

    pub fn current(&self) -> Vec<HeadCfg> {
        self.heads.iter().map(HeadCfg::of).collect()
    }

    pub fn dirty(&self) -> bool {
        self.draft != self.current()
    }

    pub fn discard(&mut self) {
        self.draft = self.current();
    }

    fn draft_mut(&mut self, head: &str) -> Result<&mut HeadCfg, String> {
        self.draft
            .iter_mut()
            .find(|d| d.name == head)
            .ok_or_else(|| format!("{head} is no longer connected"))
    }

    pub fn edit(&mut self, op: &Op) -> Result<(), String> {
        match op {
            Op::OutEnabled { head, on } => self.draft_mut(head)?.enabled = *on,
            Op::OutMode { head, index } => {
                let mode = *self
                    .heads
                    .iter()
                    .find(|h| &h.name == head)
                    .and_then(|h| h.modes.get(*index))
                    .ok_or("that mode is not offered")?;
                self.draft_mut(head)?.mode = Some(mode);
            }
            Op::OutScalePreset { head, index } => {
                let s = *SCALE_PRESETS.get(*index).ok_or("that is not a preset")?;
                self.draft_mut(head)?.scale = s;
            }
            Op::OutScale { head, value } => {
                self.draft_mut(head)?.scale = check_scale(*value)?;
            }
            Op::OutX { head, value } => self.draft_mut(head)?.x = check_position(*value)?,
            Op::OutY { head, value } => self.draft_mut(head)?.y = check_position(*value)?,
            Op::OutPlace { head, x, y } => {
                let (x, y) = (
                    check_position(f64::from(*x))?,
                    check_position(f64::from(*y))?,
                );
                let d = self.draft_mut(head)?;
                d.x = x;
                d.y = y;
            }
            Op::OutTransform { head, index } => {
                let t = *Transform::ROTATIONS
                    .get(*index)
                    .ok_or("that is not a rotation")?;
                self.draft_mut(head)?.transform = t;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.draft.iter().any(|d| d.enabled) {
            return Err("At least one display must stay enabled.".into());
        }
        for d in &self.draft {
            check_scale(d.scale).map_err(|e| format!("{}: {e}", d.name))?;
            if d.enabled && d.mode.is_none() {
                return Err(format!("{}: no mode selected", d.name));
            }
        }
        Ok(())
    }
}

pub fn check_scale(s: f64) -> Result<f64, String> {
    if s.is_finite() && (SCALE_MIN..=SCALE_MAX).contains(&s) {
        Ok(s)
    } else {
        Err(format!("scale must be {SCALE_MIN} to {SCALE_MAX}"))
    }
}

pub fn check_position(v: f64) -> Result<i32, String> {
    if v.is_finite() && v.abs() <= POS_LIMIT {
        Ok(rot_base::round_step(v, 1.0) as i32)
    } else {
        Err(format!("position must be within \u{b1}{POS_LIMIT}"))
    }
}

pub fn preset_of(s: f64) -> Option<usize> {
    SCALE_PRESETS.iter().position(|p| (p - s).abs() < 1e-6)
}

pub fn mode_order(modes: &[Mode]) -> Vec<usize> {
    let mut ix: Vec<(usize, &Mode)> = modes.iter().enumerate().collect();
    ix.sort_by_key(|(_, m)| {
        (
            std::cmp::Reverse(i64::from(m.w) * i64::from(m.h)),
            std::cmp::Reverse(m.mhz),
        )
    });
    ix.into_iter().map(|(i, _)| i).collect()
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,

    Applying { token: u64, previous: Vec<HeadCfg> },

    Confirming { token: u64, previous: Vec<HeadCfg> },
    Reverting { token: u64 },
}

#[derive(Debug, PartialEq)]
pub enum Applied {
    AskToKeep { token: u64 },
    Failed(String),
    Reverted,
    Stale,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reverter {
    phase: Phase,
    next: u64,
}

impl Default for Reverter {
    fn default() -> Reverter {
        Reverter {
            phase: Phase::Idle,
            next: 1,
        }
    }
}

impl Reverter {
    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn start(&mut self, previous: Vec<HeadCfg>) -> Option<u64> {
        if self.busy() {
            return None;
        }
        let token = self.next;
        self.next += 1;
        self.phase = Phase::Applying { token, previous };
        Some(token)
    }

    pub fn applied(&mut self, token: u64, result: Result<(), String>) -> Applied {
        match (&self.phase, result) {
            (Phase::Applying { token: t, previous }, Ok(())) if *t == token => {
                self.phase = Phase::Confirming {
                    token,
                    previous: previous.clone(),
                };
                Applied::AskToKeep { token }
            }
            (Phase::Applying { token: t, .. }, Err(e)) if *t == token => {
                self.phase = Phase::Idle;
                Applied::Failed(e)
            }
            (Phase::Reverting { token: t }, Ok(())) if *t == token => {
                self.phase = Phase::Idle;
                Applied::Reverted
            }
            (Phase::Reverting { token: t }, Err(e)) if *t == token => {
                self.phase = Phase::Idle;
                Applied::Failed(format!("the previous settings could not be restored: {e}"))
            }
            _ => Applied::Stale,
        }
    }

    pub fn keep(&mut self, token: u64) -> bool {
        match self.phase {
            Phase::Confirming { token: t, .. } if t == token => {
                self.phase = Phase::Idle;
                true
            }
            _ => false,
        }
    }

    pub fn expired(&mut self, token: u64) -> Option<(u64, Vec<HeadCfg>)> {
        let Phase::Confirming { token: t, previous } = &self.phase else {
            return None;
        };
        if *t != token {
            return None;
        }
        let previous = previous.clone();
        let rt = self.next;
        self.next += 1;
        self.phase = Phase::Reverting { token: rt };
        Some((rt, previous))
    }
}

fn output_entry(c: &HeadCfg) -> Table {
    let mut t = Table::new();
    t.insert("name".into(), Value::String(c.name.clone()));
    t.insert(
        "enable".into(),
        Value::String(if c.enabled { "yes" } else { "no" }.into()),
    );
    if !c.enabled {
        return t;
    }
    if let Some(m) = c.mode {
        t.insert("mode".into(), Value::String(m.config_string()));
    }
    t.insert("scale".into(), Value::Float(c.scale));
    t.insert("position".into(), Value::String(format!("{},{}", c.x, c.y)));
    t.insert("transform".into(), Value::String(c.transform.name().into()));
    t
}

pub fn merge_outputs(existing: &[Value], cfgs: &[HeadCfg]) -> Vec<Value> {
    let mut out: Vec<Value> = existing.to_vec();
    for c in cfgs {
        let fresh = output_entry(c);
        let slot = out
            .iter_mut()
            .find(|v| v.get("name").and_then(Value::as_str) == Some(c.name.as_str()));
        match slot {
            Some(Value::Table(t)) => {
                for (k, v) in fresh {
                    t.insert(k, v);
                }
            }
            _ => out.push(Value::Table(fresh)),
        }
    }
    out
}

pub fn save(env: &Env, running: &[HeadCfg]) -> Result<store::Saved, String> {
    let layers = Layers::load(env, Target::WM)?;
    let existing = match layers.effective("output") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    let merged = merge_outputs(&existing, running);
    store::write(env, Target::WM, "output", &Value::Array(merged))
}

fn id(head: &str, what: &str) -> String {
    format!("displays.{head}.{what}")
}

fn head_title(h: &Head) -> String {
    let maker = format!("{} {}", h.make, h.model).trim().to_string();
    if maker.is_empty() {
        h.name.clone()
    } else {
        format!("{} \u{2014} {maker}", h.name)
    }
}

pub fn page(feed: &Feed<DisplayState>, busy: bool) -> Page {
    let groups = match feed {
        Feed::Loading => vec![Group::new(
            "Displays",
            vec![Item::new(
                "displays.status",
                "Displays",
                Kind::Value("Asking the compositor\u{2026}".into()),
            )],
        )],
        Feed::Down(e) => vec![Group::new(
            "Displays",
            vec![Item::new(
                "displays.status",
                "Displays",
                Kind::Value(e.clone()),
            )],
        )],
        Feed::Up(st) => groups(st, busy),
    };
    let mut groups = groups;
    if let Some(wm) = crate::schemas::find("wm") {
        groups.push(Group::new(
            "Night light",
            crate::schemas::group_items(wm, "night_light"),
        ));
    }
    Page {
        id: ID,
        title: "Displays",
        keywords: &[
            "monitor",
            "screen",
            "resolution",
            "refresh",
            "scale",
            "hidpi",
            "warm",
            "blue light",
            "colour temperature",
            "sunset",
            "eye strain",
            "night light",
        ],
        groups,
    }
}

fn tiles(st: &DisplayState) -> Vec<Tile> {
    st.draft
        .iter()
        .filter(|d| d.enabled)
        .filter_map(|d| {
            let m = d.mode?;
            let (w, h) = match d.transform {
                Transform::R90 | Transform::R270 | Transform::Flipped90 | Transform::Flipped270 => {
                    (m.h, m.w)
                }
                _ => (m.w, m.h),
            };
            let logical = |v: i32| (round_step(f64::from(v) / d.scale, 1.0) as i32).max(1);
            Some(Tile {
                name: d.name.clone(),
                x: d.x,
                y: d.y,
                w: logical(w),
                h: logical(h),
            })
        })
        .collect()
}

fn groups(st: &DisplayState, busy: bool) -> Vec<Group> {
    let mut groups = Vec::new();
    let tiles = tiles(st);
    if tiles.len() > 1 {
        groups.push(Group::new(
            "Arrangement",
            vec![
                Item::new("displays.arrange", "Arrangement", Kind::Arrange(tiles))
                    .describe("Drag a display to place it. It snaps to the edges of the others.")
                    .keywords(["arrange", "layout", "position", "monitors", "drag"]),
            ],
        ));
    }
    for (h, d) in st.heads.iter().zip(&st.draft) {
        let name = h.name.clone();
        let order = mode_order(&h.modes);
        let labels: Vec<String> = order
            .iter()
            .filter_map(|&i| h.modes.get(i))
            .map(|m| {
                if m.preferred {
                    format!("{} (preferred)", m.label())
                } else {
                    m.label()
                }
            })
            .collect();
        let selected = d
            .mode
            .and_then(|m| order.iter().position(|&i| h.modes.get(i) == Some(&m)));
        let mut scale_labels: Vec<String> = SCALE_PRESETS
            .iter()
            .map(|s| format!("{}\u{d7}", s))
            .collect();
        scale_labels.push("Custom".into());
        let preset = preset_of(d.scale).unwrap_or(SCALE_PRESETS.len());
        let kw = ["monitor", "screen"];
        let items = vec![
            Item::new(
                id(&name, "info"),
                "Display",
                Kind::Value(if h.description.is_empty() {
                    head_title(h)
                } else {
                    h.description.clone()
                }),
            )
            .keywords(kw),
            Item::new(
                id(&name, "enabled"),
                "Enabled",
                Kind::Flip {
                    on: d.enabled,
                    op: Op::OutEnabled {
                        head: name.clone(),
                        on: d.enabled,
                    },
                },
            )
            .describe("rot-wm keeps at least one display on and may refuse to turn one off.")
            .fallback(
                Op::OutEnabled {
                    head: name.clone(),
                    on: true,
                },
                "on",
                !d.enabled,
            )
            .keywords(kw),
            Item::new(
                id(&name, "mode"),
                "Resolution and refresh rate",
                Kind::Pick {
                    options: labels,
                    selected,
                    radio: false,
                    ops: order
                        .iter()
                        .map(|&i| Op::OutMode {
                            head: name.clone(),
                            index: i,
                        })
                        .collect(),
                },
            )
            .keywords(["resolution", "refresh", "hz", "mode"]),
            Item::new(
                id(&name, "scale"),
                "Scale",
                Kind::Pick {
                    options: scale_labels,
                    selected: Some(preset),
                    radio: false,
                    ops: (0..=SCALE_PRESETS.len())
                        .map(|i| Op::OutScalePreset {
                            head: name.clone(),
                            index: i,
                        })
                        .collect(),
                },
            )
            .keywords(["hidpi", "zoom", "size"]),
            Item::new(
                id(&name, "scale-custom"),
                "Custom scale",
                Kind::Level {
                    spec: NumberSpec::level(SCALE_MIN, SCALE_MAX, SCALE_STEP, 2, "\u{d7}", true),
                    value: d.scale,
                    op: Op::OutScale {
                        head: name.clone(),
                        value: d.scale,
                    },
                },
            )
            .keywords(["resolution", "scaling", "zoom", "hidpi"])
            .fallback(
                Op::OutScale {
                    head: name.clone(),
                    value: DEFAULT_SCALE,
                },
                "1.00\u{d7}",
                (d.scale - DEFAULT_SCALE).abs() > f64::EPSILON,
            ),
            Item::new(
                id(&name, "x"),
                "Position X",
                Kind::Level {
                    spec: NumberSpec::level(-POS_LIMIT, POS_LIMIT, 1.0, 0, " px", false),
                    value: f64::from(d.x),
                    op: Op::OutX {
                        head: name.clone(),
                        value: f64::from(d.x),
                    },
                },
            )
            .describe("Logical pixels from the left edge of the layout.")
            .keywords(["arrange", "layout"])
            .advanced(true),
            Item::new(
                id(&name, "y"),
                "Position Y",
                Kind::Level {
                    spec: NumberSpec::level(-POS_LIMIT, POS_LIMIT, 1.0, 0, " px", false),
                    value: f64::from(d.y),
                    op: Op::OutY {
                        head: name.clone(),
                        value: f64::from(d.y),
                    },
                },
            )
            .keywords(["arrange", "layout"])
            .advanced(true),
            Item::new(
                id(&name, "transform"),
                "Rotation",
                Kind::Pick {
                    options: Transform::ROTATIONS
                        .iter()
                        .map(|t| t.label().to_string())
                        .collect(),
                    selected: Transform::ROTATIONS.iter().position(|t| *t == d.transform),
                    radio: false,
                    ops: (0..Transform::ROTATIONS.len())
                        .map(|i| Op::OutTransform {
                            head: name.clone(),
                            index: i,
                        })
                        .collect(),
                },
            )
            .keywords(["orientation", "portrait", "flip", "transform"]),
        ];
        groups.push(Group::new(head_title(h), items));
    }
    let dirty = st.dirty();
    groups.push(Group::new(
        "Apply",
        vec![
            Item::new(
                "displays.apply",
                "Apply changes",
                Kind::Do {
                    button: if busy { "Applying\u{2026}".into() } else { "Apply".into() },
                    op: Op::OutApply,
                    extra: Some(("Discard".into(), Op::OutReset)),
                    enabled: dirty && !busy,
                },
            )
            .describe(format!(
                "The compositor tests the change first. You then have {KEEP_SECONDS} seconds to keep it; otherwise the old settings return."
            )),
            Item::new(
                "displays.save",
                "Save to wm.toml",
                Kind::Do {
                    button: "Save".into(),
                    op: Op::OutSave,
                    extra: None,
                    enabled: !dirty && !busy,
                },
            )
            .describe("Make the running layout permanent: written as [[output]] entries of ~/.config/rot/wm.toml."),
        ],
    ));
    groups
}
