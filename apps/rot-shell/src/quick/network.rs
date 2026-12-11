use rot_desktop::nm::{Ap, DevKind, DevState, NetState, VpnState};
use rot_ui::{ButtonStyle, Tone};

use super::rows::{Input, Key, Row};
use super::{Act, Cx, Live};

const MAX_NETWORKS: usize = 12;

#[derive(Default)]
pub struct View {
    joining: Option<String>,
}

fn ap_detail(a: &Ap) -> String {
    let mut parts = vec![a.security.label().to_string(), format!("{}%", a.strength)];
    if a.active {
        parts.push("connected".into());
    } else if a.known {
        parts.push("saved".into());
    }
    if !a.security.supported() {
        parts.push("join from Network settings".into());
    }
    parts.join(" \u{b7} ")
}

fn shown(n: &NetState) -> Vec<&Ap> {
    let mut aps: Vec<&Ap> = n.aps.iter().collect();
    aps.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)));
    aps.truncate(MAX_NETWORKS);
    aps
}

impl View {
    pub fn rows(&self, cx: &Cx<'_>) -> Vec<Row> {
        let mut rows = vec![Row::Heading("Network".into())];
        let n = match &cx.detail.net {
            Live::Ready(n) => n,
            Live::Waiting | Live::Gone => {
                let say = if cx.detail.net == Live::Waiting {
                    "Reading NetworkManager\u{2026}"
                } else {
                    "NetworkManager is not running."
                };
                rows.push(Row::Note(say.into(), Tone::Muted));
                rows.push(settings());
                return rows;
            }
        };
        rows.push(Row::Switch(
            Key::Airplane,
            "Airplane mode".into(),
            n.airplane(),
        ));
        let wifi = n.devices.iter().any(|d| d.kind == DevKind::Wifi);
        if wifi {
            rows.push(Row::Switch(Key::Wifi, "Wi-Fi".into(), n.wifi_enabled));
        }
        for d in n.devices.iter().filter(|d| d.kind == DevKind::Ethernet) {
            let mut detail = d.state.label().to_string();
            if d.state == DevState::Connected
                && let Some(ip) = &d.ip4
            {
                detail = format!("{detail}, {ip}");
            }
            rows.push(Row::Item {
                key: None,
                label: format!("Wired ({})", d.iface),
                detail,
                action: String::new(),
            });
        }
        if wifi && n.wifi_enabled {
            rows.push(Row::Section("Wi-Fi networks".into()));
            let aps = shown(n);
            if aps.is_empty() {
                rows.push(Row::Note("No networks found.".into(), Tone::Muted));
            }
            for a in aps {
                rows.push(Row::Item {
                    key: a.security.supported().then(|| Key::Ap(a.path.clone())),
                    label: a.ssid.clone(),
                    detail: ap_detail(a),
                    action: if a.active { "Disconnect" } else { "Connect" }.into(),
                });
                if self.joining.as_deref() == Some(a.path.as_str()) {
                    rows.push(Row::Password);
                }
            }
        }
        if !n.vpns.is_empty() {
            rows.push(Row::Section("VPN".into()));
            for v in &n.vpns {
                let label = match v.state {
                    VpnState::Connecting => format!("{} (connecting)", v.name),
                    _ => v.name.clone(),
                };
                rows.push(Row::Switch(
                    Key::Vpn(v.uuid.clone()),
                    label,
                    v.state != VpnState::Off,
                ));
            }
        }
        if let Some(p) = &cx.problem {
            rows.push(Row::Note(p.clone(), Tone::Urgent));
        }
        rows.push(settings());
        rows
    }

    pub fn input(
        &mut self,
        cx: &Cx<'_>,
        key: Key,
        input: Input,
        secret: impl FnOnce() -> Option<rot_sys::secret::Secret>,
    ) -> Option<Act> {
        let n = cx.detail.net.ready();
        let ap = |path: &str| n?.aps.iter().find(|a| a.path == path).cloned();
        match (key, input) {
            (Key::Airplane, Input::Toggle(on)) => Some(Act::Airplane(on)),
            (Key::Wifi, Input::Toggle(on)) => Some(Act::Wifi(on)),
            (Key::Vpn(uuid), Input::Toggle(on)) => Some(Act::Vpn { uuid, on }),
            (Key::Ap(path), Input::Click) => {
                let a = ap(&path)?;
                if a.active {
                    Some(Act::WifiDisconnect { device: a.device })
                } else if a.security.needs_password() && !a.known {
                    self.joining = Some(path);
                    None
                } else {
                    self.joining = None;
                    Some(Act::WifiConnect {
                        ap: a,
                        secret: None,
                    })
                }
            }
            (Key::Join, Input::Click) => {
                let a = ap(self.joining.take()?.as_str())?;
                Some(Act::WifiConnect {
                    ap: a,
                    secret: secret(),
                })
            }
            (Key::Settings(page), _) => Some(Act::Settings(page)),
            _ => None,
        }
    }
}

fn settings() -> Row {
    Row::Buttons(vec![(
        Key::Settings("network"),
        "Network settings".into(),
        ButtonStyle::Standard,
    )])
}
