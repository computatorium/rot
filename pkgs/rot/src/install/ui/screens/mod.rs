mod account;
mod appearance;
mod boot;
mod desktop;
mod done;
mod hardware;
mod locale;
mod network;
mod review;
mod software;
mod storage;
mod summary;
mod welcome;

use crate::install::app::{Act, App, Screen};
use crate::install::origin::{Origin, Suggested};
use crate::install::probe::RunMode;
use crate::install::ui::form::Item;

pub fn items(app: &App, s: Screen) -> Vec<Item> {
    let mut v = match s {
        Screen::Welcome => welcome::items(app),
        Screen::Network => network::items(app),
        Screen::Hardware => hardware::items(app),
        Screen::Storage => storage::items(app),
        Screen::Account => account::items(app),
        Screen::Locale => locale::items(app),
        Screen::Desktop => desktop::items(app),
        Screen::Software => software::items(app),
        Screen::Appearance => appearance::items(app),
        Screen::Boot => boot::items(app),
        Screen::Summary => summary::items(app),
        Screen::Review => review::items(app),
        Screen::Done => done::items(app),
        Screen::Install => Vec::new(),
    };
    if s < Screen::Summary && s != Screen::Welcome {
        v.push(Item::blank());
        let label = if app.return_to_summary {
            "Back to the summary"
        } else {
            "Next"
        };
        v.push(
            Item::button(label, Act::Next).help("Continue (n). Esc goes back; nothing is lost."),
        );
    }
    v
}

/// One line per choice of a screen, as the summary lists them.
pub fn summary_rows(app: &App, s: Screen) -> Vec<Item> {
    match s {
        Screen::Network => network::summary(app),
        Screen::Hardware => hardware::summary(app),
        Screen::Storage if app.run_mode == RunMode::FirstBoot => Vec::new(),
        Screen::Storage => storage::summary(app),
        Screen::Account => account::summary(app),
        Screen::Locale => locale::summary(app),
        Screen::Desktop => desktop::summary(app),
        Screen::Software => software::summary(app),
        Screen::Appearance => appearance::summary(app),
        Screen::Boot => boot::summary(app),
        _ => Vec::new(),
    }
}

pub fn yes_no(b: &bool) -> String {
    if *b { "yes" } else { "no" }.to_string()
}

/// Origin of a value whose default is a plain constant.
pub fn plain<T: PartialEq>(
    default: T,
    current: &T,
    reason: &str,
    show: impl Fn(&T) -> String,
) -> Origin {
    Suggested::default(default, reason).origin_of(current, show)
}
