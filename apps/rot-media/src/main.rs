mod app;
mod config;
mod library;
mod menus;
mod models;
mod mpris;
mod open;
mod player;
#[allow(
    unsafe_code,
    reason = "EGL and wl_egl_window calls on the compositor surface"
)]
mod video;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-media [FILE|URL|FOLDER]...

Video and music player on libmpv.

  FILE|URL|FOLDER  Play these (folders are searched for media, in natural order).
  -h, --help       Show this help.

Keys: Space play or pause, Left and Right seek, Up and Down seek by a minute,
Ctrl+Left and Ctrl+Right previous and next, F11 fullscreen, M mute,
. and , step a frame, [ and ] speed, L A-B loop, S screenshot, J and Shift+J
cycle subtitles and audio, Ctrl+O open, Ctrl+U open a URL, Ctrl+1..6 pages
(rebindable in media.toml [keys]; see /usr/share/rot/media.toml).";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
        eprintln!("rot-media: unknown option {o:?}\n\n{USAGE}");
        std::process::exit(2);
    }
    if let Err(e) = run(args) {
        eprintln!("rot-media: {e:#}");
        std::process::exit(1);
    }
}

fn run(startup: Vec<String>) -> Result<()> {
    let (cfg, problem) = rot_ui::load_config(config::load, None);
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let mut ui = Ui::new(&tokens);
    let app = app::Media::build(&mut ui, cfg, problem, startup);
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Media", "org.rot.Media", 1000, 640),
        ui,
        app,
    )?;
    Ok(())
}
