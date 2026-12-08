pub mod alongside;
pub mod app;
pub mod catalog;
pub mod config;
pub mod console;
pub mod event;
pub mod exec;
pub mod hardware;
pub mod ids;
pub mod input;
pub mod lists;
pub mod log;
pub mod model;
pub mod network;
pub mod origin;
pub mod palettes;
pub mod preflight;
pub mod probe;
pub mod selection;
pub mod settings;
pub mod state;
pub mod storage;
pub mod ui;
pub mod units;

use std::io::{IsTerminal, Write, stdout};
use std::path::PathBuf;
use std::sync::mpsc;

use anyhow::{Context, Result, bail};
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::Rect;

use crate::common::cancel::CancelToken;
use crate::common::process::Cmd;
use crate::common::tools;
use crate::install::app::{App, Request};
use crate::install::catalog::Catalog;
use crate::install::event::{AppEvent, Input};
use crate::install::exec::{Job, Worker};
use crate::install::log::Log;
use crate::install::ui::theme::{Theme, Tone};

pub use crate::install::probe::RunMode;

pub struct Options {
    pub plain: bool,
    pub catalog: PathBuf,
    pub palettes: PathBuf,
    pub log: PathBuf,
    pub dry_run: bool,
    pub run_mode: RunMode,
}

/// How the installer ended without an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Rot was installed, or on a first start, configured.
    Done,
    /// The user left before anything was written.
    Quit,
}

pub fn run(opts: Options) -> Result<Outcome> {
    if !std::io::stdin().is_terminal() || !stdout().is_terminal() {
        bail!("rot-install needs an interactive terminal on standard input and output");
    }
    let catalog = Catalog::load(&opts.catalog)
        .with_context(|| format!("loading the catalog {}", opts.catalog.display()))?;
    let log = Log::open(&opts.log)?;
    log.line(&format!(
        "catalog {} (release {}), dry run: {}, {:?}",
        opts.catalog.display(),
        catalog.release.version,
        opts.dry_run,
        opts.run_mode
    ));
    if opts.run_mode != RunMode::Live && !tools::is_root() && !opts.dry_run {
        bail!("rot-install --in-place and --firstboot must run as root");
    }
    let palettes = palettes::load(&opts.palettes)
        .with_context(|| format!("reading {}", opts.palettes.display()))?;
    event::shield_signals()?;

    let (tx, rx) = mpsc::channel::<AppEvent>();
    let worker = Worker::spawn(tx.clone(), log.clone())?;
    let th = Theme::detect(opts.plain);

    let mut terminal = ratatui::try_init().context("setting up the terminal")?;
    let result = (|| -> Result<Outcome> {
        execute!(stdout(), EnableBracketedPaste)?;
        terminal.hide_cursor()?;
        let mut input = Input::spawn(tx.clone())?;
        let mut app = App::new(
            th,
            opts.dry_run,
            opts.run_mode,
            catalog,
            palettes,
            worker,
            log.clone(),
        );
        main_loop(&mut terminal, &mut input, &mut app, &rx)?;
        Ok(if app.install.finished {
            Outcome::Done
        } else {
            Outcome::Quit
        })
    })();
    let _ = execute!(stdout(), DisableBracketedPaste);
    let _ = terminal.show_cursor();
    let _ = ratatui::try_restore();
    if let Err(e) = &result {
        log.line(&format!("rot-install failed: {e:#}"));
    }
    println!("The installer log is at {}.", log.path().display());
    result
}

fn main_loop(
    terminal: &mut DefaultTerminal,
    input: &mut Input,
    app: &mut App,
    rx: &mpsc::Receiver<AppEvent>,
) -> Result<()> {
    loop {
        terminal.draw(|f| ui::draw(f, app))?;
        let ev = rx.recv().context("the event channel closed")?;
        app.handle(ev);
        while app.request.is_none() && !app.quit {
            match rx.try_recv() {
                Ok(ev) => app.handle(ev),
                Err(_) => break,
            }
        }
        if let Some(req) = app.request.take() {
            escape(terminal, input, app, req)?;
        }
        if app.quit {
            return Ok(());
        }
    }
}

/// Become the terminal's foreground process group again in case a child left it elsewhere.
fn reclaim_terminal() {
    // SAFETY: libc calls on the controlling terminal; SIGTTOU is ignored around tcsetpgrp.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        let mut ign: libc::sigaction = std::mem::zeroed();
        ign.sa_sigaction = libc::SIG_IGN;
        libc::sigemptyset(&mut ign.sa_mask);
        libc::sigaction(libc::SIGTTOU, &ign, &mut old);
        libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpgrp());
        libc::sigaction(libc::SIGTTOU, &old, std::ptr::null_mut());
    }
}

fn escape(
    terminal: &mut DefaultTerminal,
    input: &mut Input,
    app: &mut App,
    req: Request,
) -> Result<()> {
    input.pause()?;
    terminal.show_cursor()?;
    execute!(stdout(), DisableBracketedPaste, LeaveAlternateScreen)?;
    disable_raw_mode()?;

    let outcome: Result<()> = (|| {
        let mut out = stdout();
        match req {
            Request::Shell => {
                let shell = std::env::var_os("SHELL")
                    .map(PathBuf::from)
                    .filter(|p| tools::find(&p.to_string_lossy()).is_some())
                    .or_else(|| tools::find("bash"))
                    .context("no shell was found")?;
                writeln!(out)?;
                writeln!(out, "Type exit to return to rot-install.")?;
                if app.install.running {
                    writeln!(out, "The installation continues in the background.")?;
                }
                writeln!(out, "The installer log is {}.", app.log.path().display())?;
                writeln!(out)?;
                out.flush()?;
                app.log.line(&format!("shell {} started", shell.display()));
                Cmd::path(shell)
                    .env("ROT_INSTALL_SHELL", "1")
                    .interactive()
                    .run_attached(&CancelToken::new())?;
            }
            Request::Nmtui => {
                app.log.line("nmtui started");
                Cmd::tool("nmtui")?
                    .interactive()
                    .run_attached(&CancelToken::new())?;
            }
        }
        Ok(())
    })();

    reclaim_terminal();
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    terminal.hide_cursor()?;
    let size = terminal.size()?;
    terminal.resize(Rect::new(0, 0, size.width, size.height))?;
    input.resume()?;

    if let Err(e) = outcome {
        app.overlay = Some(app::Overlay::Message(app::Message {
            title: "Could not start the program".into(),
            body: format!("{e:#}"),
            tone: Tone::Bad,
        }));
    }
    if !app.install.running && app.busy.is_none() {
        app.worker.submit(Job::Network);
    }
    Ok(())
}
