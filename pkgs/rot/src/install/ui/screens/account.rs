use crate::install::app::{Act, App, Field, Screen};
use crate::install::origin::Origin;
use crate::install::settings::DEFAULT_HOSTNAME;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

fn host_origin(app: &App) -> Origin {
    let h = app.choices.account.hostname.trimmed().to_string();
    super::plain(
        DEFAULT_HOSTNAME.to_string(),
        &h,
        "Rot's standard name; change it to tell computers apart",
        String::clone,
    )
}

pub fn summary(app: &App) -> Vec<Item> {
    let a = &app.choices.account;
    let jump = || Act::Jump(Screen::Account);
    let account = if a.user.is_empty() && app.choices.source.is_existing() {
        "from your host flake".to_string()
    } else if a.user.is_empty() {
        "not set".to_string()
    } else if a.full_name.is_empty() {
        a.user.trimmed().to_string()
    } else {
        format!("{} ({})", a.full_name.trimmed(), a.user.trimmed())
    };
    let mut v = vec![Item::choice("Account", account, jump())];
    if !app.choices.source.is_existing() {
        v.push(
            Item::choice("Computer name", a.hostname.trimmed(), jump()).origin(host_origin(app)),
        );
    }
    v
}

pub fn items(app: &App) -> Vec<Item> {
    let a = &app.choices.account;
    let existing = app.choices.source.is_existing();
    let mut v = Vec::new();
    if existing {
        v.push(Item::tone(
            "Your host flake defines its users. A user named here gets this password after installation; leave both empty to keep your configuration's passwords.",
            Tone::Accent,
        ));
        v.push(Item::blank());
    }
    let skip = existing && a.user.is_empty() && a.password.is_empty();
    v.push(
        Item::field(
            "Your name",
            a.full_name.as_str(),
            a.full_name.cursor_width(),
            false,
            a.full_name_error(),
            Act::Edit(Field::FullName),
        )
        .hint("Optional; shown on the login screen.")
        .help("Any letters except ':' and ','."),
    );
    v.push(
        Item::field(
            "User name",
            a.user.as_str(),
            a.user.cursor_width(),
            false,
            if skip { None } else { a.user_error() },
            Act::Edit(Field::User),
        )
        .help("The name you log in with: lowercase letters, digits, '-' and '_'. Suggested from your name until you edit it."),
    );
    let pw_err = if skip { None } else { a.password_error() };
    v.push(
        Item::field(
            "Password",
            "x".repeat(a.password.len()),
            0,
            true,
            None,
            Act::Edit(Field::Password),
        )
        .help("Set after installation through standard input; never written to a file or log."),
    );
    v.push(Item::field(
        "Repeat the password",
        "x".repeat(a.confirm.len()),
        0,
        true,
        pw_err,
        Act::Edit(Field::Confirm),
    ));
    if let Some(w) = a.password_warning() {
        v.push(Item::tone(w, Tone::Warn));
    }
    v.push(super::locale::keyboard(app).help(
        "The layout you type the password with on the login screen; the language page has more.",
    ));
    if !existing {
        v.push(Item::blank());
        v.push(
            Item::field("Computer name", a.hostname.as_str(), a.hostname.cursor_width(), false, a.hostname_error(), Act::Edit(Field::Hostname))
                .origin(host_origin(app))
                .help("The name on the network and of the configuration in /etc/nixos/flake.nix: lowercase letters, digits and '-'."),
        );
    }
    v
}
