//! After installation: `--remove-layer` (an installed system back to plain
//! Arch) and `--uninstall` (remove an installation from the live medium by
//! its receipt). Both show exactly what changes, ask for a typed
//! confirmation and run their steps through `rot_storage::run_steps` with a
//! JSON-lines log, like the installation itself.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use rot_install::layer;
use rot_storage::remove::{self, EfiEntry, Removal};
use rot_storage::textlog::TextLog;
use rot_core::cli;
use rot_storage::{
    DiscoverOptions, Executor, Receipt, Snapshot, Step, StepInput, SystemRunner, run_steps,
};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;

/// What every maintenance command shares.
pub struct Opts {
    pub dry_run: bool,
    pub yes: bool,
    pub log: PathBuf,
}

/// UTC time stamp for backup and subvolume names: `20261209T101112`.
pub fn stamp() -> String {
    crate::engine::now_utc().replace(['-', ':', 'Z'], "")
}

/// Ask for the typed `word` unless `yes`; false (after saying that nothing
/// changed) when it did not match.
pub fn confirm(word: &str, yes: bool) -> Result<bool> {
    eprintln!();
    let ok = cli::confirm_word(word, yes)?;
    if !ok {
        cli::declined();
    }
    Ok(ok)
}

/// Print one phase: its title, each step as `[n/N] what` with its command,
/// and the contents of the files it writes.
pub fn show_phase(phase: &str, steps: &[Step]) {
    eprintln!("\n{phase}");
    for (i, s) in steps.iter().enumerate() {
        eprintln!(
            "{}",
            cli::format_step(i + 1, steps.len(), &s.label, &s.display())
        );
        if let StepInput::Text(t) = &s.input {
            for l in t.lines() {
                eprintln!("        | {l}");
            }
        }
    }
}

/// Run one phase; a dry run prints the steps instead.
fn run_phase(o: &Opts, phase: &str, steps: &[Step]) -> Result<()> {
    if o.dry_run {
        show_phase(phase, steps);
        cli::dry_run_done();
        return Ok(());
    }
    let mut log = TextLog::open(Some(&o.log))?;
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    let mut ex = Executor::new(&SystemRunner, &mut log);
    ex.cancel = cancel;
    run_steps(phase, steps, &ex)?;
    Ok(())
}

// ── layer removal ───────────────────────────────────────────────────────────

pub fn remove_layer(o: &Opts) -> Result<()> {
    if !o.dry_run && !rot_sys::tools::is_root() {
        rot_core::usage!(
            "removing the Rot layer needs root (sudo rot-install --remove-layer); nothing was changed"
        );
    }
    let facts = layer::Facts::read()?;
    let plan = layer::plan(&facts, &stamp())?;
    for l in &plan.lines {
        eprintln!("{l}");
    }
    // pacman's own answer: exactly what -Rs removes, or why it cannot.
    let mut args = vec!["-Rs", "--print", "--print-format", "%n %v", "--"];
    args.extend(plan.packages.iter().map(String::as_str));
    let preview = Cmd::tool("pacman")?
        .args(&args)
        .capture(&CancelToken::new())?;
    if !preview.success() {
        bail!(
            "pacman cannot remove Rot's packages: {}\nNothing was changed.",
            preview.stderr_str().trim()
        );
    }
    eprintln!("\npacman will remove:");
    for l in preview.stdout_str().lines() {
        eprintln!("  {l}");
    }
    if !o.dry_run && !confirm("remove", o.yes)? {
        return Ok(());
    }
    run_phase(o, "remove-layer", &plan.steps)?;
    if !o.dry_run {
        eprintln!(
            "\nThis is now a plain Arch Linux system. Backups of changed files end in .rot-removed-*; the log is {}.",
            o.log.display()
        );
    }
    Ok(())
}

// ── full removal from the live medium ───────────────────────────────────────

fn snapshot() -> Result<Snapshot> {
    rot_storage::discover(
        DiscoverOptions {
            inspect: rot_sys::tools::is_root(),
            ..DiscoverOptions::default()
        },
        &CancelToken::new(),
    )
}

fn efi_entries(snap: &Snapshot) -> Result<Vec<EfiEntry>> {
    if snap.firmware != rot_storage::Firmware::Uefi {
        return Ok(Vec::new());
    }
    let out = Cmd::tool("efibootmgr")?
        .run_checked(&CancelToken::new(), "reading the firmware boot entries")?;
    Ok(remove::parse_efibootmgr(&out.stdout_str()))
}

fn passphrase(device: &str) -> Result<Secret> {
    if let Ok(v) = std::env::var("ROT_INSTALL_LUKS_PASSPHRASE") {
        return Ok(Secret::new(v));
    }
    crate::prompt_hidden(&format!("Passphrase of {device}: "))
}

/// The receipt: the given file, or the one on Rot's root partition.
fn find_receipt(snap: &Snapshot, given: Option<&Path>) -> Result<Receipt> {
    if let Some(p) = given {
        return Receipt::load(p);
    }
    if !rot_sys::tools::is_root() {
        rot_core::usage!("reading the receipt from the disk needs root; or pass --receipt <file>");
    }
    let candidates = remove::root_candidates(snap);
    if candidates.is_empty() {
        bail!(
            "No partition named \"rot\" was found. If Rot was installed into prepared partitions, mount its root read-only and pass --receipt <root>/var/lib/rot/receipt.toml."
        );
    }
    let mut found = Vec::new();
    for p in candidates {
        let pass = if p.fstype.as_deref() == Some("crypto_LUKS") {
            Some(passphrase(&p.path)?)
        } else {
            None
        };
        match remove::read_receipt(p, pass.as_ref(), &CancelToken::new()) {
            Ok(r) => found.push((p.path.clone(), r)),
            Err(e) => eprintln!("{}: no receipt read ({e:#})", p.path),
        }
    }
    match found.len() {
        0 => bail!("No receipt could be read; pass --receipt <file>."),
        1 => {
            let (path, r) = found.remove(0);
            eprintln!("Receipt read from {path}.");
            Ok(r)
        }
        _ => bail!(
            "Several Rot installations were found ({}); pass --receipt <file> for the one to remove.",
            found
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub fn uninstall(o: &Opts, receipt: Option<&Path>) -> Result<()> {
    if !o.dry_run && !rot_sys::tools::is_root() {
        rot_core::usage!("removing an installation needs root; nothing was changed");
    }
    let snap = snapshot()?;
    let receipt = find_receipt(&snap, receipt)?;
    let removal: Removal =
        remove::plan_removal(&receipt, &snap, &efi_entries(&snap)?).map_err(|r| anyhow!("{r}"))?;
    for l in removal.describe() {
        eprintln!("{l}");
    }
    let digest = removal.digest();
    eprintln!("Plan digest: {}", &digest[..12]);
    if !o.dry_run {
        if !confirm("remove", o.yes)? {
            return Ok(());
        }
        // Immediately before the first step: the same plan on a fresh view.
        let fresh = snapshot()?;
        remove::revalidate_removal(&removal, &digest, &fresh, &efi_entries(&fresh)?)
            .map_err(|r| anyhow!("{r}"))?;
    }
    run_phase(o, "uninstall", &removal.steps())?;
    if !o.dry_run {
        eprintln!("\nRot is removed. The log is {}.", o.log.display());
    }
    Ok(())
}
