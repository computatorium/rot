use crate::install::app::{Act, App, Screen};
use crate::install::console::{self, TextSize};
use crate::install::probe::RunMode;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let p = &app.probe;
    v.push(Item::heading(format!(
        "Welcome to Rot {}",
        app.catalog.release.version
    )));
    if !app.ready {
        v.push(Item::tone("Detecting hardware...", Tone::Dim));
    } else {
        v.push(Item::pair("Computer", p.machine.description()));
        v.push(Item::pair(
            "Platform",
            p.platform
                .map(|x| x.name().to_string())
                .unwrap_or_else(|| format!("unsupported ({})", p.system)),
        ));
        match app.run_mode {
            RunMode::InPlace => v.push(Item::para(
                "Rot is installed next to the system that is running now, which stays as it is and stays in the boot menu.",
            )),
            RunMode::FirstBoot => v.push(Item::para(
                "A few choices finish setting up this computer. Only a user name and a password are required; everything else is filled in and can be changed.",
            )),
            RunMode::Live => {}
        }
        if app.dry_run {
            v.push(Item::tone(
                "Dry run: the installer stops at the review page and writes nothing.",
                Tone::Accent,
            ));
        }
        if let Some(problem) = p.blocking_problem() {
            v.push(Item::tone(problem, Tone::Bad));
        }
    }
    if let Some(st) = &app.prior {
        let last = st.completed.last().map(String::as_str).unwrap_or("start");
        v.push(Item::tone(
            format!(
                "An earlier attempt on {} stopped after \"{last}\".{}",
                st.root_device,
                if st.formatted {
                    " Storage is set to Recovery to install into it without formatting."
                } else {
                    " Nothing had been written to disk."
                }
            ),
            Tone::Warn,
        ));
    }
    if app.vt.is_some() {
        v.push(Item::blank());
        v.push(Item::heading("Text size"));
        for size in TextSize::ALL {
            let avail = console::font_available(size);
            v.push(
                Item::radio(
                    size.label(),
                    app.text_size == Some(size),
                    if avail { "" } else { "font not on this image" },
                    Act::TextSize(size),
                )
                .enabled(avail)
                .help("A larger console font for the installer only."),
            );
        }
    }
    v.push(Item::blank());
    let first = if app.skipped(Screen::Network) {
        "Begin."
    } else {
        "Begin with the network."
    };
    v.push(
        Item::button("Start", Act::Next)
            .help(first)
            .enabled(app.ready && p.blocking_problem().is_none()),
    );
    v.push(
        Item::button("Open a shell", Act::Shell)
            .help("A shell on this installer (F2 anywhere). Type exit to come back."),
    );
    v
}
