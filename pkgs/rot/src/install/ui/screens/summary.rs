use crate::install::app::{Act, App, Screen};
use crate::install::probe::RunMode;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

use super::summary_rows;

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let problems = app.problems(Screen::Summary);
    if !problems.is_empty() {
        v.push(Item::heading("Needs attention"));
        for pr in &problems {
            v.push(Item::tone(pr.clone(), Tone::Bad));
        }
        v.push(Item::blank());
    }
    for s in Screen::ALL.into_iter().filter(|s| *s < Screen::Summary) {
        for mut item in summary_rows(app, s) {
            item.act = Some(Act::Jump(s));
            item.help = format!("Enter changes this on the {} page.", s.title());
            v.push(item);
        }
    }
    v.push(Item::blank());
    v.push(
        Item::button(
            if app.run_mode == RunMode::FirstBoot {
                "Review the setup"
            } else {
                "Review the installation plan"
            },
            Act::StartReview,
        )
            .enabled(problems.is_empty())
            .help("Writes the configuration to a temporary directory, checks it with Nix and lists everything that will be done. Nothing is written to disk yet."),
    );
    v
}
