mod actions;
mod app;
mod archive;
mod batch;
mod chown;
mod clipboard;
mod complete;
mod config;
mod dialogs;
use rot_desktop::mime;
mod model;
mod ops;
mod pane;
mod places;
mod props;
mod rename;
mod search;
mod views;
mod watch;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

const USAGE: &str = "\
Usage: rot-explorer [--preferences [KEY]] [FOLDER | FILE | trash:]

Browse, open, copy, move, trash and delete files.

  FOLDER          Open this folder (a file opens its folder with the file selected).
  trash:          Open the Trash.
  --preferences [KEY]  Open Preferences, at KEY if given.
  --version       Show the version.
  -h, --help      Show this help.

Keys: Ctrl+L location, Ctrl+F filter by name, Ctrl+Shift+F search, Ctrl+H hidden files,
Ctrl+1/2/3 details, icon or compact view, Ctrl+T new tab, F3 split view, Ctrl+C/X/V copy/cut/paste, F2 rename,
Delete to Trash, Shift+Delete delete, Ctrl+Z undo, Ctrl+Shift+N new folder, F5 refresh,
Alt+Left/Right/Up history and parent, F1 help, Ctrl+Q quit.
Every key is rebindable in Preferences (Ctrl+,) or the [keys] table of ~/.config/rot/explorer.toml
and applies while Explorer runs.";

fn main() {
    let mut start = None;
    let argv = standard::argv(std::env::args_os().skip(1));
    if argv.version {
        println!("rot-explorer {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    for a in argv.rest {
        match a.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return;
            }
            _ if !a.as_encoded_bytes().starts_with(b"-") && start.is_none() => start = Some(a),
            _ => {
                eprintln!("rot-explorer: unknown argument {a:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = run(start, argv.preferences) {
        eprintln!("rot-explorer: {e:#}");
        std::process::exit(1);
    }
}

fn run(start: Option<std::ffi::OsString>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, config::MIGRATIONS)?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Explorer", "org.rot.Explorer", 1000, 640),
            app::Explorer::build(ui, loaded, component, start.as_deref(), preferences),
        )
    })?;
    Ok(())
}
