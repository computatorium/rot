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
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-media [--preferences [KEY]] [FILE|URL|FOLDER]...

Video and music player on libmpv.

  FILE|URL|FOLDER  Play these (folders are searched for media, in natural order).
  --preferences [KEY]  Open Preferences, at KEY if given.
  --version        Show the version.
  -h, --help       Show this help.

Keys: Space play or pause, Left and Right seek, Up and Down seek by a minute,
Ctrl+Left and Ctrl+Right previous and next, F11 fullscreen, Ctrl+P picture in picture, M mute,
. and , step a frame, [ and ] speed, L A-B loop, S screenshot, J and Shift+J
cycle subtitles and audio, Ctrl+O open, Ctrl+U open a URL, Ctrl+1..6 pages
(rebindable in media.toml [keys]; see /usr/share/rot/media.toml).";

fn main() {
    let argv = standard::argv(std::env::args_os().skip(1));
    if argv.version {
        println!("rot-media {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let args = argv.text();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
        eprintln!("rot-media: unknown option {o:?}\n\n{USAGE}");
        std::process::exit(2);
    }
    if let Err(e) = run(args, argv.preferences) {
        eprintln!("rot-media: {e:#}");
        std::process::exit(1);
    }
}

fn run(startup: Vec<String>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Media", "org.rot.Media", 1000, 640),
            app::Media::build(ui, loaded, component, startup, preferences),
        )
    })?;
    Ok(())
}
