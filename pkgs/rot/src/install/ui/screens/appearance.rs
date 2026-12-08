use crate::install::app::{Act, App, PickKind, Screen};
use crate::install::origin::Origin;
use crate::install::palettes::{Palettes, hex};
use crate::install::selection::Mode;
use crate::install::ui::form::{Item, Run};
use crate::install::ui::theme::Tone;

fn theme_name(app: &App, id: &str) -> String {
    app.catalog
        .theme(id)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| id.to_string())
}

fn mode_name(m: &Mode) -> String {
    match m {
        Mode::Dark => "Dark",
        Mode::Light => "Light",
    }
    .to_string()
}

fn theme_origin(app: &App) -> Origin {
    let d = app.choices.selection.desktop(&app.catalog);
    super::plain(
        d.default_theme.clone(),
        &app.choices.selection.effective_theme(&app.catalog),
        &format!("the {} default", d.name),
        |t| theme_name(app, t),
    )
}

fn mode_origin(app: &App) -> Origin {
    super::plain(
        Mode::Dark,
        &app.choices.selection.effective_mode(),
        "dark unless you choose light",
        mode_name,
    )
}

/// The `rot` theme takes its colours from a palette and an accent.
fn uses_palette(app: &App) -> Option<&Palettes> {
    let sel = &app.choices.selection;
    app.palettes
        .as_ref()
        .filter(|_| sel.effective_theme(&app.catalog) == "rot")
}

fn palette_name(pals: &Palettes, id: &str) -> String {
    pals.palette(id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| id.to_string())
}

fn palette_origin(app: &App, pals: &Palettes) -> Origin {
    let cur = app
        .choices
        .selection
        .palette
        .clone()
        .unwrap_or_else(|| pals.default_palette.clone());
    super::plain(
        pals.default_palette.clone(),
        &cur,
        "Rot's own palette",
        |id| palette_name(pals, id),
    )
}

fn accent_origin(app: &App, pals: &Palettes) -> Origin {
    let cur = app
        .choices
        .selection
        .accent
        .clone()
        .unwrap_or_else(|| pals.default_accent.clone());
    super::plain(
        pals.default_accent.clone(),
        &cur,
        "follows the palette",
        |a| pals.accent_name(a),
    )
}

fn colour_rows(app: &App, pals: &Palettes, jump: impl Fn() -> Act) -> Vec<Item> {
    let sel = &app.choices.selection;
    let pid = sel.palette.as_deref().unwrap_or(&pals.default_palette);
    let acc = sel.accent.as_deref().unwrap_or(&pals.default_accent);
    vec![
        Item::choice("Palette", palette_name(pals, pid), jump()).origin(palette_origin(app, pals)),
        Item::choice("Accent", pals.accent_name(acc), jump()).origin(accent_origin(app, pals)),
    ]
}

/// Swatches of the palette's sixteen colours, then a line of code in them.
fn preview(app: &App, pals: &Palettes) -> Vec<Item> {
    let Some(v) = app.current_variant() else {
        return Vec::new();
    };
    let sel = &app.choices.selection;
    let acc = sel.accent.as_deref().unwrap_or(&pals.default_accent);
    let accent = pals.accent_color(acc, v).unwrap_or(v.accent);
    let c = &v.colors;
    let run = |t: &str, fg: (u8, u8, u8)| Run {
        text: t.to_string(),
        fg: Some(fg),
        bg: Some(c[0]),
    };
    let mut out = Vec::new();
    if app.th.plain {
        let hexes: Vec<String> = c.iter().map(|x| hex(*x)).collect();
        out.push(Item::tone(
            format!("base00-07 {}", hexes[..8].join(" ")),
            Tone::Dim,
        ));
        out.push(Item::tone(
            format!("base08-0F {}", hexes[8..].join(" ")),
            Tone::Dim,
        ));
        out.push(Item::tone(format!("accent    {}", hex(accent)), Tone::Dim));
        return out;
    }
    out.push(Item::styled(
        c.iter()
            .map(|x| Run {
                text: "   ".into(),
                fg: None,
                bg: Some(*x),
            })
            .chain(std::iter::once(Run {
                text: "  accent  ".into(),
                fg: Some(c[0]),
                bg: Some(accent),
            }))
            .collect(),
    ));
    out.push(Item::styled(vec![
        run(" fn ", c[0x0E]),
        run("greet", c[0x0D]),
        run("(", c[0x05]),
        run("name", c[0x08]),
        run(": &", c[0x05]),
        run("str", c[0x0A]),
        run(") { ", c[0x05]),
        run("println!", c[0x0C]),
        run("(", c[0x05]),
        run("\"hello {name}\"", c[0x0B]),
        run("); ", c[0x05]),
        run("// ", c[0x03]),
        run("1.0 ", c[0x09]),
        run("} ", c[0x05]),
    ]));
    out
}

pub fn summary(app: &App) -> Vec<Item> {
    let sel = &app.choices.selection;
    let jump = || Act::Jump(Screen::Appearance);
    let mut v = vec![
        Item::choice(
            "Theme",
            theme_name(app, &sel.effective_theme(&app.catalog)),
            jump(),
        )
        .origin(theme_origin(app)),
        Item::choice("Mode", mode_name(&sel.effective_mode()), jump()).origin(mode_origin(app)),
    ];
    if let Some(pals) = uses_palette(app) {
        v.extend(colour_rows(app, pals, jump));
    }
    v
}

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let sel = &app.choices.selection;
    let desktop = sel.desktop(&app.catalog);
    let current = sel.effective_theme(&app.catalog);
    v.push(Item::heading(format!("Theme for {}", desktop.name)));
    for t in app
        .catalog
        .themes
        .iter()
        .filter(|t| app.catalog.theme_applicable(desktop, &t.id))
    {
        let on = current == t.id;
        let mut item = Item::radio(t.name.clone(), on, "", Act::Theme(t.id.clone()))
            .help(t.description.clone());
        if on {
            item = item.origin(theme_origin(app));
        }
        v.push(item);
    }
    let theme = app.catalog.theme(&current);
    let modes: Vec<Mode> = [Mode::Dark, Mode::Light]
        .into_iter()
        .filter(|m| theme.is_none_or(|t| t.modes.is_empty() || t.modes.iter().any(|x| x == m.id())))
        .collect();
    if !modes.is_empty() {
        v.push(Item::blank());
        v.push(Item::heading("Mode"));
        let eff = sel.effective_mode();
        for m in modes {
            let mut item = Item::radio(mode_name(&m), eff == m, "", Act::ThemeMode(m))
                .help("The login screen, the desktop and its applications follow this mode; `rot theme` switches it later.");
            if eff == m {
                item = item.origin(mode_origin(app));
            }
            v.push(item);
        }
    }
    if let Some(pals) = uses_palette(app) {
        v.push(Item::blank());
        v.push(Item::heading("Colours"));
        let mut rows = colour_rows(app, pals, || Act::Pick(PickKind::Palette));
        rows[0] = rows[0].clone().help(format!(
            "{} palettes: Rot's own and base16/base24 schemes. Enter opens the list; type to filter.",
            pals.palettes.len()
        ));
        rows[1] = rows[1]
            .clone()
            .act(Act::Pick(PickKind::Accent))
            .help("Focused borders, selections and highlights. A named colour, the palette's own, or any #rrggbb.");
        v.extend(rows);
        v.extend(preview(app, pals));
    }
    for c in sel.conflicts(&app.catalog, app.system(), &app.probe.hardware_keys()) {
        if c.starts_with("Theme:") {
            v.push(Item::tone(c, Tone::Warn));
        }
    }
    v
}
