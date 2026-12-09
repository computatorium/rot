//! Displays: one group per output with enabled, mode, scale, position and
//! transform, edited as a draft; Apply tests then applies it through
//! rot-wm's output management and asks for confirmation (reverting by
//! itself), Save writes the running configuration into `wm.toml`.

use toml::{Table, Value};

use crate::backends::outputs::{Head, HeadCfg, Mode, Transform};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use crate::store::{self, Env, Layers, Target};

pub const ID: &str = "displays";

/// Seconds the confirmation dialog waits before the old settings return.
pub const KEEP_SECONDS: u64 = 15;

pub const SCALE_PRESETS: [f64; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];
pub const SCALE_MIN: f64 = 0.25;
pub const SCALE_MAX: f64 = 8.0;
const POS_LIMIT: f64 = 32_768.0;

/// The outputs as the compositor reports them and the edits on top.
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

    /// The compositor reported new state: the draft follows it unless the
    /// user is in the middle of editing (`keep_draft`), in which case only
    /// heads that appeared or went are reconciled.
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

    /// Apply one edit to the draft. Nothing outside the draft changes.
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

    /// The whole draft is a configuration rot-wm can run.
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

/// Scale as rot-wm accepts it.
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

/// Index of the preset equal to `s`, if any.
pub fn preset_of(s: f64) -> Option<usize> {
    SCALE_PRESETS.iter().position(|p| (p - s).abs() < 1e-6)
}

/// Mode indices in display order: larger first, then faster.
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

// -- apply and revert -----------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    /// A test and apply are in flight; `previous` is what to return to.
    Applying {
        token: u64,
        previous: Vec<HeadCfg>,
    },
    /// Applied; waiting for the user.
    Confirming {
        token: u64,
        previous: Vec<HeadCfg>,
    },
    Reverting {
        token: u64,
    },
}

/// What the UI does after an apply result.
#[derive(Debug, PartialEq)]
pub enum Applied {
    /// Show "Keep these settings?" and start the countdown.
    AskToKeep {
        token: u64,
    },
    Failed(String),
    Reverted,
    Stale,
}

/// The apply, confirm and automatic revert sequence. No clock inside:
/// the UI starts a timer when told to ask and calls [`Reverter::expired`]
/// when it fires.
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

    /// Begin applying; `previous` is the running configuration.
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
            (Phase::Reverting { token: t }, _) if *t == token => {
                self.phase = Phase::Idle;
                Applied::Reverted
            }
            _ => Applied::Stale,
        }
    }

    /// The user kept the settings. False when they were already reverted.
    pub fn keep(&mut self, token: u64) -> bool {
        match self.phase {
            Phase::Confirming { token: t, .. } if t == token => {
                self.phase = Phase::Idle;
                true
            }
            _ => false,
        }
    }

    /// The timer ran out or the user declined: what to apply to go back,
    /// with its token. `None` when nothing is waiting for confirmation.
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

// -- wm.toml ----------------------------------------------------------------

fn output_entry(c: &HeadCfg) -> Table {
    let mut t = Table::new();
    t.insert("name".into(), Value::String(c.name.clone()));
    if let Some(m) = c.mode {
        t.insert("mode".into(), Value::String(m.config_string()));
    }
    t.insert("scale".into(), Value::Float(c.scale));
    t.insert(
        "position".into(),
        Value::Array(vec![Value::Integer(c.x.into()), Value::Integer(c.y.into())]),
    );
    t.insert("transform".into(), Value::String(c.transform.name().into()));
    t
}

/// The `[[output]]` list after saving `cfgs`: existing entries keep their
/// other keys (vrr) and order, outputs not listed there are appended, and
/// disabled outputs are not written (wm.toml has no way to say so).
pub fn merge_outputs(existing: &[Value], cfgs: &[HeadCfg]) -> Vec<Value> {
    let mut out: Vec<Value> = existing.to_vec();
    for c in cfgs.iter().filter(|c| c.enabled) {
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

/// Write the running configuration into the user's `wm.toml`, validated.
/// Returns whether the file changed.
pub fn save(env: &Env, running: &[HeadCfg]) -> Result<bool, String> {
    let layers = Layers::load(env, Target::Wm)?;
    let existing = match layers.effective("output") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    let merged = merge_outputs(&existing, running);
    store::write(env, Target::Wm, "output", &Value::Array(merged))
}

// -- the page -----------------------------------------------------------------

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
        ],
        groups,
    }
}

fn groups(st: &DisplayState, busy: bool) -> Vec<Group> {
    let mut groups = Vec::new();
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
                    min: SCALE_MIN,
                    max: SCALE_MAX,
                    step: 0.05,
                    decimals: 2,
                    value: d.scale,
                    suffix: "\u{d7}",
                    op: Op::OutScale {
                        head: name.clone(),
                        value: d.scale,
                    },
                },
            ),
            Item::new(
                id(&name, "x"),
                "Position X",
                Kind::Level {
                    min: -POS_LIMIT,
                    max: POS_LIMIT,
                    step: 1.0,
                    decimals: 0,
                    value: f64::from(d.x),
                    suffix: " px",
                    op: Op::OutX {
                        head: name.clone(),
                        value: f64::from(d.x),
                    },
                },
            )
            .describe("Logical pixels from the left edge of the layout.")
            .keywords(["arrange", "layout"]),
            Item::new(
                id(&name, "y"),
                "Position Y",
                Kind::Level {
                    min: -POS_LIMIT,
                    max: POS_LIMIT,
                    step: 1.0,
                    decimals: 0,
                    value: f64::from(d.y),
                    suffix: " px",
                    op: Op::OutY {
                        head: name.clone(),
                        value: f64::from(d.y),
                    },
                },
            )
            .keywords(["arrange", "layout"]),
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

