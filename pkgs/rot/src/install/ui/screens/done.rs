use crate::install::app::{Act, App};
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

pub fn items(app: &App) -> Vec<Item> {
    let mut v = vec![
        Item::tone("Rot is installed.", Tone::Good),
        Item::para("Remove the installation medium, then restart."),
        Item::blank(),
        Item::para(
            "The configuration is in /etc/nixos. `rot set` and `rot group` change Rot's choices; `rot edit` opens a file, and `rot apply` builds it.",
        ),
    ];
    if app.choices.storage.needs_new_passphrase() || app.root_is_luks() {
        v.push(Item::para(
            "The disk encryption passphrase is asked for at every start.",
        ));
    }
    v.push(Item::pair("Log", app.log.path().display().to_string()));
    v.push(Item::blank());
    v.push(Item::button("Restart now", Act::Reboot).help("Restart into the installed system."));
    v.push(
        Item::button("Open a shell", Act::Shell)
            .help("A shell on the installer. Type exit to come back."),
    );
    v.push(
        Item::button("Exit the installer", Act::Exit)
            .help("Leave the installer and return to the live system."),
    );
    v
}
