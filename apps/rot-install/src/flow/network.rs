use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;

const READ_CAP: u64 = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub up: Vec<String>,
    pub route: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wifi {
    pub ssid: String,
    pub signal: u8,
    pub secured: bool,
    pub active: bool,
}

pub fn status() -> Status {
    let mut up = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let state = rot_sys::fsutil::read_capped(&e.path().join("operstate"), READ_CAP)
                .unwrap_or_default();
            if name != "lo" && state.trim() == "up" {
                up.push(name);
            }
        }
    }
    let route = rot_sys::fsutil::read_capped(std::path::Path::new("/proc/net/route"), READ_CAP)
        .map(|t| {
            t.lines()
                .skip(1)
                .any(|l| l.split_whitespace().nth(1) == Some("00000000"))
        })
        .unwrap_or(false);
    up.sort();
    Status { up, route }
}

fn split_terse(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let (Some(n), Some(last)) = (chars.next(), out.last_mut()) {
                    last.push(n);
                }
            }
            ':' => out.push(String::new()),
            c => {
                if let Some(last) = out.last_mut() {
                    last.push(c);
                }
            }
        }
    }
    out
}

pub fn wifi_list(cancel: &CancelToken) -> Result<Vec<Wifi>> {
    let out = Cmd::tool("nmcli")?
        .args([
            "--terse",
            "--fields",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "device",
            "wifi",
            "list",
            "--rescan",
            "auto",
        ])
        .capture(cancel)?;
    if !out.success() {
        bail!("{}", out.describe_failure("nmcli"));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut list = Vec::new();
    for line in out.stdout_str().lines() {
        let f = split_terse(line);
        let [active, ssid, signal, security] = f.as_slice() else {
            continue;
        };
        if ssid.is_empty() || !seen.insert(ssid.clone()) {
            continue;
        }
        list.push(Wifi {
            ssid: ssid.clone(),
            signal: signal.parse().unwrap_or(0),
            secured: !security.is_empty() && security != "--",
            active: active == "*",
        });
    }
    list.sort_by(|a, b| b.active.cmp(&a.active).then(b.signal.cmp(&a.signal)));
    Ok(list)
}

pub fn wifi_connect(ssid: &str, password: Option<Secret>, cancel: &CancelToken) -> Result<()> {
    let mut cmd =
        Cmd::tool("nmcli")?.args(["--wait", "30", "--ask", "device", "wifi", "connect", ssid]);
    if let Some(p) = password {
        cmd = cmd.stdin_secret(Secret::new(format!("{}\n", p.expose())));
    }
    let out = cmd.capture(cancel)?;
    if !out.success() {
        bail!("{}", out.describe_failure("nmcli"));
    }
    Ok(())
}
