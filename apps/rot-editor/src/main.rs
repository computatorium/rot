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
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-editor [--preferences [KEY]] [FILE[:LINE[:COL]] | +LINE FILE]...

A text and code editor with tabs, split views, find and replace with regular
expressions, syntax colours, encodings and line endings, and sessions.

  FILE            Open this file (created on first save if it does not exist).
  FILE:LINE:COL   Open the file and put the caret there.
  +LINE FILE      Open the file at that line.
  --preferences [KEY]  Open Preferences, at KEY if given.
  --version       Show the version.
  -h, --help      Show this help.

Keys: Ctrl+N new, Ctrl+O open, Ctrl+S save, Ctrl+W close tab, Ctrl+F find,
Ctrl+H replace, F3 next match, Ctrl+Shift+F find in files, Ctrl+G go to line,
Ctrl+/ comment, Ctrl+D duplicate line, Ctrl+Shift+K delete line, Alt+Up and
Alt+Down move lines, Ctrl+Space complete, F8 split, F9 side panel, Alt+Z wrap,
Ctrl+= and Ctrl+- zoom, Ctrl+, preferences (all rebindable in editor.toml
[keys]; see /usr/share/rot/editor.toml).

Settings are in Preferences (Ctrl+,) and ~/.config/rot/editor.toml; per-language settings are
[[languages]] tables. .editorconfig files are honoured.";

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
    let argv = standard::argv(std::env::args_os().skip(1));
    if argv.version {
        println!("rot-editor {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let args = argv.text();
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
    if let Err(e) = run(targets, argv.preferences) {
        eprintln!("rot-editor: {e:#}");
        std::process::exit(1);
    }
}

fn run(targets: Vec<app::Target>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Editor", "org.rot.Editor", 1000, 680),
            app::Editor::build(ui, loaded, component, targets, preferences),
        )
    })?;
    Ok(())
}
