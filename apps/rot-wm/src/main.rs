//! rot-wm: Rot's Wayland compositor.
//!
//! A thin Smithay shell around `rot-layout`: Smithay speaks the protocols
//! and drives the hardware, `rot-layout` decides where every window goes.
//! See `docs/ARCHITECTURE.md` ("Compositor").

mod backend;
mod capture;
mod cursor;
mod edid;
mod focus;
mod gamma;
mod handlers;
mod idle;
mod input;
mod ipc;
mod logind;
mod outman;

mod protocols;
mod render;
mod screencopy;
mod server;
mod session;
mod spawn;
mod state;
mod tearing;
mod theme;
mod titles;
mod toplevels;
mod wm;
mod workspaces;
mod xwayland;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{EventLoop, Interest, Mode, PostAction};
use smithay::reexports::wayland_server::Display;
use smithay::wayland::socket::ListeningSocketSource;
use tracing::{error, info, warn};

use rot_wm::{action, config};

use crate::config::{Paths, Validated};
use crate::state::Rot;

#[derive(Parser)]
#[command(name = "rot-wm", version, about = "Rot's Wayland compositor")]
struct Cli {
    /// Run in a window on the current Wayland/X11 session (development).
    #[arg(long)]
    nested: bool,
    /// Use this file instead of ~/.config/rot/wm.toml as the user layer.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Talk to the running compositor: an action (`view 2`), a query
    /// (`windows`, `tags`, `outputs`, `version`), `subscribe [events…]`,
    /// or a raw JSON request.
    Msg {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        args: Vec<String>,
    },
    /// Validate the configuration layers and exit.
    CheckConfig,
    /// Print the built-in defaults (the lowest configuration layer).
    PrintDefaults,
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("ROT_WM_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("info,smithay=warn"));
    // stderr goes to the journal in a session; it adds timestamps itself.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .without_time()
        .init();
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let result = match cli.cmd {
        Some(Cmd::Msg { args }) => ipc::run_client(&args),
        Some(Cmd::CheckConfig) => check_config(cli.config),
        Some(Cmd::PrintDefaults) => {
            print!("{}", config::DEFAULTS);
            Ok(())
        }
        None => {
            init_logging();
            run(cli.nested, cli.config)
        }
    };
    rot_core::cli::finish("rot-wm", result)
}

fn check_config(user: Option<PathBuf>) -> Result<()> {
    match Paths::standard(user).load() {
        Ok(v) => {
            println!(
                "ok: {} bindings, {} rules, {} output entries, {} tags",
                v.bindings.len(),
                v.raw.rule.len(),
                v.outputs.len(),
                v.tag_count()
            );
            Ok(())
        }
        Err(e) => rot_core::diagnosed!("{}", e.join("\n")),
    }
}

fn run(nested: bool, user_config: Option<PathBuf>) -> Result<()> {
    let paths = Paths::standard(user_config);
    let config = paths.load().unwrap_or_else(|errs| {
        for e in &errs {
            error!("config: {e}");
        }
        warn!("starting with the built-in defaults");
        Validated::defaults()
    });

    let mut event_loop: EventLoop<'static, Rot> = EventLoop::try_new().context("event loop")?;
    let display: Display<Rot> = Display::new().context("wayland display")?;
    let dh = display.handle();

    enum Init {
        Udev(smithay::backend::session::libseat::LibSeatSessionNotifier),
        Winit(Box<smithay::backend::winit::WinitEventLoop>),
    }
    let (backend, init) = if nested {
        let (b, ev) = backend::winit::create().context("nested backend")?;
        (b, Init::Winit(Box::new(ev)))
    } else {
        let (b, n) =
            backend::udev::create().context("DRM backend (use --nested inside another session)")?;
        (b, Init::Udev(n))
    };

    let socket = ListeningSocketSource::new_auto().context("wayland socket")?;
    let socket_name = socket.socket_name().to_string_lossy().into_owned();
    event_loop
        .handle()
        .insert_source(socket, |stream, _, rot| {
            if let Err(e) = rot
                .c
                .dh
                .insert_client(stream, Arc::new(state::ClientState::default()))
            {
                warn!(error = %e, "adding client");
            }
        })
        .map_err(|e| anyhow!("{e}"))?;
    event_loop
        .handle()
        .insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, rot| {
                // SAFETY: the display is never dropped while the source exists.
                #[expect(
                    unsafe_code,
                    reason = "calloop requires an unsafe borrow of the Wayland display source"
                )]
                let dispatched = unsafe { display.get_mut().dispatch_clients(rot) };
                if let Err(e) = dispatched {
                    warn!(error = %e, "dispatching clients");
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| anyhow!("{e}"))?;

    let mut rot = Rot::new(
        backend,
        dh,
        event_loop.handle(),
        event_loop.get_signal(),
        socket_name.clone(),
        config,
        paths,
        nested,
    );

    let ipc_path = rot_sys::fsutil::xdg_runtime_dir().map(|d| ipc::socket_path(&d, &socket_name));
    match &ipc_path {
        Some(p) => {
            if let Err(e) = server::start(&mut rot, p) {
                warn!("{e:#}; IPC disabled");
            }
        }
        None => warn!("XDG_RUNTIME_DIR is not set; IPC disabled"),
    }
    rot.update_child_env();

    use smithay::reexports::calloop::signals::{Signal, Signals};
    let signals = Signals::new(&[
        Signal::SIGCHLD,
        Signal::SIGHUP,
        Signal::SIGTERM,
        Signal::SIGINT,
    ])
    .map_err(|e| anyhow!("signals: {e}"))?;
    event_loop
        .handle()
        .insert_source(signals, |ev, _, rot| match ev.signal() {
            Signal::SIGCHLD => {
                for pid in rot_sys::process::reap_exited() {
                    rot.child_exited(pid);
                }
            }
            Signal::SIGHUP => {
                info!("SIGHUP: reloading configuration");
                if let Err(e) = rot.reload() {
                    warn!("{e}");
                }
            }
            _ => {
                info!("terminating on signal");
                rot.c.exiting = true;
                rot.c.signal.stop();
            }
        })
        .map_err(|e| anyhow!("{e}"))?;

    match init {
        Init::Udev(n) => backend::udev::init(&mut rot, &event_loop, n)?,
        Init::Winit(ev) => backend::winit::init(&mut rot, &event_loop, *ev)?,
    }

    rot.session_start();
    info!(wayland_display = %socket_name, nested, "rot-wm running");
    let result = event_loop.run(None, &mut rot, |rot| rot.refresh());

    rot.c.exiting = true;
    if let Some(p) = &rot.c.ipc_path {
        let _ = std::fs::remove_file(p);
    }
    result.map_err(|e| anyhow!("event loop: {e}"))
}
