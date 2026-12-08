use crate::install::app::{Act, App};
use crate::install::probe::RunMode;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

pub fn items(app: &App) -> Vec<Item> {
    if app.run_mode == RunMode::FirstBoot {
        let applied = app.preflight.as_ref().is_some_and(|p| p.apply);
        let mut v = vec![Item::tone("Rot is set up.", Tone::Good)];
        if !applied {
            v.push(Item::para(
                "Your account was created and your settings are saved in /etc/nixos. This system keeps its current desktop and settings until you run `sudo rot apply` with a network connection.",
            ));
        }
        v.push(Item::para(
            "`rot set` and `rot group` change Rot's choices later; `rot apply` builds them.",
        ));
        v.push(Item::blank());
        v.push(Item::button("Continue", Act::Exit).help("Start the login screen."));
        return v;
    }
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
