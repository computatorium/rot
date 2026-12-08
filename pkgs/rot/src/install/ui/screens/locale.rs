use crate::install::app::{Act, App, PickKind};
use crate::install::lists::Entry;
use crate::install::origin::Origin;
use crate::install::settings::{DEFAULT_LAYOUT, DEFAULT_LOCALE};
use crate::install::ui::form::Item;

use super::plain;

fn describe(list: &[Entry], value: &str) -> String {
    match list.iter().find(|e| e.value == value) {
        Some(e) if !e.detail.is_empty() => format!("{value} ({})", e.detail),
        _ => value.to_string(),
    }
}

pub fn keyboard(app: &App) -> Item {
    let l = &app.choices.locale;
    Item::choice(
        "Keyboard",
        describe(&app.lists.xkb_layouts, &l.xkb_layout),
        Act::Pick(PickKind::XkbLayout),
    )
    .origin(plain(
        DEFAULT_LAYOUT.to_string(),
        &l.xkb_layout,
        "a layout cannot be detected; US is used",
        String::clone,
    ))
    .help("The layout of the desktop and the login screen.")
}

pub fn summary(app: &App) -> Vec<Item> {
    items(app)
}

pub fn items(app: &App) -> Vec<Item> {
    let l = &app.choices.locale;
    let lists = &app.lists;
    let console = if l.console_keymap_explicit {
        Origin::Changed("you chose this; by default it follows the keyboard layout".into())
    } else {
        Origin::default("follows the keyboard layout")
    };
    vec![
        Item::choice(
            "Language",
            describe(&lists.locales, &l.locale),
            Act::Pick(PickKind::Locale),
        )
        .origin(plain(
            DEFAULT_LOCALE.to_string(),
            &l.locale,
            "a language cannot be detected; US English is used",
            String::clone,
        ))
        .help("Messages and the format of dates, numbers and currency."),
        keyboard(app),
        Item::choice(
            "Variant",
            if l.xkb_variant.is_empty() {
                "none".to_string()
            } else {
                describe(&lists.variants_for(&l.xkb_layout), &l.xkb_variant)
            },
            Act::Pick(PickKind::XkbVariant),
        )
        .origin(plain(
            String::new(),
            &l.xkb_variant,
            "the layout as it is",
            |v| {
                if v.is_empty() {
                    "none".into()
                } else {
                    v.clone()
                }
            },
        ))
        .help("For example Dvorak, or a layout without dead keys."),
        Item::choice(
            "Console keyboard",
            describe(&lists.keymaps, &l.console_keymap),
            Act::Pick(PickKind::Keymap),
        )
        .origin(console)
        .help("The text console, where the disk encryption passphrase is typed at start-up."),
        Item::choice(
            "Time zone",
            describe(&lists.timezones, &l.timezone),
            Act::Pick(PickKind::Timezone),
        )
        .origin(app.rec.timezone.origin_of(&l.timezone, String::clone))
        .help("Type part of a city or region name to search."),
    ]
}
