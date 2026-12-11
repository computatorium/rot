mod access;
mod backend;
mod capture;
mod cursor;
mod edid;
mod focus;
mod gamma;
mod guard;
mod handlers;
mod idle;
mod input;
mod ipc;
mod lid;
mod logind;
mod nightlight;
mod outman;
mod places;

mod protocols;
mod render;
mod screencopy;
mod server;
mod session;
mod shellui;
mod spawn;
mod state;
mod tearing;
mod theme;
mod titles;
mod toplevels;
mod wallpaper;
mod wm;
mod workspaces;
mod xwayland;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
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
    #[arg(long)]
    nested: bool,

    #[arg(long, value_name = "FILE", conflicts_with = "greeter")]
    config: Option<PathBuf>,

    #[arg(
        long,
        num_args = 1..,
        allow_hyphen_values = true,
        value_name = "COMMAND"
    )]
    greeter: Option<Vec<String>>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    Msg {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        args: Vec<String>,
    },

    CheckConfig,

    PrintDefaults,
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("ROT_WM_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("info,smithay=warn"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .without_time()
        .init();
}

fn main() -> std::process::ExitCode {
    rot_sys::secret::harden_process();
    let cli = Cli::parse();
    let result = match cli.cmd {
        Some(Cmd::Msg { args }) => ipc::run_client(&args),
        Some(Cmd::CheckConfig) => check_config(cli.config),
        Some(Cmd::PrintDefaults) => config::defaults_text().map(|t| print!("{t}")),
        None => {
            init_logging();
            let paths = match cli.greeter {
                Some(command) => {
                    guard::begin_greeter(&command);
                    Paths::greeter(command)
                }
                None => Paths::standard(cli.config),
            };
            run(cli.nested, paths).map_err(|e| guard::retry_in_software(&e).unwrap_or(e))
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
                v.rules.len(),
                v.outputs.len(),
                v.tag_count()
            );
            Ok(())
        }
        Err(e) => rot_core::diagnosed!("{}", e.join("\n")),
    }
}

fn run(nested: bool, paths: Paths) -> Result<()> {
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
            let exe = protocols::peer_exe(&stream);
            let trusted = protocols::is_trusted_exe(
                exe.as_deref(),
                &rot.c.config.raw.privacy.trusted_clients,
            );
            let program = exe
                .as_deref()
                .and_then(|e| e.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let locker = rot.c.lock.locker_pid().is_some()
                && protocols::peer_pid(&stream) == rot.c.lock.locker_pid();
            let protected = protocols::is_protected_peer(&stream);
            let client = state::ClientState {
                trusted,
                locker,
                protected,
                program,
                ..state::ClientState::default()
            };
            if let Err(e) = rot.c.dh.insert_client(stream, Arc::new(client)) {
                warn!(error = %e, "adding client");
            }
        })
        .map_err(|e| anyhow!("{e}"))?;
    event_loop
        .handle()
        .insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, rot| {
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

    rot_sys::process::adopt_orphans();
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
                for exited in rot_sys::process::reap_exited() {
                    rot.child_exited(exited);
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

    match rot_core::watch::ConfigWatcher::new(rot_core::watch::config_dirs()) {
        Ok(mut watcher) => match watcher.fd().try_clone_to_owned() {
            Ok(fd) => {
                let source = Generic::new(fd, Interest::READ, Mode::Level);
                event_loop
                    .handle()
                    .insert_source(source, move |_, _, rot| {
                        if !watcher.drain().is_empty()
                            && let Err(e) = rot.reload()
                        {
                            warn!("{e}");
                        }
                        Ok(PostAction::Continue)
                    })
                    .map_err(|e| anyhow!("{e}"))?;
            }
            Err(e) => warn!(error = %e, "configuration changes are not watched"),
        },
        Err(e) => warn!(error = %e, "configuration changes are not watched"),
    }

    match init {
        Init::Udev(n) => backend::udev::init(&mut rot, &event_loop, n)?,
        Init::Winit(ev) => backend::winit::init(&mut rot, &event_loop, *ev)?,
    }

    rot.session_start();
    info!(wayland_display = %socket_name, nested, "rot-wm running");
    let result = event_loop.run(None, &mut rot, |rot| rot.refresh());

    rot.c.exiting = true;
    rot.session_end();
    if let Some(p) = &rot.c.ipc_path {
        let _ = std::fs::remove_file(p);
    }
    result.map_err(|e| anyhow!("event loop: {e}"))?;
    if rot.c.config_paths.greeter.is_some() {
        if rot.c.startup.greeter_failed {
            bail!("the greeter exited abnormally");
        }
        guard::greeter_succeeded();
    }
    Ok(())
}
