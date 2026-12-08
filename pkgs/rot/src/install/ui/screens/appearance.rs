use crate::install::app::{Act, App, Screen};
use crate::install::origin::Origin;
use crate::install::selection::Mode;
use crate::install::ui::form::Item;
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

pub fn summary(app: &App) -> Vec<Item> {
    let sel = &app.choices.selection;
    let jump = || Act::Jump(Screen::Appearance);
    vec![
        Item::choice(
            "Theme",
            theme_name(app, &sel.effective_theme(&app.catalog)),
            jump(),
        )
        .origin(theme_origin(app)),
        Item::choice("Mode", mode_name(&sel.effective_mode()), jump()).origin(mode_origin(app)),
    ]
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
    for c in sel.conflicts(&app.catalog, app.system(), &app.probe.hardware_keys()) {
        if c.starts_with("Theme:") {
            v.push(Item::tone(c, Tone::Warn));
        }
    }
    v
}
