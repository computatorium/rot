#![forbid(unsafe_code)]
mod app;
mod caldav;
mod cmd;
mod config;
mod editor;
mod model;
mod reminders;
mod store;
mod tasks;
mod timegrid;
mod xml;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-calendar [OPTIONS] [FILE.ics | webcal://URL...]
       rot-calendar --reminders

Day, week, month, year, agenda and task views, events and tasks with time
zones, recurrence and reminders, several local calendars with colours, and
iCalendar import and export. Calendars are vdirs under
~/.local/share/rot/calendars/, one .ics file per item. CalDAV accounts
(Sync menu) are synchronised both ways with ETags; when an item changed on
both sides the newer LAST-MODIFIED wins and the losing version is kept as a
copy. The
password is kept in the Secret Service.

  FILE.ics        Import the file into a calendar of your choice.
  webcal://URL    Download the feed and import it into a calendar of your choice.
  --date DATE     Open on DATE (YYYY-MM-DD).
  --reminders     Show reminders while no window is open (what
                  rot-calendar-reminders.service runs).
  --preferences [KEY]  Open the preferences.
  --version       Show the version.
  -h, --help      Show this help.";

pub struct Start {
    pub files: Vec<PathBuf>,
    pub feeds: Vec<String>,
    pub date: Option<jiff::civil::Date>,
    pub preferences: Option<Option<String>>,
}

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    let mut start = Start {
        files: Vec::new(),
        feeds: Vec::new(),
        date: None,
        preferences: argv.preferences,
    };
    let mut reminders = false;
    let mut rest = argv.rest.into_iter();
    while let Some(a) = rest.next() {
        match a.to_string_lossy().as_ref() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--reminders" => reminders = true,
            "--date" => match rest.next().and_then(|d| d.to_str()?.parse().ok()) {
                Some(d) => start.date = Some(d),
                None => {
                    eprintln!("rot-calendar: --date needs a date like 2026-12-31\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            o if o.starts_with('-') => {
                eprintln!("rot-calendar: unknown option {o:?}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            o if o.starts_with("webcal://") || o.starts_with("webcals://") => {
                start.feeds.push(o.to_string());
            }
            _ => start.files.push(
                rot_core::uri::file_uri_path(&a.to_string_lossy())
                    .unwrap_or_else(|| PathBuf::from(&a)),
            ),
        }
    }
    let result = if reminders {
        reminders::run()
    } else {
        run(start)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-calendar: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(start: Start) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Calendar", "org.rot.Calendar", WindowSize::Large),
            app::Calendar::build(ui, loaded, component, start),
        )
    })?;
    Ok(())
}
