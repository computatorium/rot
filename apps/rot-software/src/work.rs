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

pub enum Msg {
    Startup {
        catalog: Result<Catalog, String>,
        sync: Result<pacman::SyncDb, String>,
        pending: Result<Option<Recorded>, String>,
        platform: &'static str,
    },
    Pending(Result<Option<Recorded>, String>),
    Inventory(Result<(BTreeSet<String>, BTreeSet<String>), String>),
    Search(String, Result<Vec<Package>, String>),
    Installed(bool, Result<Vec<Fields>, String>),
    Updates(Result<Vec<Update>, String>),
    Firmware(Result<Vec<crate::firmware::Update>, String>),
    News(Result<Vec<news::Item>, String>),
    Details(String, Result<Fields, String>),
    Preview(u64, Result<Vec<Change>, String>),
    Line(String),
    TxnDone(Result<(), String>),
    Terminal(String, Result<(), String>),
}

fn go(w: &Waker, f: impl FnOnce() -> Msg + Send + 'static) {
    if let Err(e) = w.spawn_job("software-job", f) {
        eprintln!("rot-software: cannot start a worker thread: {e}");
    }
}

fn text<T>(r: anyhow::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{e:#}"))
}

fn pending() -> Result<Option<Recorded>, String> {
    text(Recorded::load(std::path::Path::new(pacman::UPDATES_STATE)))
}

pub fn startup(w: &Waker) {
    go(w, || Msg::Startup {
        catalog: text(Catalog::system()),
        sync: text(pacman::SyncDb::system()),
        pending: pending(),
        platform: rot_sys::hw::system::current_platform()
            .unwrap_or(rot_sys::hw::system::Platform::Pc)
            .id(),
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
        Msg::Search(q, text(search_all(&terms)))
    });
}

fn search_all(terms: &[String]) -> anyhow::Result<Vec<Package>> {
    let mut found = pacman::search(terms)?;
    if let Ok(paru) = Cmd::tool("paru") {
        let f = paru
            .args(["-Ssa", "--"])
            .args(terms)
            .env("LC_ALL", "C")
            .capture(&CancelToken::new())?;
        if f.success() {
            found.extend(
                pacman::parse_search(&f.stdout_str())
                    .into_iter()
                    .filter(|p| p.repo == model::AUR_REPO),
            );
        }
    }
    found.extend(crate::flatpak::search(terms)?);
    Ok(found)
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

pub fn check_firmware(w: &Waker) {
    go(w, || Msg::Firmware(crate::firmware::pending()));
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
                let fresh = pacman::pending_updates().map_err(|e| format!("{e:#}"))?;
                return Ok(model::merge_upgrades(rows, &fresh));
            }
            Ok(rows)
        })();
        Msg::Preview(id, r)
    });
}

pub fn run_transaction(w: &Waker, t: Transaction, cancel: CancelToken) {
    let wl = w.clone();
    go(w, move || {
        let r = (|| -> Result<(), String> {
            let argv = model::privileged_argv(&t).map_err(|e| format!("{e:#}"))?;
            let (prog, args) = argv.split_first().ok_or("Empty command.")?;
            let f = Cmd::tool(prog)
                .map_err(|e| format!("{e:#}"))?
                .args(args)
                .env("LC_ALL", "C")
                .stream(&cancel, |_, l| {
                    wl.send(Msg::Line(l.to_string()));
                })
                .map_err(|e| format!("{e:#}"))?;
            if f.success() {
                return Ok(());
            }
            let err = f.stderr_str();
            Err(match f.status.code() {
                _ if cancel.is_cancelled() => {
                    "Authorization was cancelled; nothing was changed.".to_string()
                }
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

pub fn open_url(link: String) {
    if link.starts_with("https://")
        && let Err(e) =
            rot_sys::process::Cmd::tool("xdg-open").and_then(|c| c.arg(&link).detach_app())
    {
        eprintln!("rot-software: {e:#}");
    }
}
