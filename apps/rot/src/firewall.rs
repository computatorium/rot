use anyhow::{Result, anyhow};
use clap::{Args, Subcommand};
use rot_core::cli::emit;
use rot_core::firewall::{self, Rule, Verdict};
use rot_core::fmt;
use rot_core::usage;
use serde::Serialize;

#[derive(Args)]
pub struct Match {
    #[arg(
        value_name = "PORT[/PROTO]",
        help = "Port or range, with tcp (default) or udp: 22, 53/udp, 8000-8010/tcp"
    )]
    spec: String,

    #[arg(
        long,
        value_name = "NETWORK",
        help = "Only connections from this address or network, e.g. 192.168.0.0/16 or fd00::/8"
    )]
    from: Option<String>,
}

#[derive(Subcommand)]
pub enum FirewallCmd {
    #[command(
        about = "Show whether the firewall is on",
        long_about = "Show whether the firewall is installed, switched on for every boot, and loaded now, and how many rules of yours it has."
    )]
    Status,

    #[command(
        about = "List the ports you opened or blocked",
        long_about = "List the rules added with `rot firewall allow` and `rot firewall deny`. The built-in rules (replies, ping, local-network discovery) are not listed."
    )]
    List,

    #[command(
        about = "Let incoming connections reach a port",
        long_about = "Let incoming connections reach a port (tcp unless /udp is given), from anywhere or only from one network. Replaces an earlier rule for the same port and network.",
        after_help = "Examples:\n  rot firewall allow 22\n  rot firewall allow 22/tcp --from 192.168.0.0/16\n  rot firewall allow 8000-8010/tcp\n  rot firewall allow 51820/udp"
    )]
    Allow(Match),

    #[command(
        about = "Refuse incoming connections to a port",
        long_about = "Refuse incoming connections to a port explicitly, before any allow rule is looked at. Everything not allowed is refused anyway, so this is for closing a port to one network while it is open to others. To forget a rule instead, use `rot firewall remove`.",
        after_help = "Example:\n  rot firewall deny 22 --from 203.0.113.0/24"
    )]
    Deny(Match),

    #[command(
        about = "Forget a rule",
        long_about = "Delete the rule for a port and network, whether it allowed or denied, so the default applies again: incoming connections are refused.",
        after_help = "Example:\n  rot firewall remove 22/tcp"
    )]
    Remove(Match),

    #[command(
        about = "Turn the firewall on",
        long_about = "Turn the firewall on now and at every boot."
    )]
    On,

    #[command(
        about = "Turn the firewall off",
        long_about = "Turn the firewall off now and at every boot. Every service listening on this computer becomes reachable from the network."
    )]
    Off,
}

impl FirewallCmd {
    pub fn reports(&self) -> bool {
        matches!(self, FirewallCmd::Status | FirewallCmd::List)
    }
}

#[derive(Serialize)]
struct Status {
    #[serde(flatten)]
    state: firewall::State,
    rules: usize,
}

fn need_installed() -> Result<()> {
    if !firewall::state().installed {
        usage!("the firewall is not installed: `rot group add firewall`");
    }
    Ok(())
}

fn rules() -> Result<Vec<Rule>> {
    firewall::load().map_err(|e| anyhow!(e))
}

fn save(rules: &[Rule]) -> Result<()> {
    firewall::save(rules).map_err(|e| anyhow!(e))
}

fn rule(verdict: Verdict, m: &Match) -> Result<Rule> {
    match Rule::parse(verdict, &m.spec, m.from.as_deref()) {
        Ok(r) => Ok(r),
        Err(e) => usage!("{e}"),
    }
}

fn change(verdict: Verdict, m: &Match) -> Result<()> {
    let rule = rule(verdict, m)?;
    need_installed()?;
    let mut all = rules()?;
    if !firewall::set(&mut all, rule.clone()) {
        println!("Already so: {rule}");
        return Ok(());
    }
    save(&all)?;
    println!("{rule}");
    if !firewall::state().active {
        eprintln!("The firewall is off, so this applies once it is on (`rot firewall on`).");
    }
    Ok(())
}

pub fn run(json: bool, cmd: FirewallCmd) -> Result<()> {
    match cmd {
        FirewallCmd::Status => {
            let s = Status {
                state: firewall::state(),
                rules: rules()?.len(),
            };
            emit(json, &s, |s| {
                let yes_no = |v: bool| if v { "yes" } else { "no" }.to_string();
                print!(
                    "{}",
                    fmt::kv(&[
                        ("Installed", yes_no(s.state.installed)),
                        ("On at boot", yes_no(s.state.enabled)),
                        ("Running now", yes_no(s.state.active)),
                        ("Your rules", s.rules.to_string()),
                    ])
                );
            })
        }
        FirewallCmd::List => emit(json, &rules()?, |rules| {
            if rules.is_empty() {
                println!("No rules of yours; incoming connections are refused.");
                return;
            }
            let mut t = fmt::Table::new(&["Action", "Port", "From"]);
            for r in rules {
                let action = match r.verdict {
                    Verdict::Allow => "allow",
                    Verdict::Deny => "deny",
                };
                t.row([
                    action.to_string(),
                    r.spec(),
                    r.from.clone().unwrap_or_else(|| "anywhere".into()),
                ]);
            }
            crate::ui::print_table(&t);
        }),
        FirewallCmd::Allow(m) => change(Verdict::Allow, &m),
        FirewallCmd::Deny(m) => change(Verdict::Deny, &m),
        FirewallCmd::Remove(m) => {
            let rule = rule(Verdict::Allow, &m)?;
            need_installed()?;
            let mut all = rules()?;
            if !firewall::forget(&mut all, &rule) {
                println!("No rule for {}.", rule.spec());
                return Ok(());
            }
            save(&all)?;
            println!("Forgot {}", rule.spec());
            Ok(())
        }
        FirewallCmd::On => switch(true),
        FirewallCmd::Off => switch(false),
    }
}

fn switch(on: bool) -> Result<()> {
    need_installed()?;
    firewall::set_enabled(on).map_err(|e| anyhow!(e))?;
    println!("Firewall {}.", if on { "on" } else { "off" });
    Ok(())
}
