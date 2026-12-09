//! Keyboard and shortcuts: the `[input.keyboard]` keys of `wm.toml`, and
//! the compositor's key bindings (read-only here, edited in the file).

use toml::Value;

use crate::model::{Action, Control, Group, Item, Kind, Page, Setting};
use crate::store::{Env, Layers, Target};

pub const ID: &str = "keyboard";

fn setting(key: &'static str, control: Control) -> Kind {
    Kind::Setting(Setting {
        target: Target::Wm,
        key,
        control,
    })
}

/// xkb names: letters, digits and `_ , : + ( ) . -` (`us,de`, `grp:alt_shift_toggle`).
fn xkb_chars(s: &str) -> Result<String, String> {
    let t = s.trim();
    if t.len() > 120 {
        return Err("too long (at most 120 characters)".into());
    }
    if let Some(c) = t
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || "_,:+().-".contains(*c)))
    {
        return Err(format!(
            "{c:?} is not allowed in xkb names (letters, digits and _ , : + ( ) . - only)"
        ));
    }
    Ok(t.to_string())
}

pub fn parse_layout(s: &str) -> Result<Value, String> {
    let t = xkb_chars(s)?;
    if t.is_empty() {
        return Err("a layout is needed, for example us or us,de".into());
    }
    Ok(Value::String(t))
}

pub fn parse_variant(s: &str) -> Result<Value, String> {
    xkb_chars(s).map(Value::String)
}

pub fn parse_options(s: &str) -> Result<Value, String> {
    xkb_chars(s).map(Value::String)
}

/// The effective `[bindings]` (defaults, machine, user; `none` removes one)
/// as (chord, action) rows.
pub fn bindings(layers: &Layers) -> Vec<(String, String)> {
    let merged = layers.merged();
    let Some(t) = merged.get("bindings").and_then(Value::as_table) else {
        return Vec::new();
    };
    t.iter()
        .filter_map(|(k, v)| v.as_str().map(|a| (k.clone(), a.trim().to_string())))
        .filter(|(_, a)| a != "none")
        .collect()
}

pub fn page(env: &Env) -> Page {
    let rows = match Layers::load(env, Target::Wm) {
        Ok(l) => Ok(bindings(&l)),
        Err(e) => Err(e),
    };
    let shortcuts = match rows {
        Ok(rows) => {
            let mut kw: Vec<String> = ["keys", "hotkeys", "bindings", "super"]
                .map(String::from)
                .into();
            kw.extend(rows.iter().flat_map(|(k, a)| [k.clone(), a.clone()]));
            Item::new(
                "keyboard.bindings",
                "Compositor shortcuts",
                Kind::Rows {
                    rows,
                    filter: true,
                    empty: "No shortcuts match.".into(),
                },
            )
            .describe("Super belongs to the compositor. The list shows the effective [bindings].")
            .keywords(kw)
        }
        Err(e) => Item::new("keyboard.bindings", "Compositor shortcuts", Kind::Value(e)),
    };
    Page {
        id: ID,
        title: "Keyboard & shortcuts",
        keywords: &["keys", "input", "typing"],
        groups: vec![
            Group::new(
                "Layout",
                vec![
                    Item::new(
                        "keyboard.layout",
                        "Layout",
                        setting(
                            "input.keyboard.layout",
                            Control::Text {
                                parse: parse_layout,
                            },
                        ),
                    )
                    .describe("xkb layout names, comma separated (us, de, us,ru). Enter applies.")
                    .keywords(["language", "xkb", "qwerty", "azerty", "dvorak"]),
                    Item::new(
                        "keyboard.variant",
                        "Variant",
                        setting(
                            "input.keyboard.variant",
                            Control::Text {
                                parse: parse_variant,
                            },
                        ),
                    )
                    .describe("For example nodeadkeys or dvorak; empty for none.")
                    .keywords(["xkb", "dead keys"]),
                    Item::new(
                        "keyboard.options",
                        "Options",
                        setting(
                            "input.keyboard.options",
                            Control::Text {
                                parse: parse_options,
                            },
                        ),
                    )
                    .describe("xkb options, for example ctrl:nocaps or grp:alt_shift_toggle.")
                    .keywords(["xkb", "caps lock", "compose", "switch layout", "swap"]),
                ],
            ),
            Group::new(
                "Key repeat",
                vec![
                    Item::new(
                        "keyboard.repeat_rate",
                        "Repeat rate",
                        setting(
                            "input.keyboard.repeat_rate",
                            Control::Number {
                                min: 1.0,
                                max: 200.0,
                                step: 1.0,
                                integer: true,
                                suffix: " /s",
                            },
                        ),
                    )
                    .describe("Characters per second while a key is held.")
                    .keywords(["typematic", "speed"]),
                    Item::new(
                        "keyboard.repeat_delay",
                        "Repeat delay",
                        setting(
                            "input.keyboard.repeat_delay",
                            Control::Number {
                                min: 100.0,
                                max: 2000.0,
                                step: 50.0,
                                integer: true,
                                suffix: " ms",
                            },
                        ),
                    )
                    .describe("How long a key is held before it repeats.")
                    .keywords(["typematic", "wait"]),
                ],
            ),
            // ROT-GAP(settings-binding-editor): bindings are listed here and
            // edited in wm.toml; capturing a key combination needs rot-ui's
            // key-binding capture widget (ui-inputs).
            Group::new(
                "Shortcuts",
                vec![
                    Item::new(
                        "keyboard.edit",
                        "Edit shortcuts",
                        Kind::Action {
                            action: Action::EditWmToml,
                            button: "Edit in wm.toml".into(),
                        },
                    )
                    .describe(
                        "Opens ~/.config/rot/wm.toml. Add keys to [bindings]; \"none\" removes one. Reload with Super+Shift+c.",
                    )
                    .keywords(["bindings", "hotkeys", "keys", "wm.toml", "file"]),
                    shortcuts,
                ],
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{State, filter_rows};
    use crate::store::{self, testenv::Tmp};

    #[test]
    fn bindings_merge_user_over_defaults_and_none_removes() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let f = Target::Wm.user_path(&env);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(
            &f,
            "schema = 1\n[bindings]\n\"Super+Return\" = \"spawn alacritty\"\n\"Super+d\" = \"none\"\n\"Super+x\" = \"close\"\n",
        )
        .unwrap();
        let rows = bindings(&Layers::load(&env, Target::Wm).unwrap());
        let get = |k: &str| rows.iter().find(|(c, _)| c == k).map(|(_, a)| a.as_str());
        assert_eq!(get("Super+Return"), Some("spawn alacritty"));
        assert_eq!(get("Super+d"), None);
        assert_eq!(get("Super+x"), Some("close"));
        assert_eq!(get("Super+Shift+q"), Some("close"), "defaults remain");
        assert!(filter_rows(&rows, "alacritty").len() == 1);
    }

    #[test]
    fn the_page_lists_shortcuts_and_is_searchable_by_them() {
        let tmp = Tmp::new();
        let p = page(&tmp.env());
        let hits = crate::model::search(std::slice::from_ref(&p), "swap_master");
        assert_eq!(hits.len(), 1, "a binding's action finds the list");
        let hits = crate::model::search(std::slice::from_ref(&p), "wm.toml");
        assert!(!hits.is_empty());
    }

    #[test]
    fn xkb_validation() {
        assert_eq!(parse_layout("us,de"), Ok("us,de".into()));
        assert!(parse_layout("").is_err());
        assert!(parse_layout("us de").is_err());
        assert!(parse_layout("us\"").is_err());
        assert_eq!(parse_variant(""), Ok("".into()));
        assert_eq!(
            parse_options("ctrl:nocaps,grp:alt_shift_toggle"),
            Ok("ctrl:nocaps,grp:alt_shift_toggle".into())
        );
        assert!(parse_options("a;b").is_err());
    }

    #[test]
    fn keyboard_settings_roundtrip() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let p = page(&env);
        let find = |id: &str| -> Setting {
            p.groups
                .iter()
                .flat_map(|g| &g.items)
                .find(|i| i.id == id)
                .and_then(|i| match &i.kind {
                    Kind::Setting(s) => Some(s.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let rate = find("keyboard.repeat_rate");
        let layout = find("keyboard.layout");
        let l = Layers::load(&env, Target::Wm).unwrap();
        assert_eq!(
            rate.control.state(l.effective(rate.key).as_ref()),
            State::Number(25.0)
        );
        let v = rate.control.to_value(&State::Number(40.0)).unwrap();
        assert_eq!(store::write(&env, rate.target, rate.key, &v), Ok(true));
        let v = layout.control.to_value(&State::Text("de".into())).unwrap();
        assert_eq!(store::write(&env, layout.target, layout.key, &v), Ok(true));
        let l = Layers::load(&env, Target::Wm).unwrap();
        assert_eq!(
            l.effective("input.keyboard.repeat_rate"),
            Some(Value::Integer(40))
        );
        assert_eq!(l.effective("input.keyboard.layout"), Some("de".into()));
        assert!(rate.control.to_value(&State::Number(0.0)).is_err());
    }
}
