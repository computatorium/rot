use crate::install::app::{Act, App, Screen};
use crate::install::model::default_desktop;
use crate::install::origin::Origin;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

fn origin(app: &App) -> Origin {
    let name = |id: &String| {
        app.catalog
            .desktop(id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| id.clone())
    };
    super::plain(
        default_desktop(&app.catalog, &app.probe),
        &app.choices.selection.desktop,
        &format!("Rot's default on {}", app.system()),
        name,
    )
}

pub fn summary(app: &App) -> Vec<Item> {
    let d = app.choices.selection.desktop(&app.catalog);
    vec![Item::choice("Desktop", d.name.clone(), Act::Jump(Screen::Desktop)).origin(origin(app))]
}

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let system = app.system();
    let current = &app.choices.selection.desktop;
    for d in &app.catalog.desktops {
        let supported = d.supports(system);
        let note = if supported {
            format!("{}, {} preset", d.display_name(), d.preset.as_str())
        } else {
            format!("not available on {system}")
        };
        let mut help = d.description.clone();
        help.push_str(&format!("\n\nLogin: {}", d.login_name()));
        if !d.provides.is_empty() {
            let mut provided: Vec<String> = d
                .provides
                .iter()
                .map(|(g, prog)| {
                    let name = app.catalog.group(g).map(|x| x.name.as_str()).unwrap_or(g);
                    format!("{name}: {prog}")
                })
                .collect();
            provided.sort();
            help.push_str(&format!("\n\nIncludes: {}", provided.join("; ")));
        }
        let on = current == &d.id;
        let mut item = Item::radio(d.name.clone(), on, note, Act::Desktop(d.id.clone()))
            .enabled(supported)
            .help(help);
        if on {
            item = item.origin(origin(app));
        }
        v.push(item);
    }
    let conflicts =
        app.choices
            .selection
            .conflicts(&app.catalog, system, &app.probe.hardware_keys());
    if !conflicts.is_empty() {
        v.push(Item::blank());
        for c in conflicts {
            v.push(Item::tone(c, Tone::Warn));
        }
    }
    v
}
