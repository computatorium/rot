#![forbid(unsafe_code)]
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use rot_core::greeter;
use rot_core::helper::{MAX_INPUT, UPDATE_TIMER};
use rot_core::pacman::Transaction;
use rot_core::service::{self, Manager};
use rot_desktop::printers;
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Stream};

#[derive(Parser)]
#[command(
    name = "rot-helper",
    version,
    about = "Privileged actions of Rot, run through pkexec",
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    cmd: Action,
}

#[derive(Clone, Copy, ValueEnum)]
enum Switch {
    Enable,
    Disable,
}

#[derive(Subcommand)]
enum Action {
    GreeterConfig,
    UpdateTimer {
        #[arg(value_enum)]
        state: Switch,
    },
    FirewallRules,
    DnsOverTls {
        #[arg(value_parser = dns_mode)]
        mode: rot_core::dns::Mode,
    },
    FirewallSwitch {
        #[arg(value_enum)]
        state: Switch,
    },
    PacmanUpgrade,
    PacmanInstall {
        #[arg(num_args = 1.., required = true)]
        packages: Vec<String>,
    },
    PacmanRemove {
        #[arg(num_args = 1.., required = true)]
        packages: Vec<String>,
    },
    PacmanCleanCache {
        keep: u32,
    },
    ChargeLimit {
        percent: u8,
    },
    ChargeRestore,
    FingerprintLock {
        #[arg(value_enum)]
        state: Switch,
    },
    PrinterDiscover,
    PrinterAdd {
        name: String,
        uri: String,
    },
    PrinterRemove {
        name: String,
    },
}

fn read_stdin(what: &str) -> Result<String, String> {
    let mut buf = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("reading {what}: {e}"))?;
    if buf.len() as u64 > MAX_INPUT {
        return Err(format!("{what} is larger than {MAX_INPUT} bytes"));
    }
    String::from_utf8(buf).map_err(|_| format!("{what} is not UTF-8"))
}

fn greeter_config() -> Result<(), String> {
    let text = read_stdin("the configuration")?;
    let dest = Path::new(greeter::CONFIG);
    let old = rot_sys::fsutil::read_opt(dest).map_err(|e| format!("{}: {e:#}", dest.display()))?;
    greeter::validate(&text, old.as_deref())?;
    rot_sys::fsutil::atomic_write(dest, text.as_bytes(), 0o644)
        .map_err(|e| format!("{}: {e:#}", dest.display()))?;
    std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o644))
        .map_err(|e| format!("{}: {e}", dest.display()))
}

fn dns_mode(text: &str) -> Result<rot_core::dns::Mode, String> {
    rot_core::dns::Mode::parse(text).ok_or_else(|| "use off, opportunistic or strict".to_string())
}

fn switch(unit: &str, state: Switch) -> Result<(), String> {
    service::set_enabled(Manager::System, unit, matches!(state, Switch::Enable))
}

fn firewall_rules() -> Result<(), String> {
    let text = read_stdin("the rules")?;
    rot_core::firewall::install(&text)
}

fn pacman(t: &Transaction) -> Result<ExitCode, String> {
    t.validate().map_err(|e| format!("{e:#}"))?;
    if matches!(t, Transaction::Upgrade { .. }) {
        rot_core::preflight::check().map_err(|e| format!("{e:#}"))?;
    }
    let commands = t
        .commands(true, &["--noprogressbar"])
        .map_err(|e| format!("{e:#}"))?;
    for n in &commands.notes {
        eprintln!("{n}");
    }
    for argv in commands.argv {
        let (program, rest) = argv.split_first().ok_or("empty command")?;
        let f = Cmd::tool(program)
            .map_err(|e| format!("{program}: {e:#}"))?
            .args(rest)
            .env("LC_ALL", "C")
            .stream(&CancelToken::new(), |kind, line| match kind {
                Stream::Stdout => println!("{line}"),
                Stream::Stderr => eprintln!("{line}"),
            })
            .map_err(|e| format!("{program}: {e:#}"))?;
        if f.success() {
            continue;
        }
        let code = f
            .status
            .code()
            .filter(|c| !matches!(c, 126 | 127))
            .and_then(|c| u8::try_from(c).ok());
        return Ok(ExitCode::from(code.unwrap_or(1)));
    }
    Ok(ExitCode::SUCCESS)
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.cmd {
        Action::GreeterConfig => greeter_config()?,
        Action::UpdateTimer { state } => switch(UPDATE_TIMER, state)?,
        Action::FirewallRules => firewall_rules()?,
        Action::DnsOverTls { mode } => rot_core::dns::apply(mode)?,
        Action::FirewallSwitch { state } => switch(rot_core::firewall::UNIT, state)?,
        Action::PacmanUpgrade => return pacman(&Transaction::install(Vec::new())),
        Action::PacmanInstall { packages } => return pacman(&Transaction::install(packages)),
        Action::PacmanRemove { packages } => return pacman(&Transaction::Remove(packages)),
        Action::PacmanCleanCache { keep } => return pacman(&Transaction::CleanCache { keep }),
        Action::ChargeLimit { percent } => rot_core::charge::apply(percent)?,
        Action::FingerprintLock { state } => {
            rot_core::fingerprint::set_lock(matches!(state, Switch::Enable))?;
        }
        Action::ChargeRestore => rot_core::charge::restore()?,
        Action::PrinterDiscover => print!("{}", printers::scan()?),
        Action::PrinterAdd { name, uri } => printers::install_queue(&name, &uri)?,
        Action::PrinterRemove { name } => printers::drop_queue(&name)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("rot-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
