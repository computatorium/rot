//! Windows: the `[general]` keys of `wm.toml` that exist today. rot-wm
//! re-reads the file on the IPC `reload` action.
//!
//! There is no focus-follows-mouse key in `wm.toml`, so none is offered.

use crate::model::{Choice, Control, Group, Item, Kind, Page, Setting};
use crate::store::Target;

pub const ID: &str = "windows";

fn setting(key: &'static str, control: Control) -> Kind {
    Kind::Setting(Setting {
        target: Target::Wm,
        key,
        control,
    })
}

fn px(min: f64, max: f64) -> Control {
    Control::Number {
        min,
        max,
        step: 1.0,
        integer: true,
        suffix: " px",
    }
}

/// Layout names as rot-wm accepts them, with a label.
pub const LAYOUTS: [(&str, &str); 13] = [
    ("tile", "Tile (master left)"),
    ("tile_right", "Tile (master right)"),
    ("tile_top", "Tile (master top)"),
    ("tile_bottom", "Tile (master bottom)"),
    ("centered_master", "Centered master"),
    ("grid", "Grid"),
    ("columns", "Columns"),
    ("rows", "Rows"),
    ("monocle", "Monocle (one window)"),
    ("dwindle", "Dwindle"),
    ("spiral", "Spiral"),
    ("deck", "Deck"),
    ("tree", "Tree"),
];

pub fn page() -> Page {
    Page {
        id: ID,
        title: "Windows",
        keywords: &["compositor", "tiling", "rot-wm"],
        groups: vec![
            Group::new(
                "Gaps and borders",
                vec![
                    Item::new(
                        "windows.gaps_inner",
                        "Gap between windows",
                        setting("general.gaps_inner", px(0.0, 256.0)),
                    )
                    .keywords(["gaps", "spacing", "margin", "padding"]),
                    Item::new(
                        "windows.gaps_outer",
                        "Gap around the screen edge",
                        setting("general.gaps_outer", px(0.0, 256.0)),
                    )
                    .keywords(["gaps", "margin", "outer"]),
                    Item::new(
                        "windows.smart_gaps",
                        "No gaps for a single window",
                        setting("general.smart_gaps", Control::Switch),
                    )
                    .keywords(["gaps", "single", "maximised", "maximized"]),
                    Item::new(
                        "windows.border_width",
                        "Border width",
                        setting("general.border_width", px(0.0, 64.0)),
                    )
                    .describe("Snapped to whole device pixels.")
                    .keywords(["frame", "outline", "focus"]),
                ],
            ),
            Group::new(
                "Tiling",
                vec![
                    Item::new(
                        "windows.layout",
                        "Default layout",
                        setting(
                            "general.layout",
                            Control::Choice {
                                options: LAYOUTS.iter().map(|(v, l)| Choice::new(*v, *l)).collect(),
                                radio: false,
                            },
                        ),
                    )
                    .describe("Layout of every tag; tags can still switch layout with Super+Space.")
                    .keywords([
                        "tile",
                        "master",
                        "stack",
                        "tag",
                        "workspace",
                        "monocle",
                        "grid",
                    ]),
                ],
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::State;
    use crate::store::{self, Layers, testenv::Tmp};
    use toml::Value;

    fn find<'a>(p: &'a Page, id: &str) -> &'a Setting {
        p.groups
            .iter()
            .flat_map(|g| &g.items)
            .find(|i| i.id == id)
            .and_then(|i| match &i.kind {
                Kind::Setting(s) => Some(s),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn every_key_exists_in_the_shipped_wm_toml() {
        let l = Layers::load(&Tmp::new().env(), Target::Wm).unwrap();
        for g in &page().groups {
            for i in &g.items {
                if let Kind::Setting(s) = &i.kind {
                    assert!(l.effective(s.key).is_some(), "wm.toml has no {}", s.key);
                }
            }
        }
    }

    #[test]
    fn every_layout_is_a_shipped_layout_name() {
        let doc = crate::store::WM_DEFAULTS;
        for (v, _) in LAYOUTS {
            assert!(
                doc.contains(v),
                "{v} missing from the layout list in wm.toml"
            );
        }
    }

    #[test]
    fn toml_in_control_state_toml_out() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let f = Target::Wm.user_path(&env);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        rot_sys::fsutil::atomic_write(
            &f,
            "schema = 1\n[general]\ngaps_inner = 10\nlayout = \"grid\"\nsmart_gaps = false\n"
                .as_bytes(),
            0o644,
        )
        .unwrap();
        let p = page();
        let l = Layers::load(&env, Target::Wm).unwrap();
        let state = |id: &str| {
            let s = find(&p, id);
            s.control.state(l.effective(s.key).as_ref())
        };
        assert_eq!(state("windows.gaps_inner"), State::Number(10.0));
        assert_eq!(state("windows.gaps_outer"), State::Number(4.0));
        assert_eq!(state("windows.layout"), State::Choice(Some(5)));
        assert_eq!(state("windows.smart_gaps"), State::On(false));

        let set = |id: &str, st: State| {
            let s = find(&p, id);
            let v = s.control.to_value(&st).unwrap();
            store::write(&env, s.target, s.key, &v).unwrap()
        };
        assert!(set("windows.border_width", State::Number(4.0)));
        assert!(set("windows.layout", State::Choice(Some(0))));
        assert!(!set("windows.gaps_outer", State::Number(4.0)));
        let l = Layers::load(&env, Target::Wm).unwrap();
        assert_eq!(l.effective("general.border_width"), Some(Value::Integer(4)));
        assert_eq!(l.effective("general.layout"), Some("tile".into()));
        assert_eq!(l.effective("general.gaps_inner"), Some(Value::Integer(10)));
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let p = page();
        let b = find(&p, "windows.border_width");
        assert!(b.control.to_value(&State::Number(65.0)).is_err());
        assert!(b.control.to_value(&State::Number(-1.0)).is_err());
        let g = find(&p, "windows.gaps_inner");
        assert!(g.control.to_value(&State::Number(257.0)).is_err());
    }
}
