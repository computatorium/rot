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
mod fmt;
mod mime;
mod model;
mod open;
mod ops;
mod places;
mod props;
mod trash;
mod watch;
mod widgets;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

const USAGE: &str = "\
Usage: rot-explorer [FOLDER | FILE | trash:]

Browse, open, copy, move, trash and delete files.

  FOLDER          Open this folder (a file opens its folder with the file selected).
  trash:          Open the Trash.
  -h, --help      Show this help.

Keys: Ctrl+L location, Ctrl+H hidden files, Ctrl+C/X/V copy/cut/paste,
F2 rename, Delete to Trash, Shift+Delete delete, Ctrl+Shift+N new folder,
F5 refresh, Alt+Left/Right/Up history and parent, Ctrl+Q quit
(rebindable in explorer.toml).";

fn main() {
    let mut start = None;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            s if !s.starts_with('-') && start.is_none() => start = Some(s.to_string()),
            o => {
                eprintln!("rot-explorer: unknown argument {o:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = run(start) {
        eprintln!("rot-explorer: {e:#}");
        std::process::exit(1);
    }
}

fn run(start: Option<String>) -> Result<()> {
    let cfg = config::load()?;
    // ROT-GAP(ui-table-click): the table cannot activate on one click.
    if cfg.explorer.single_click {
        eprintln!(
            "rot-explorer: explorer.single_click is not available yet (rot-ui's Table cannot activate on one click); two clicks open items"
        );
    }
    let tokens = rot_ui::theme::load_tokens_or_builtin();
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
