use crate::install::app::{Act, App, Field, Screen};
use crate::install::origin::Origin;
use crate::install::settings::{BootChoices, ConfigSource, SHARED_TIMEOUT};
use crate::install::storage::Mode;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

use super::{plain, yes_no};

fn timeout(t: &u32) -> String {
    if *t == 0 {
        "hidden (hold a key to show it)".to_string()
    } else {
        format!("{t} s")
    }
}

fn source_name(generated: &bool) -> String {
    if *generated {
        "generated"
    } else {
        "your host flake"
    }
    .to_string()
}

fn shared(app: &App) -> bool {
    app.choices.storage.mode == Mode::Alongside
}

struct Origins {
    timeout: Origin,
    splash: Origin,
    autologin: Origin,
    source: Origin,
}

fn origins(app: &App) -> Origins {
    let b = &app.choices.boot;
    let d = BootChoices::default();
    let def = "Rot's standard setting";
    Origins {
        timeout: if shared(app) {
            plain(
                SHARED_TIMEOUT,
                &b.timeout(true),
                "other systems share this computer; time to choose one",
                timeout,
            )
        } else {
            plain(d.timeout, &b.timeout, def, timeout)
        },
        splash: plain(d.splash(), &b.splash(), def, yes_no),
        autologin: plain(false, &b.autologin, def, yes_no),
        source: plain(true, &!app.choices.source.is_existing(), def, source_name),
    }
}

pub fn summary(app: &App) -> Vec<Item> {
    let b = &app.choices.boot;
    let o = origins(app);
    let jump = || Act::Jump(Screen::Boot);
    let source = match &app.choices.source {
        ConfigSource::Generated => "generated in /etc/nixos".to_string(),
        ConfigSource::Existing { flake, attr } => format!("{}#{}", flake.trimmed(), attr.trimmed()),
    };
    vec![
        Item::choice("Boot menu", timeout(&b.timeout(shared(app))), jump()).origin(o.timeout),
        Item::choice("Splash screen", yes_no(&b.splash()), jump()).origin(o.splash),
        Item::choice("Automatic login", yes_no(&b.autologin), jump()).origin(o.autologin),
        Item::choice("Configuration", source, jump()).origin(o.source),
    ]
}

pub fn items(app: &App) -> Vec<Item> {
    let b = &app.choices.boot;
    let o = origins(app);
    let generated = !app.choices.source.is_existing();
    let user = app.choices.account.user.trimmed();
    let mut v = vec![
        Item::choice("Boot menu", timeout(&b.timeout(shared(app))), Act::Timeout)
            .origin(o.timeout)
            .help("How long the menu of system versions waits. Enter or the arrow keys change it."),
        Item::check("Splash screen", b.splash(), "", Act::Splash)
            .origin(o.splash)
            .help("Hides start-up messages. The encryption passphrase prompt still appears."),
        Item::check(
            if user.is_empty() {
                "Log in automatically".to_string()
            } else {
                format!("Log in automatically as {user}")
            },
            b.autologin,
            "",
            Act::Autologin,
        )
        .origin(o.autologin)
        .enabled(generated)
        .help("Anyone who starts this computer gets your session without a password. Disk encryption still asks for its passphrase."),
        Item::blank(),
        Item::heading("Configuration"),
    ];
    let mut gen_item = Item::radio("Generate /etc/nixos from these choices", generated, "", Act::Source(false))
        .help("Writes flake.nix, configuration.nix, rot.json, rot.nix and hardware-configuration.nix. rot.json keeps the Rot choices made here; `rot set` and `rot group` change them later.");
    let mut own_item = Item::radio("Install my own host flake", !generated, "", Act::Source(true))
        .help("A local directory (for example /mnt/etc/nixos in Recovery mode) or a flake reference such as github:owner/hosts. It is evaluated during the review; its file systems must match the storage plan.");
    if generated {
        gen_item = gen_item.origin(o.source);
    } else {
        own_item = own_item.origin(o.source);
    }
    v.push(gen_item);
    v.push(own_item);
    if let ConfigSource::Existing { flake, attr } = &app.choices.source {
        v.push(
            Item::field(
                "Flake",
                flake.as_str(),
                flake.cursor_width(),
                false,
                None,
                Act::Edit(Field::Flake),
            )
            .hint("A directory or flake reference, without #.")
            .help("Local directories outside /mnt are copied to /mnt/etc/nixos."),
        );
        v.push(
            Item::field(
                "Configuration name",
                attr.as_str(),
                attr.cursor_width(),
                false,
                app.choices.source.error(),
                Act::Edit(Field::Attr),
            )
            .help("The attribute under nixosConfigurations to install."),
        );
    }
    if b.autologin && !generated {
        v.push(Item::tone(
            "Automatic login applies only to the generated configuration.",
            Tone::Warn,
        ));
    }
    v
}
