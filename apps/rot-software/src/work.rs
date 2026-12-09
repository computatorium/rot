//! Background work. Every command runs on a short-lived worker thread and
//! reports through rot-ui's `Waker`; the UI thread never blocks.

use std::collections::BTreeSet;

use rot_core::catalog::Catalog;
use rot_core::news;
use rot_core::pacman::{self, Package, Recorded, Transaction, Update};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::Waker;

use crate::model::{self, Change, Fields};

pub const LOCK_TEXT: &str = "The package database is locked (/var/lib/pacman/db.lck): another \
package manager is running. Wait for it to finish; if none is running, remove the stale lock \
with `sudo rm /var/lib/pacman/db.lck`.";

/// Results of workers, delivered as app messages.
pub enum Msg {
    /// What the window needs before it can show groups: the catalog, the
    /// recorded update check and the platform id.
    Startup {
        catalog: Result<Catalog, String>,
        pending: Result<Option<Recorded>, String>,
        platform: &'static str,
    },
    Pending(Result<Option<Recorded>, String>),
    Inventory(Result<(BTreeSet<String>, BTreeSet<String>), String>),
    Search(String, Result<Vec<Package>, String>),
    Installed(bool, Result<Vec<Fields>, String>),
    Updates(Result<Vec<Update>, String>),
    News(Result<Vec<news::Item>, String>),
    Details(String, Result<Fields, String>),
    Preview(u64, Result<Vec<Change>, String>),
    Line(String),
    TxnDone(Result<(), String>),
    Terminal(String, Result<(), String>),
}

/// Run `f` on a named worker thread; a panic reaches the app as
/// `JobFailed` (the status bar says so) instead of a silent hang.
fn go(w: &Waker, f: impl FnOnce() -> Msg + Send + 'static) {
    if let Err(e) = w.spawn_job("software-job", f) {
        eprintln!("rot-software: cannot start a worker thread: {e}");
    }
}

fn text<T>(r: anyhow::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{e:#}"))
}

/// The recorded update check.
fn pending() -> Result<Option<Recorded>, String> {
    text(Recorded::load(std::path::Path::new(pacman::UPDATES_STATE)))
}

pub fn startup(w: &Waker) {
    go(w, || Msg::Startup {
        catalog: text(Catalog::system()),
        pending: pending(),
        platform: rot_sys::hw::system::current_platform().map_or("pc", |p| p.id()),
    });
}

pub fn load_pending(w: &Waker) {
    go(w, || Msg::Pending(pending()));
}

pub fn inventory(w: &Waker) {
    go(w, || {
        Msg::Inventory(text(
            pacman::installed().and_then(|i| Ok((i, pacman::foreign()?))),
        ))
    });
}

pub fn search(w: &Waker, q: String) {
    go(w, move || {
        let terms: Vec<String> = q.split_whitespace().map(String::from).collect();
        Msg::Search(q, text(pacman::search(&terms)))
    });
}

pub fn installed(w: &Waker, orphans: bool) {
    go(w, move || {
        Msg::Installed(
            orphans,
            text(pacman::installed_info(orphans).map(|t| model::parse_info(&t))),
        )
    });
}

pub fn check_updates(w: &Waker) {
    go(w, || Msg::Updates(text(pacman::pending_updates())));
}

pub fn fetch_news(w: &Waker) {
    go(w, || Msg::News(text(news::unread())));
}

pub fn details(w: &Waker, name: String) {
    go(w, move || {
        let r = pacman::info(&name).map(|t| model::parse_info(&t).into_iter().next());
        let r = match r {
            Ok(Some(f)) => Ok(f),
            Ok(None) => Err(format!("no information for {name}")),
            Err(e) => Err(format!("{e:#}")),
        };
        Msg::Details(name, r)
    });
}

/// The unprivileged preview of `t`.
pub fn preview(w: &Waker, id: u64, t: Transaction, installed: BTreeSet<String>) {
    go(w, move || {
        let r = (|| -> Result<Vec<Change>, String> {
            let out = t.preview().map_err(|e| {
                let s = format!("{e:#}");
                if pacman::lock_error(&s) {
                    LOCK_TEXT.to_string()
                } else {
                    s
                }
            })?;
            let rows = model::parse_preview(&out, matches!(t, Transaction::Remove(_)), &installed);
            if matches!(t, Transaction::Upgrade { .. }) {
                // A fresh private sync copy: what -Syu will really fetch.
                let fresh = pacman::pending_updates().map_err(|e| format!("{e:#}"))?;
                return Ok(model::merge_upgrades(rows, &fresh));
            }
            Ok(rows)
        })();
        Msg::Preview(id, r)
    });
}

/// The confirmed transaction through pkexec; pacman's output streams into
/// the log pane line by line.
pub fn run_transaction(w: &Waker, t: Transaction) {
    let wl = w.clone();
    go(w, move || {
        let r = (|| -> Result<(), String> {
            let argv = model::privileged_argv(&t).map_err(|e| format!("{e:#}"))?;
            let (prog, args) = argv.split_first().ok_or("Empty command.")?;
            let f = Cmd::tool(prog)
                .map_err(|e| format!("{e:#}"))?
                .args(args)
                .env("LC_ALL", "C")
                .stream(&CancelToken::new(), |_, l| {
                    wl.send(Msg::Line(l.to_string()));
                })
                .map_err(|e| format!("{e:#}"))?;
            if f.success() {
                return Ok(());
            }
            let err = f.stderr_str();
            Err(match f.status.code() {
                _ if pacman::lock_error(&err) => LOCK_TEXT.to_string(),
                Some(126) | Some(127) => {
                    "Authorization was cancelled or refused; nothing was changed.".to_string()
                }
                _ => f.describe_failure("pacman"),
            })
        })();
        Msg::TxnDone(r)
    });
}

/// A command in its own terminal window (`<terminal> -e paru -S ...`).
pub fn terminal(w: &Waker, what: String, argv: Vec<String>) {
    go(w, move || {
        let r = (|| -> Result<(), String> {
            let (prog, args) = argv.split_first().ok_or("Empty command.")?;
            let f = Cmd::tool(prog)
                .map_err(|e| format!("{e:#}"))?
                .args(args)
                .capture(&CancelToken::new())
                .map_err(|e| format!("{e:#}"))?;
            if f.success() {
                Ok(())
            } else {
                Err(f.describe_failure(prog))
            }
        })();
        Msg::Terminal(what, r)
    });
}

/// Open a news link in the default browser (detached: the browser
/// outlives this window and is not waited for).
pub fn open_url(link: String) {
    if link.starts_with("https://")
        && let Err(e) = rot_sys::process::Cmd::tool("xdg-open").and_then(|c| c.arg(&link).detach())
    {
        eprintln!("rot-software: {e:#}");
    }
}
