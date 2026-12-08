use crate::install::app::{Act, App, Field, Screen};
use crate::install::origin::Origin;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

pub fn summary(app: &App) -> Vec<Item> {
    let desktop = app.choices.selection.desktop(&app.catalog);
    let views = app
        .choices
        .selection
        .view(&app.catalog, app.system(), &app.probe.hardware_keys());
    let on = views.iter().filter(|v| v.enabled).count();
    let mut detected = Vec::new();
    let mut changed = Vec::new();
    for v in &views {
        match v.origin(desktop) {
            Some(Origin::Detected(_)) => detected.push(v.group.name.clone()),
            Some(Origin::Changed(_)) => {
                let sign = if v.enabled { "+" } else { "-" };
                changed.push(format!("{sign}{}", v.group.name));
            }
            _ => {}
        }
    }
    let mut value = format!("{on} groups");
    let mut why = Vec::new();
    if !detected.is_empty() {
        why.push(format!("detected: {}", detected.join(", ")));
    }
    if !changed.is_empty() {
        why.push(format!("changed: {}", changed.join(", ")));
    }
    if !why.is_empty() {
        value.push_str(&format!(" ({})", why.join("; ")));
    }
    let origin = if !changed.is_empty() {
        Origin::Changed("you added or removed groups".into())
    } else if !detected.is_empty() {
        Origin::detected("groups were added for detected hardware")
    } else {
        Origin::default(format!("the {} selection", desktop.name))
    };
    vec![Item::choice("Software", value, Act::Jump(Screen::Software)).origin(origin)]
}

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let system = app.system();
    let detected = app.probe.hardware_keys();
    let desktop = app.choices.selection.desktop(&app.catalog);
    v.push(
        Item::field(
            "Filter",
            app.filter.as_str(),
            app.filter.cursor_width(),
            false,
            None,
            Act::Edit(Field::Filter),
        )
        .help("Shows only groups whose name or description contains the text. Esc clears it."),
    );
    let f = app.filter.trimmed().to_lowercase();
    let views = app.choices.selection.view(&app.catalog, system, &detected);
    let mut shown = 0;
    for cat in &app.catalog.categories {
        let in_cat: Vec<_> = views
            .iter()
            .filter(|gv| gv.group.category == cat.id)
            .filter(|gv| {
                f.is_empty()
                    || gv.group.name.to_lowercase().contains(&f)
                    || gv.group.description.to_lowercase().contains(&f)
                    || gv.group.id.to_lowercase().contains(&f)
            })
            .collect();
        if in_cat.is_empty() {
            continue;
        }
        v.push(Item::blank());
        v.push(Item::heading(cat.name.clone()));
        for gv in in_cat {
            shown += 1;
            let mut help = gv.group.description.clone();
            if let Some(r) = gv.unavailable() {
                help.push_str(&format!("\n\n{r}"));
            }
            if let Some(n) = gv.group.notes.get(system) {
                help.push_str(&format!("\n\nOn {system}: {n}"));
            }
            let mut item = Item::check(
                gv.group.name.clone(),
                gv.enabled,
                "",
                Act::Group(gv.group.id.clone()),
            )
            .enabled(gv.toggleable())
            .help(help);
            match gv.origin(desktop) {
                Some(Origin::Default(r)) => item.help = format!("default: {r}\n\n{}", item.help),
                Some(o) => item = item.origin(o),
                None => {}
            }
            v.push(item);
        }
    }
    if shown == 0 {
        v.push(Item::blank());
        v.push(Item::tone("No group matches the filter.", Tone::Dim));
    }
    if !desktop.protected.is_empty() && f.is_empty() {
        v.push(Item::blank());
        v.push(Item::heading(format!("Always part of {}", desktop.name)));
        v.push(Item::tone(desktop.protected.join(", "), Tone::Dim));
    }
    let conflicts = app
        .choices
        .selection
        .conflicts(&app.catalog, system, &detected);
    if !conflicts.is_empty() {
        v.push(Item::blank());
        for c in conflicts {
            v.push(Item::tone(c, Tone::Warn));
        }
    }
    v
}
