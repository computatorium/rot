use rot_theme::{AccentSetting, Palette, Schemes};
use toml::Value;

use super::Data;
use crate::model::{Choice, Control, Group, Item, Kind, Page, Setting};
use crate::schemas;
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

fn setting(key: &str, control: Control) -> Kind {
    Kind::Setting(Setting {
        target: Target::ROT,
        key: key.to_string(),
        control,
    })
}

fn rot_item(path: &str) -> Item {
    schemas::item_of("rot", path)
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
    if let Ok(l) = Layers::load(env, Target::ROT)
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
                    rot_item("appearance.mode").keywords([
                        "dark mode",
                        "light mode",
                        "night",
                        "theme",
                    ]),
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
                [
                    "appearance.font",
                    "appearance.size",
                    "appearance.mono_font",
                    "appearance.document_font",
                    "appearance.ligatures",
                ]
                .map(rot_item)
                .into(),
            ),
            Group::new(
                "Spacing and motion",
                [
                    "appearance.density",
                    "appearance.motion",
                    "appearance.motion_ms",
                    "appearance.easing",
                    "appearance.icon_theme",
                ]
                .map(rot_item)
                .into(),
            ),
        ],
    }
}
