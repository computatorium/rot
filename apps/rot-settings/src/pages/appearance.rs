use rot_theme::{AccentSetting, Palette, Schemes};
use toml::Value;

use super::Data;
use crate::model::{Choice, Control, Group, Item, Kind, Page, Setting};
use crate::store::{Env, Layers, Target};

pub const ID: &str = "appearance";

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
                    Item::new(
                        "appearance.document_font",
                        "Document font",
                        setting(
                            "appearance.document_font",
                            Control::Text { parse: parse_font },
                        ),
                    )
                    .describe("Reading and writing. Press Enter to apply.")
                    .keywords(["serif", "reading", "typeface", "text"]),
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
