use crate::install::app::{Act, App, Screen};
use crate::install::network::Connectivity;
use crate::install::origin::Origin;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

fn source(offline: &bool) -> String {
    if *offline { "offline" } else { "online" }.to_string()
}

fn origin(app: &App) -> Origin {
    super::plain(
        false,
        &app.choices.offline,
        "downloads what this installer lacks",
        source,
    )
}

pub fn summary(app: &App) -> Vec<Item> {
    vec![
        Item::choice(
            "Source",
            source(&app.choices.offline),
            Act::Jump(Screen::Network),
        )
        .origin(origin(app)),
    ]
}

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    match &app.net {
        None => v.push(Item::tone("Checking the network...", Tone::Dim)),
        Some(n) => {
            let tone = match n.connectivity {
                Connectivity::Full => Tone::Good,
                Connectivity::Unknown => Tone::Dim,
                _ => Tone::Warn,
            };
            v.push(Item::tone(capitalized(n.connectivity.label()), tone));
            if let Some(e) = &n.error {
                v.push(Item::tone(e.clone(), Tone::Warn));
            }
            for d in &n.devices {
                let conn = if d.connection.is_empty() || d.connection == "--" {
                    String::new()
                } else {
                    format!(", {}", d.connection)
                };
                v.push(Item::pair(
                    d.device.clone(),
                    format!("{} {}{conn}", d.kind, d.state),
                ));
            }
        }
    }
    v.push(Item::blank());
    v.push(
        Item::button("Configure Wi-Fi and other connections", Act::NetConfigure).help(
            "Opens nmtui. Choose \"Activate a connection\" for Wi-Fi, then quit it to return here.",
        ),
    );
    v.push(Item::button("Check again", Act::Refresh).help("Read the network status again (r)."));
    v.push(Item::blank());
    v.push(Item::heading("Installation source"));
    let seeded = app.catalog.release.lock_seed_complete();
    let offline = app.choices.offline;
    let mut online_item = Item::radio("Online", !offline, "", Act::Offline(false))
        .help("Downloads from binary caches what this installer does not carry. The review lists every download.");
    let mut offline_item = Item::radio(
        if seeded {
            "Offline"
        } else {
            "Offline (not available on this installer)"
        },
        offline,
        "",
        Act::Offline(true),
    )
    .enabled(seeded)
    .help(
        "Uses only what this installer carries. The review checks that everything needed is here.",
    );
    if offline {
        offline_item = offline_item.origin(origin(app));
    } else {
        online_item = online_item.origin(origin(app));
    }
    v.push(online_item);
    v.push(offline_item);
    if !offline && app.net.as_ref().is_some_and(|n| !n.online()) {
        v.push(Item::tone(
            "No internet connection. Configure the network or choose offline.",
            Tone::Warn,
        ));
    }
    v
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}
