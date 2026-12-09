//! Rot Explorer: the file manager.
//!
//! Preferences live in `explorer.toml` (see "Settings placement" in
//! docs/ARCHITECTURE.md). Explorer changes files only when the user asks:
//! copy, move, rename, create, Trash, restore and delete, each on a worker
//! thread with progress and cancellation.

mod app;
mod clipboard;
mod config;
mod dialogs;
use rot_desktop::mime;
mod model;
mod ops;
mod places;
mod props;
mod watch;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

const USAGE: &str = "\
Usage: rot-explorer [FOLDER | FILE | trash:]

Browse, open, copy, move, trash and delete files.

  FOLDER          Open this folder (a file opens its folder with the file selected).
  trash:          Open the Trash.
  -h, --help      Show this help.

Keys: Ctrl+L location, Ctrl+F filter by name, Ctrl+H hidden files,
Ctrl+1/2 details or icon view, Ctrl+C/X/V copy/cut/paste, F2 rename,
Delete to Trash, Shift+Delete delete, Ctrl+Shift+N new folder, F5 refresh,
Alt+Left/Right/Up history and parent, F1 help, Ctrl+Q quit.
Every key is rebindable in the [keys] table of ~/.config/rot/explorer.toml
and applies while Explorer runs.";

fn main() {
    let mut start = None;
    for a in std::env::args_os().skip(1) {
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
    if let Err(e) = run(start) {
        eprintln!("rot-explorer: {e:#}");
        std::process::exit(1);
    }
}

fn run(start: Option<std::ffi::OsString>) -> Result<()> {
    // ui-thread-io: local config
    let cfg = config::load()?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let mut ui = Ui::new(&tokens);
    let app = app::Explorer::build(&mut ui, cfg, start.as_deref());
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Explorer", "org.rot.Explorer", 1000, 640),
        ui,
        app,
    )?;
    Ok(())
}
