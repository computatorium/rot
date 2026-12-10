use anyhow::Result;
use clap::Subcommand;
use rot_core::boot::{self, BootInfo};
use rot_core::fmt;

use rot_core::cli::emit;
use rot_core::usage;

use crate::ui;

#[derive(Subcommand)]
pub enum BootCmd {
    #[command(
        about = "Show the boot loader, entries and kernels",
        long_about = "Show the firmware type, the boot loader, free space on the boot partitions, the default entry and menu timeout, every boot entry and the installed kernels with the state of their boot images."
    )]
    Show,

    #[command(
        about = "Change a boot loader setting",
        long_about = "Change the default boot entry or the menu timeout. Runs with root through sudo, shows the command and asks first."
    )]
    Set {
        #[command(subcommand)]
        what: BootSet,
    },
}

#[derive(Subcommand)]
pub enum BootSet {
    #[command(
        about = "Choose the entry that boots by default",
        long_about = "Choose the entry that boots by default. Use an entry id as printed by `rot boot show`.",
        after_help = "Example:\n  rot boot set default arch-linux-lts.conf"
    )]
    Default {
        #[arg(help = "Entry id from `rot boot show`")]
        entry: String,
    },

    #[command(
        about = "Set how long the menu waits",
        long_about = "Set how many seconds the boot menu waits before booting the default entry; 0 boots at once and hides the menu.",
        after_help = "Example:\n  rot boot set timeout 3"
    )]
    Timeout {
        #[arg(value_name = "SECONDS", help = "Seconds to wait")]
        seconds: String,
    },
}

impl BootCmd {
    pub fn reports(&self) -> bool {
        matches!(self, BootCmd::Show)
    }
}

fn print(b: &BootInfo) {
    let mut facts: Vec<(&str, String)> = vec![
        (
            "Firmware",
            if b.uefi { "UEFI" } else { "BIOS (legacy)" }.to_string(),
        ),
        (
            "Loader",
            format!(
                "{}{}",
                b.loader.name(),
                b.loader_version
                    .as_ref()
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default()
            ),
        ),
    ];
    for (label, s) in [("ESP", &b.esp), ("/boot", &b.boot)] {
        if let Some(s) = s {
            facts.push((
                label,
                format!(
                    "{}: {} free of {}",
                    s.mount.display(),
                    fmt::bytes(s.free),
                    fmt::bytes(s.size)
                ),
            ));
        }
    }
    facts.push((
        "Default",
        b.default.as_deref().unwrap_or("(loader's choice)").into(),
    ));
    facts.push((
        "Timeout",
        b.timeout.as_deref().unwrap_or("(loader default)").into(),
    ));
    print!("{}", fmt::kv(&facts));
    if !b.entries.is_empty() {
        println!("\nEntries");
        for e in &b.entries {
            let marks = format!(
                "{}{}",
                if e.default { "*" } else { " " },
                if e.selected { ">" } else { " " }
            );
            let title = e.title.as_deref().filter(|t| *t != e.id);
            println!(
                "  {marks} {}{}{}",
                e.id,
                title.map(|t| format!("  \"{t}\"")).unwrap_or_default(),
                e.linux
                    .as_ref()
                    .map(|l| format!("  [{l}]"))
                    .unwrap_or_default()
            );
        }
        println!("  (* default, > booted now)");
    }
    if !b.kernels.is_empty() {
        println!("\nKernels");
        let mut t = fmt::Table::new(&["Kernel", "Version", "State"]);
        for k in &b.kernels {
            let mut state = Vec::new();
            match &k.missing {
                Some(m) if !m.is_empty() => state.push(format!("missing {}", m.join(", "))),
                Some(_) => state.push("images present".into()),
                None => state.push("images not readable".into()),
            }
            if !k.stale.is_empty() {
                state.push(format!("stale {}", k.stale.join(", ")));
            }
            match k.in_entries {
                Some(true) => state.push("has an entry".into()),
                Some(false) => state.push("NO boot entry".into()),
                None => {}
            }
            t.row([k.pkgbase.clone(), k.version.clone(), state.join("; ")]);
        }
        crate::ui::print_table(&t);
    }
    for n in &b.notes {
        println!("\n{n}");
    }
}

pub fn run(json: bool, yes: bool, cmd: Option<BootCmd>) -> Result<()> {
    let info = boot::inspect();
    let step = match cmd.unwrap_or(BootCmd::Show) {
        BootCmd::Show => return emit(json, &info, print),
        BootCmd::Set {
            what: BootSet::Default { entry },
        } => boot::set_default(&info, &entry),
        BootCmd::Set {
            what: BootSet::Timeout { seconds },
        } => boot::set_timeout(&info, &seconds),
    };
    let step = match step {
        Ok(s) => s,
        Err(e) => usage!("{e:#}"),
    };
    ui::run_steps("Change the boot configuration?", &[step], yes, false)?;
    Ok(())
}
