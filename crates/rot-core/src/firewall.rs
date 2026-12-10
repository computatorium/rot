use std::fmt;
use std::net::IpAddr;
use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use serde::Serialize;

use crate::service::{self, Manager};

pub const UNIT: &str = "nftables.service";
pub const RULES: &str = "/etc/rot/firewall.d/50-rot.nft";
pub const BASE: &str = "/usr/share/rot/nftables.conf";

const CHAIN: &str = "add rule inet rot input";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    fn name(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rule {
    pub verdict: Verdict,
    pub proto: Proto,
    pub first: u16,
    pub last: u16,
    pub from: Option<String>,
}

impl Rule {
    pub fn parse(verdict: Verdict, spec: &str, from: Option<&str>) -> Result<Rule, String> {
        let (ports, proto) = match spec.split_once('/') {
            Some((p, "tcp")) => (p, Proto::Tcp),
            Some((p, "udp")) => (p, Proto::Udp),
            Some((_, other)) => {
                return Err(format!("unknown protocol {other:?} (use tcp or udp)"));
            }
            None => (spec, Proto::Tcp),
        };
        let bad = || format!("{spec:?} is not a port (use 22, 22/udp or 8000-8010/tcp)");
        let (first, last) = match ports.split_once('-') {
            Some((a, b)) => (
                a.parse::<u16>().map_err(|_| bad())?,
                b.parse::<u16>().map_err(|_| bad())?,
            ),
            None => {
                let n = ports.parse::<u16>().map_err(|_| bad())?;
                (n, n)
            }
        };
        if first == 0 || last < first {
            return Err(bad());
        }
        Ok(Rule {
            verdict,
            proto,
            first,
            last,
            from: from.map(network).transpose()?,
        })
    }

    pub fn same_match(&self, other: &Rule) -> bool {
        self.proto == other.proto
            && self.first == other.first
            && self.last == other.last
            && self.from == other.from
    }

    pub fn ports(&self) -> String {
        if self.first == self.last {
            self.first.to_string()
        } else {
            format!("{}-{}", self.first, self.last)
        }
    }

    pub fn spec(&self) -> String {
        format!("{}/{}", self.ports(), self.proto.name())
    }

    fn line(&self) -> String {
        let source = match &self.from {
            Some(f) if f.contains(':') => format!(" ip6 saddr {f}"),
            Some(f) => format!(" ip saddr {f}"),
            None => String::new(),
        };
        let verdict = match self.verdict {
            Verdict::Allow => "accept",
            Verdict::Deny => "drop",
        };
        format!(
            "{CHAIN}{source} {} dport {} {verdict}",
            self.proto.name(),
            self.ports()
        )
    }

    fn from_line(line: &str) -> Result<Rule, String> {
        let bad = || format!("{line:?} is not a rule written by `rot firewall`");
        let rest = line.strip_prefix(CHAIN).ok_or_else(bad)?;
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (from, rest) = match words.as_slice() {
            ["ip" | "ip6", "saddr", f, rest @ ..] => (Some(*f), rest),
            rest => (None, rest),
        };
        let [proto, "dport", ports, verdict] = rest else {
            return Err(bad());
        };
        let verdict = match *verdict {
            "accept" => Verdict::Allow,
            "drop" => Verdict::Deny,
            _ => return Err(bad()),
        };
        Rule::parse(verdict, &format!("{ports}/{proto}"), from)
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = match self.verdict {
            Verdict::Allow => "allow",
            Verdict::Deny => "deny",
        };
        write!(f, "{verdict} {}", self.spec())?;
        match &self.from {
            Some(from) => write!(f, " from {from}"),
            None => Ok(()),
        }
    }
}

fn network(text: &str) -> Result<String, String> {
    let bad = || format!("{text:?} is not an address or network (use 192.168.0.0/16 or fd00::/8)");
    let (addr, prefix) = match text.split_once('/') {
        Some((a, p)) => (a, Some(p.parse::<u8>().map_err(|_| bad())?)),
        None => (text, None),
    };
    let ip: IpAddr = addr.parse().map_err(|_| bad())?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    match prefix {
        Some(p) if p > max => Err(bad()),
        Some(p) => Ok(format!("{ip}/{p}")),
        None => Ok(ip.to_string()),
    }
}

pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(Rule::from_line)
        .collect()
}

pub fn render(rules: &[Rule]) -> String {
    let mut ordered: Vec<&Rule> = rules.iter().collect();
    ordered.sort_by_key(|r| r.verdict == Verdict::Allow);
    ordered.iter().map(|r| format!("{}\n", r.line())).collect()
}

pub fn set(rules: &mut Vec<Rule>, rule: Rule) -> bool {
    if rules.contains(&rule) {
        return false;
    }
    rules.retain(|r| !r.same_match(&rule));
    rules.push(rule);
    true
}

pub fn forget(rules: &mut Vec<Rule>, rule: &Rule) -> bool {
    let before = rules.len();
    rules.retain(|r| !r.same_match(rule));
    rules.len() != before
}

pub fn load() -> Result<Vec<Rule>, String> {
    let text = rot_sys::fsutil::read_opt(Path::new(RULES))
        .map_err(|e| format!("{RULES}: {e:#}"))?
        .unwrap_or_default();
    parse(&text).map_err(|e| format!("{RULES}: {e}"))
}

pub fn save(rules: &[Rule]) -> Result<(), String> {
    crate::helper::run(&["firewall-rules"], Some(render(rules).as_bytes())).map(|_| ())
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    let state = if on { "enable" } else { "disable" };
    crate::helper::run(&["firewall-switch", state], None).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct State {
    pub installed: bool,
    pub enabled: bool,
    pub active: bool,
}

pub fn state() -> State {
    let enabled = service::is_enabled(Manager::System, UNIT);
    State {
        installed: Path::new(BASE).is_file(),
        enabled,
        active: service::is_active(Manager::System, UNIT),
    }
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let f = Cmd::tool("systemctl")
        .map_err(|e| format!("systemctl: {e:#}"))?
        .args(args)
        .capture(&CancelToken::new())
        .map_err(|e| format!("systemctl: {e:#}"))?;
    if f.success() {
        Ok(())
    } else {
        Err(f.describe_failure(&format!("systemctl {}", args.join(" "))))
    }
}

pub fn switch(on: bool) -> Result<(), String> {
    systemctl(&[if on { "enable" } else { "disable" }, "--now", UNIT])
}

pub fn install(text: &str) -> Result<(), String> {
    let rules = parse(text)?;
    let canonical = render(&rules);
    let dest = Path::new(RULES);
    let previous = rot_sys::fsutil::read_opt(dest).map_err(|e| format!("{RULES}: {e:#}"))?;
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    rot_sys::fsutil::atomic_write(dest, canonical.as_bytes(), 0o644)
        .map_err(|e| format!("{RULES}: {e:#}"))?;
    if let Err(e) = nft_check() {
        let undo = match &previous {
            Some(old) => rot_sys::fsutil::atomic_write(dest, old.as_bytes(), 0o644),
            None => std::fs::remove_file(dest).map_err(Into::into),
        };
        return Err(match undo {
            Ok(()) => format!("nft rejected the rules, nothing was changed: {e}"),
            Err(u) => {
                format!("nft rejected the rules ({e}) and {RULES} could not be restored: {u:#}")
            }
        });
    }
    if service::is_active(Manager::System, UNIT) {
        systemctl(&["reload", UNIT])?;
    }
    Ok(())
}

fn nft_check() -> Result<(), String> {
    let f = Cmd::tool("nft")
        .map_err(|e| format!("nft: {e:#}"))?
        .args(["-c", "-f", BASE])
        .capture(&CancelToken::new())
        .map_err(|e| format!("nft: {e:#}"))?;
    if f.success() {
        Ok(())
    } else {
        Err(f.describe_failure("nft -c"))
    }
}
