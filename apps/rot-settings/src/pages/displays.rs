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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testenv::Tmp;

    pub fn mode(w: i32, h: i32, hz: i32, pref: bool) -> Mode {
        Mode {
            w,
            h,
            mhz: hz * 1000,
            preferred: pref,
        }
    }

    pub fn head(name: &str) -> Head {
        Head {
            name: name.into(),
            make: "Dell".into(),
            model: "U2720Q".into(),
            description: "Dell U2720Q".into(),
            enabled: true,
            modes: vec![
                mode(1920, 1080, 60, false),
                mode(3840, 2160, 60, true),
                mode(3840, 2160, 30, false),
            ],
            current: Some(1),
            scale: 1.0,
            x: 0,
            y: 0,
            transform: Transform::Normal,
        }
    }

    fn state() -> DisplayState {
        DisplayState::new(vec![head("DP-1"), head("HDMI-A-1")])
    }

    #[test]
    fn draft_starts_equal_to_the_running_state() {
        let s = state();
        assert!(!s.dirty());
        assert_eq!(s.draft[0].mode, Some(mode(3840, 2160, 60, true)));
    }

    #[test]
    fn edits_change_only_the_draft_and_discard_restores() {
        let mut s = state();
        s.edit(&Op::OutMode {
            head: "DP-1".into(),
            index: 0,
        })
        .unwrap();
        s.edit(&Op::OutScalePreset {
            head: "DP-1".into(),
            index: 3,
        })
        .unwrap();
        s.edit(&Op::OutX {
            head: "HDMI-A-1".into(),
            value: 3840.0,
        })
        .unwrap();
        s.edit(&Op::OutTransform {
            head: "HDMI-A-1".into(),
            index: 1,
        })
        .unwrap();
        assert!(s.dirty());
        assert_eq!(s.draft[0].scale, 1.75);
        assert_eq!(s.draft[0].mode.unwrap().w, 1920);
        assert_eq!(s.draft[1].x, 3840);
        assert_eq!(s.draft[1].transform, Transform::R90);
        assert_eq!(
            s.heads[0].current,
            Some(1),
            "the running state is untouched"
        );
        s.discard();
        assert!(!s.dirty());
    }

    #[test]
    fn scale_position_and_mode_are_validated() {
        let mut s = state();
        let scale = |v| Op::OutScale {
            head: "DP-1".into(),
            value: v,
        };
        assert!(s.edit(&scale(0.0)).is_err());
        assert!(s.edit(&scale(8.5)).is_err());
        assert!(s.edit(&scale(f64::NAN)).is_err());
        assert!(s.edit(&scale(1.3)).is_ok());
        assert_eq!(s.draft[0].scale, 1.3);
        assert!(
            s.edit(&Op::OutX {
                head: "DP-1".into(),
                value: 1e9
            })
            .is_err()
        );
        assert!(
            s.edit(&Op::OutMode {
                head: "DP-1".into(),
                index: 9
            })
            .is_err()
        );
        assert!(
            s.edit(&Op::OutEnabled {
                head: "DP-9".into(),
                on: false
            })
            .is_err(),
            "unknown head"
        );
        assert_eq!(check_scale(1.25), Ok(1.25));
        assert_eq!(preset_of(1.25), Some(1));
        assert_eq!(preset_of(1.3), None);
    }

    #[test]
    fn at_least_one_display_stays_enabled() {
        let mut s = state();
        for h in ["DP-1", "HDMI-A-1"] {
            s.edit(&Op::OutEnabled {
                head: h.into(),
                on: false,
            })
            .unwrap();
        }
        assert!(s.validate().unwrap_err().contains("At least one"));
        s.edit(&Op::OutEnabled {
            head: "DP-1".into(),
            on: true,
        })
        .unwrap();
        assert!(s.validate().is_ok());
    }

    #[test]
    fn modes_sort_large_and_fast_first() {
        let m = &head("X").modes;
        assert_eq!(mode_order(m), [1, 2, 0]);
    }

    #[test]
    fn keeping_settings_ends_the_sequence() {
        let mut r = Reverter::default();
        let prev = state().current();
        let t = r.start(prev).unwrap();
        assert!(r.busy());
        assert!(r.start(vec![]).is_none(), "one apply at a time");
        assert_eq!(r.applied(t, Ok(())), Applied::AskToKeep { token: t });
        assert!(r.keep(t));
        assert!(!r.busy());
        assert!(r.expired(t).is_none(), "a late timer does nothing");
        assert!(!r.keep(t));
    }

    #[test]
    fn unconfirmed_settings_revert_to_the_previous_ones() {
        let mut r = Reverter::default();
        let prev = state().current();
        let t = r.start(prev.clone()).unwrap();
        r.applied(t, Ok(()));
        let (rt, back) = r.expired(t).unwrap();
        assert_eq!(back, prev);
        assert!(r.busy(), "still reverting");
        assert!(!r.keep(t), "too late to keep");
        assert_eq!(r.applied(rt, Ok(())), Applied::Reverted);
        assert!(!r.busy());
    }

    #[test]
    fn a_failed_apply_returns_to_idle_with_the_reason() {
        let mut r = Reverter::default();
        let t = r.start(vec![]).unwrap();
        assert_eq!(
            r.applied(t, Err("refused".into())),
            Applied::Failed("refused".into())
        );
        assert!(!r.busy());
        assert_eq!(r.applied(t, Ok(())), Applied::Stale);
        assert!(r.start(vec![]).is_some());
    }

    #[test]
    fn a_timer_of_an_older_apply_is_ignored() {
        let mut r = Reverter::default();
        let t1 = r.start(vec![]).unwrap();
        r.applied(t1, Ok(()));
        assert!(r.keep(t1));
        let t2 = r.start(vec![]).unwrap();
        r.applied(t2, Ok(()));
        assert!(r.expired(t1).is_none());
        assert!(r.expired(t2).is_some());
    }

    #[test]
    fn saving_merges_into_existing_entries_and_round_trips_through_wm_toml() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let file = Target::Wm.user_path(&env);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        rot_sys::fsutil::atomic_write(&file, "schema = 1\n[[output]]\nname = \"DP-1\"\nvrr = \"on\"\nscale = 2.0\n\n[[output]]\nname = \"OLD-1\"\nscale = 1.5\n".as_bytes(), 0o644)
        .unwrap();
        let mut s = state();
        s.edit(&Op::OutScalePreset {
            head: "DP-1".into(),
            index: 1,
        })
        .unwrap();
        s.edit(&Op::OutX {
            head: "HDMI-A-1".into(),
            value: 3840.0,
        })
        .unwrap();
        s.edit(&Op::OutTransform {
            head: "HDMI-A-1".into(),
            index: 3,
        })
        .unwrap();
        // The draft became the running state.
        let running = s.draft.clone();
        assert!(save(&env, &running).unwrap());
        let text = rot_sys::fsutil::read_capped(&file, 1 << 20).unwrap();
        let doc: Table = toml::from_str(&text).unwrap();
        let outs = doc["output"].as_array().unwrap();
        assert_eq!(outs.len(), 3, "{text}");
        let dp1 = &outs[0];
        assert_eq!(dp1["name"].as_str(), Some("DP-1"));
        assert_eq!(dp1["vrr"].as_str(), Some("on"), "other keys survive");
        assert_eq!(dp1["scale"].as_float(), Some(1.25));
        assert_eq!(dp1["mode"].as_str(), Some("3840x2160@60"));
        assert_eq!(
            outs[1]["name"].as_str(),
            Some("OLD-1"),
            "unrelated entry kept"
        );
        let hdmi = &outs[2];
        assert_eq!(hdmi["transform"].as_str(), Some("270"));
        assert_eq!(
            hdmi["position"].as_array().unwrap()[0].as_integer(),
            Some(3840)
        );
        // Saving again changes nothing.
        assert!(!save(&env, &running).unwrap());
        // rot-wm accepts the file.
        let layers = Layers::load(&env, Target::Wm).unwrap();
        assert!(layers.effective("output").is_some());
    }

    #[test]
    fn disabled_outputs_are_not_written() {
        let mut s = state();
        s.draft[1].enabled = false;
        let out = merge_outputs(&[], &s.draft);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn page_has_a_group_per_output_and_an_apply_group() {
        let mut s = state();
        let p = page(&Feed::Up(s.clone()), false);
        assert_eq!(p.groups.len(), 3);
        let apply = &p.groups[2].items[0];
        assert!(
            matches!(&apply.kind, Kind::Do { enabled: false, .. }),
            "nothing to apply"
        );
        s.edit(&Op::OutScalePreset {
            head: "DP-1".into(),
            index: 2,
        })
        .unwrap();
        let p = page(&Feed::Up(s), false);
        assert!(matches!(
            &p.groups[2].items[0].kind,
            Kind::Do { enabled: true, .. }
        ));
        let scale = p.groups[0]
            .items
            .iter()
            .find(|i| i.id == "displays.DP-1.scale")
            .unwrap();
        assert!(matches!(
            &scale.kind,
            Kind::Pick {
                selected: Some(2),
                ..
            }
        ));
        let down = page(&Feed::Down("no compositor".into()), false);
        assert_eq!(down.groups.len(), 1);
    }
}
