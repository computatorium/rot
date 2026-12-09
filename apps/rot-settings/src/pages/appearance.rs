//! Appearance: `~/.config/rot/rot.toml [appearance]`, validated by
//! rot-theme's `Overrides` and applied by `rot theme apply`; rot-ui
//! applications follow live through their theme watch.

use rot_theme::{AccentSetting, Palette, Schemes};
use toml::Value;

use super::Data;
use crate::model::{Choice, Control, Group, Item, Kind, Page, Setting};
use crate::store::{Env, Layers, Target};

pub const ID: &str = "appearance";

/// Accents offered besides "Palette default"; any `#rrggbb` can be typed.
const ACCENTS: [(&str, &str); 7] = [
    ("#e6a1b4", "Cherry blossom"),
    ("#5b8dd9", "Blue"),
    ("#3fa7a3", "Teal"),
    ("#6ab04c", "Green"),
    ("#e0a030", "Amber"),
    ("#d9534f", "Red"),
    ("#8e6bd1", "Violet"),
];

fn setting(key: &'static str, control: Control) -> Kind {
    Kind::Setting(Setting {
        target: Target::Rot,
        key,
        control,
    })
}

/// The built-in palette, the packaged ones and every imported scheme.
pub fn palette_choices(env: &Env) -> Vec<Choice> {
    let mut out = vec![Choice::new("rot", "Rot")];
    let themes = env.data_dir.join("themes");
    if let Ok(own) = Palette::load_dir(&themes.join("palettes")) {
        for p in own {
            if out.iter().all(|c| c.value != p.id) {
                out.push(Choice::new(p.id, p.name));
            }
        }
    }
    if let Ok(s) = Schemes::load(&themes.join("schemes.json")) {
        let mut imported: Vec<Choice> = Vec::new();
        for sc in s.list() {
            if out.iter().chain(&imported).all(|c| c.value != sc.id) {
                imported.push(Choice::new(sc.id.clone(), sc.name.clone()));
            }
        }
        imported.sort_by_key(|c| c.label.to_lowercase());
        out.extend(imported);
    }
    out
}

pub fn parse_font(s: &str) -> Result<Value, String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("a font family name is needed".into());
    }
    if t.chars().count() > 100 || t.chars().any(char::is_control) {
        return Err("that is not a font family name".into());
    }
    Ok(Value::String(t.to_string()))
}

/// `palette` or `#rrggbb`, normalised.
pub fn parse_accent(s: &str) -> Result<Value, String> {
    match s.trim().parse::<AccentSetting>() {
        Ok(AccentSetting::Palette) => Ok("palette".into()),
        Ok(AccentSetting::Color(c)) => Ok(Value::String(c.hex())),
        Err(_) => Err(format!(
            "{:?} is not a colour: write #rrggbb (for example #5b8dd9) or \"palette\"",
            s.trim()
        )),
    }
}

pub fn page(env: &Env, data: &Data) -> Page {
    let mut palettes = data.palettes.clone();
    if let Ok(l) = Layers::load(env, Target::Rot)
        && let Some(cur) = l
            .effective("appearance.palette")
            .and_then(|v| v.as_str().map(String::from))
        && palettes.iter().all(|c| c.value != cur)
    {
        palettes.push(Choice::new(cur.clone(), format!("{cur} (not installed)")));
    }
    let mut accents = vec![Choice::new("palette", "Palette default")];
    accents.extend(ACCENTS.iter().map(|(v, n)| Choice::new(*v, *n)));

    Page {
        id: ID,
        title: "Appearance",
        keywords: &["theme", "look", "style"],
        groups: vec![
            Group::new(
                "Colours",
                vec![
                    Item::new(
                        "appearance.palette",
                        "Palette",
                        setting(
                            "appearance.palette",
                            Control::Choice {
                                options: palettes,
                                radio: false,
                            },
                        ),
                    )
                    .describe("Colour scheme for every Rot application, bar and terminal.")
                    .keywords(["theme", "colour", "color", "scheme", "base16", "base24"]),
                    Item::new(
                        "appearance.mode",
                        "Mode",
                        setting(
                            "appearance.mode",
                            Control::Choice {
                                options: vec![
                                    Choice::new("dark", "Dark"),
                                    Choice::new("light", "Light"),
                                    Choice::new("auto", "Auto"),
                                ],
                                radio: true,
                            },
                        ),
                    )
                    .describe("Auto follows the desktop preference (dark until one exists).")
                    .keywords(["dark mode", "light mode", "night", "theme"]),
                    Item::new(
                        "appearance.accent",
                        "Accent",
                        setting(
                            "appearance.accent",
                            Control::Choice {
                                options: accents,
                                radio: false,
                            },
                        ),
                    )
                    .describe("Marks keyboard focus.")
                    .keywords(["colour", "color", "highlight", "focus"]),
                    Item::new(
                        "appearance.accent-hex",
                        "Custom accent",
                        setting(
                            "appearance.accent",
                            Control::Text {
                                parse: parse_accent,
                            },
                        ),
                    )
                    .describe("#rrggbb, or \"palette\". Press Enter to apply.")
                    .keywords(["hex", "colour", "color"]),
                ],
            ),
            Group::new(
                "Text",
                vec![
                    Item::new(
                        "appearance.font",
                        "Interface font",
                        setting("appearance.font", Control::Text { parse: parse_font }),
                    )
                    .describe("Font family name. Press Enter to apply.")
                    .keywords(["typeface", "text", "family"]),
                    Item::new(
                        "appearance.size",
                        "Interface font size",
                        setting(
                            "appearance.size",
                            Control::Number {
                                min: 10.0,
                                max: 24.0,
                                step: 1.0,
                                integer: false,
                                suffix: " px",
                            },
                        ),
                    )
                    .describe("The monospace size follows it.")
                    .keywords([
                        "text size",
                        "scale",
                        "zoom",
                        "dpi",
                        "bigger",
                        "smaller",
                    ]),
                    Item::new(
                        "appearance.mono_font",
                        "Monospace font",
                        setting("appearance.mono_font", Control::Text { parse: parse_font }),
                    )
                    .describe("Terminals and code. Press Enter to apply.")
                    .keywords(["terminal", "code", "typeface", "fixed width"]),
                ],
            ),
            Group::new(
                "Spacing and motion",
                vec![
                    Item::new(
                        "appearance.density",
                        "Density",
                        setting(
                            "appearance.density",
                            Control::Choice {
                                options: vec![
                                    Choice::new("compact", "Compact"),
                                    Choice::new("normal", "Normal"),
                                    Choice::new("comfortable", "Comfortable"),
                                ],
                                radio: true,
                            },
                        ),
                    )
                    .describe("Spacing and control height.")
                    .keywords([
                        "spacing",
                        "padding",
                        "compact",
                        "comfortable",
                        "touch",
                    ]),
                    Item::new(
                        "appearance.motion",
                        "Animation",
                        setting("appearance.motion", Control::Switch),
                    )
                    .describe("Short transitions in menus and controls.")
                    .keywords([
                        "motion",
                        "reduce motion",
                        "transitions",
                        "accessibility",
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
    use crate::store::{self, testenv::Tmp};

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
    fn toml_in_control_state_toml_out() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let f = Target::Rot.user_path(&env);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(
            &f,
            "schema = 1\n[appearance]\nmode = \"light\"\ndensity = \"compact\"\nsize = 16\nmotion = false\nfont = \"Cantarell\"\n",
        )
        .unwrap();
        let data = Data {
            palettes: vec![Choice::new("rot", "Rot")],
            ..Data::default()
        };
        let p = page(&env, &data);
        let l = Layers::load(&env, Target::Rot).unwrap();
        let state = |id: &str| {
            let s = find(&p, id);
            s.control.state(l.effective(s.key).as_ref())
        };
        assert_eq!(state("appearance.mode"), State::Choice(Some(1)));
        assert_eq!(state("appearance.density"), State::Choice(Some(0)));
        assert_eq!(state("appearance.size"), State::Number(16.0));
        assert_eq!(state("appearance.motion"), State::On(false));
        assert_eq!(state("appearance.font"), State::Text("Cantarell".into()));
        assert_eq!(state("appearance.palette"), State::Choice(Some(0)));
        assert_eq!(state("appearance.accent"), State::Choice(Some(0)));

        // Change every kind of control and read it back from the file.
        let set = |id: &str, st: State| {
            let s = find(&p, id);
            let v = s.control.to_value(&st).unwrap();
            store::write(&env, s.target, s.key, &v).unwrap()
        };
        assert!(set("appearance.mode", State::Choice(Some(0))));
        assert!(set("appearance.size", State::Number(18.0)));
        assert!(set("appearance.motion", State::On(true)));
        assert!(set(
            "appearance.accent-hex",
            State::Text(" #5B8DD9 ".into())
        ));
        assert!(
            !set("appearance.density", State::Choice(Some(0))),
            "unchanged values are not written"
        );
        let l = Layers::load(&env, Target::Rot).unwrap();
        assert_eq!(l.effective("appearance.mode"), Some("dark".into()));
        assert_eq!(l.effective("appearance.size"), Some(Value::Float(18.0)));
        assert_eq!(l.effective("appearance.motion"), Some(Value::Boolean(true)));
        assert_eq!(l.effective("appearance.accent"), Some("#5b8dd9".into()));
        let acc = find(&p, "appearance.accent");
        assert_eq!(
            acc.control.state(l.effective("appearance.accent").as_ref()),
            State::Choice(Some(2)),
            "a curated accent selects its entry"
        );
    }

    #[test]
    fn validation_rejects_before_writing() {
        assert!(parse_accent("blue").is_err());
        assert!(parse_accent("#12345").is_err());
        assert_eq!(parse_accent("palette"), Ok("palette".into()));
        assert_eq!(parse_accent("#ABCDEF"), Ok("#abcdef".into()));
        assert!(parse_font("   ").is_err());
        assert!(parse_font("Fira\nCode").is_err());
        assert_eq!(parse_font(" Inter "), Ok("Inter".into()));
        let p = page(&Tmp::new().env(), &Data::default());
        let size = find(&p, "appearance.size");
        assert!(size.control.to_value(&State::Number(9.0)).is_err());
        assert!(size.control.to_value(&State::Number(25.0)).is_err());
        assert!(size.control.to_value(&State::Number(24.0)).is_ok());
    }

    #[test]
    fn an_unknown_palette_in_the_file_stays_selectable() {
        let tmp = Tmp::new();
        let env = tmp.env();
        store::write(&env, Target::Rot, "appearance.palette", &"gone".into()).unwrap();
        let p = page(&env, &Data::default());
        let s = find(&p, "appearance.palette");
        let Control::Choice { options, .. } = &s.control else {
            panic!("palette is a choice")
        };
        assert!(options.iter().any(|c| c.value == "gone"));
    }

    #[test]
    fn palette_list_always_starts_with_the_builtin() {
        let tmp = Tmp::new();
        let c = palette_choices(&tmp.env());
        assert_eq!(c[0], Choice::new("rot", "Rot"));
    }
}
