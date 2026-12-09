//! After installation: `--remove-layer` (an installed system back to plain
//! Arch) and `--uninstall` (remove an installation from the live medium by
//! its receipt). Both show exactly what changes, ask for a typed
//! confirmation and run their steps through `rot_storage::run_steps` with a
//! JSON-lines log, like the installation itself.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use rot_install::layer;
use rot_storage::remove::{self, EfiEntry, Removal};
use rot_storage::{DiscoverOptions, Executor, Receipt, Snapshot, Step, SystemRunner, run_steps};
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

/// Ask for `word` on the terminal unless `yes`.
pub fn confirm(word: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    print!("\nType `{word}` to continue: ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    if line.trim() != word {
        bail!("not confirmed; nothing was changed");
    }
    Ok(())
}

/// The JSON-lines log: appended to the log file, events printed.
struct Log {
    file: Option<File>,
    buf: Vec<u8>,
}

impl Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if let Some(f) = &mut self.file {
            f.write_all(b)?;
        }
        self.buf.extend_from_slice(b);
        while let Some(n) = self.buf.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=n).collect();
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&line) {
                crate::print_event(&v);
            }
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.as_mut().map_or(Ok(()), File::flush)
    }
}

fn open_log(o: &Opts) -> Result<Log> {
    let file = if o.dry_run {
        None
    } else {
        if let Some(d) = o.log.parent() {
            std::fs::create_dir_all(d)?;
        }
        Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&o.log)
                .with_context(|| format!("opening {}", o.log.display()))?,
        )
    };
    Ok(Log {
        file,
        buf: Vec::new(),
    })
}

/// Run one phase; a dry run prints the steps instead.
fn run_phase(o: &Opts, phase: &str, steps: &[Step]) -> Result<()> {
    if o.dry_run {
        println!("\n== {phase} ({} steps)", steps.len());
        for (i, s) in steps.iter().enumerate() {
            println!("{:3}. {}\n     {}", i + 1, s.label, s.display());
        }
        println!("\nDry run: nothing was changed.");
        return Ok(());
    }
    let mut log = open_log(o)?;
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
        bail!(
            "removing the Rot layer needs root (sudo rot-install --remove-layer); nothing was changed"
        );
    }
    let facts = layer::Facts::read()?;
    let plan = layer::plan(&facts, &stamp())?;
    for l in &plan.lines {
        println!("{l}");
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
    println!("\npacman will remove:");
    for l in preview.stdout_str().lines() {
        println!("  {l}");
    }
    if !o.dry_run {
        confirm("remove", o.yes)?;
    }
    run_phase(o, "remove-layer", &plan.steps)?;
    if !o.dry_run {
        println!(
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
        bail!("reading the receipt from the disk needs root; or pass --receipt <file>");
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
            println!("Receipt read from {path}.");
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
        bail!("removing an installation needs root; nothing was changed");
    }
    let snap = snapshot()?;
    let receipt = find_receipt(&snap, receipt)?;
    let removal: Removal =
        remove::plan_removal(&receipt, &snap, &efi_entries(&snap)?).map_err(|r| anyhow!("{r}"))?;
    for l in removal.describe() {
        println!("{l}");
    }
    let digest = removal.digest();
    println!("Plan digest: {}", &digest[..12]);
    if !o.dry_run {
        confirm("remove", o.yes)?;
        // Immediately before the first step: the same plan on a fresh view.
        let fresh = snapshot()?;
        remove::revalidate_removal(&removal, &digest, &fresh, &efi_entries(&fresh)?)
            .map_err(|r| anyhow!("{r}"))?;
    }
    run_phase(o, "uninstall", &removal.steps())?;
    if !o.dry_run {
        println!("\nRot is removed. The log is {}.", o.log.display());
    }
    Ok(())
}
