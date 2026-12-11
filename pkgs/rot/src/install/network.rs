use crate::common::cancel::CancelToken;
use crate::common::process::Cmd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connectivity {
    Full,
    Limited,
    Portal,
    None,
    Unknown,
}

impl Connectivity {
    pub fn label(self) -> &'static str {
        match self {
            Connectivity::Full => "connected to the internet",
            Connectivity::Limited => "connected, but the internet is not reachable",
            Connectivity::Portal => "behind a captive portal (sign-in page)",
            Connectivity::None => "not connected",
            Connectivity::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NetDevice {
    pub device: String,
    pub kind: String,
    pub state: String,
    pub connection: String,
}

#[derive(Clone, Debug)]
pub struct NetStatus {
    pub connectivity: Connectivity,
    pub devices: Vec<NetDevice>,
    pub error: Option<String>,
}

impl NetStatus {
    pub fn online(&self) -> bool {
        self.connectivity == Connectivity::Full
    }
}

/// Split one line of `nmcli -t` output (':' separated, '\:' escaped).
fn split_terse(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => field.extend(chars.next()),
            ':' => out.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    out.push(field);
    out
}

pub fn status(cancel: &CancelToken) -> NetStatus {
    let nmcli = match Cmd::tool("nmcli").and_then(|c| c.timeout(15)) {
        Ok(c) => c,
        Err(e) => {
            return NetStatus {
                connectivity: Connectivity::Unknown,
                devices: Vec::new(),
                error: Some(format!("{e:#}")),
            };
        }
    };
    let conn = nmcli
        .clone()
        .args(["-t", "-f", "CONNECTIVITY", "general"])
        .capture(cancel);
    let (connectivity, error) = match conn {
        Ok(f) if f.success() => (
            match f.stdout_str().trim() {
                "full" => Connectivity::Full,
                "limited" => Connectivity::Limited,
                "portal" => Connectivity::Portal,
                "none" => Connectivity::None,
                _ => Connectivity::Unknown,
            },
            None,
        ),
        Ok(f) => (
            Connectivity::Unknown,
            Some(f.describe_failure("nmcli general")),
        ),
        Err(e) => (Connectivity::Unknown, Some(format!("{e:#}"))),
    };
    let mut devices = Vec::new();
    if let Ok(f) = nmcli
        .args(["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"])
        .capture(cancel)
        && f.success()
    {
        for line in f.stdout_str().lines() {
            let p = split_terse(line);
            if p.len() >= 4 && p[1] != "loopback" {
                devices.push(NetDevice {
                    device: p[0].clone(),
                    kind: p[1].clone(),
                    state: p[2].clone(),
                    connection: p[3].clone(),
                });
            }
        }
    }
    NetStatus {
        connectivity,
        devices,
        error,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn split_terse_unescapes() {
        assert_eq!(
            super::split_terse(r"wlan0:wifi:connected:Cafe\: Guest"),
            ["wlan0", "wifi", "connected", "Cafe: Guest"]
        );
        assert_eq!(super::split_terse(""), [""]);
    }
}
