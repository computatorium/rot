mod app;
mod chrome;
mod config;
mod dialogs;
mod docs;
mod edit;
mod editorconfig;
mod encoding;
mod file;
mod files;
mod page;
mod search;
mod session;
mod syntax;
mod watch;
mod words;

use std::path::PathBuf;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-editor [FILE[:LINE[:COL]] | +LINE FILE]...

A text and code editor with tabs, split views, find and replace with regular
expressions, syntax colours, encodings and line endings, and sessions.

  FILE            Open this file (created on first save if it does not exist).
  FILE:LINE:COL   Open the file and put the caret there.
  +LINE FILE      Open the file at that line.
  -h, --help      Show this help.

Keys: Ctrl+N new, Ctrl+O open, Ctrl+S save, Ctrl+W close tab, Ctrl+F find,
Ctrl+H replace, F3 next match, Ctrl+Shift+F find in files, Ctrl+G go to line,
Ctrl+/ comment, Ctrl+D duplicate line, Ctrl+Shift+K delete line, Alt+Up and
Alt+Down move lines, Ctrl+Space complete, F8 split, F9 side panel, Alt+Z wrap,
Ctrl+= and Ctrl+- zoom, Ctrl+, preferences (all rebindable in editor.toml
[keys]; see /usr/share/rot/editor.toml).

Settings are in ~/.config/rot/editor.toml; per-language settings are
[languages.<name in lowercase>]. .editorconfig files are honoured.";

fn split_position(arg: &str) -> app::Target {
    let whole = PathBuf::from(arg);
    if whole.exists() {
        return app::Target {
            path: whole,
            ..app::Target::default()
        };
    }
    let mut parts: Vec<&str> = arg.rsplitn(3, ':').collect();
    parts.reverse();
    let nums: Vec<usize> = parts
        .iter()
        .skip(1)
        .map_while(|p| p.parse::<usize>().ok())
        .collect();
    let (path, line, col) = match (parts.as_slice(), nums.as_slice()) {
        ([p, _, _], [l, c]) => (*p, Some(*l), Some(*c)),
        ([p, _], [l]) => (*p, Some(*l), None),
        _ => (arg, None, None),
    };
    app::Target {
        path: PathBuf::from(path),
        line,
        col,
        top: None,
    }
}

fn parse(args: &[String]) -> Result<Vec<app::Target>, String> {
    let mut out = Vec::new();
    let mut line = None;
    for a in args {
        if let Some(n) = a.strip_prefix('+').and_then(|n| n.parse::<usize>().ok()) {
            line = Some(n);
        } else if a.starts_with('-') && a.len() > 1 {
            return Err(format!("unknown option {a:?}"));
        } else {
            let mut t = split_position(a);
            if t.line.is_none() {
                t.line = line.take();
            }
            out.push(t);
        }
    }
    Ok(out)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    let targets = match parse(&args) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("rot-editor: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(targets) {
        eprintln!("rot-editor: {e:#}");
        std::process::exit(1);
    }
}

fn run(targets: Vec<app::Target>) -> Result<()> {
    let (cfg, problem) = rot_ui::load_config(config::load, None);
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let mut ui = Ui::new(&tokens);
    let editor = app::Editor::build(&mut ui, cfg, problem, targets);
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Editor", "org.rot.Editor", 1000, 680),
        ui,
        editor,
    )?;
    Ok(())
}
