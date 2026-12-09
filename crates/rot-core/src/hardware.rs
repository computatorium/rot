//! Hardware rules (`arch/hardware.toml`): detected hardware → catalog groups.
//!
//! Detection lives in `rot_sys::hw`; this module only classifies, from
//! data, so driver changes in Arch are data updates.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;

pub const SCHEMA: u32 = 1;
pub const SYSTEM_PATH: &str = "/usr/share/rot/hardware.toml";
pub const BUILTIN: &str = include_str!("../../../arch/hardware.toml");

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub schema: u32,
    #[serde(default, rename = "gpu")]
    pub gpus: Vec<GpuRule>,
    #[serde(default, rename = "soc")]
    pub socs: Vec<Soc>,
    pub traits: Traits,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuRule {
    pub name: String,
    /// PCI vendor id, hex.
    pub vendor: String,
    /// Inclusive device-id ranges, hex.
    pub ranges: Vec<[String; 2]>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub multilib_groups: Vec<String>,
    #[serde(default)]
    pub aur: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Soc {
    pub compatible: String,
    pub name: String,
    pub supported: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Traits {
    pub portable_chassis: Vec<u32>,
    pub portable_groups: Vec<String>,
    pub hybrid_nvidia_groups: Vec<String>,
}

/// What detection found, in plain values (filled from `rot_sys::hw`).
#[derive(Clone, Debug, Default)]
pub struct Detected {
    /// (vendor id, device id) per GPU.
    pub gpus: Vec<(u16, u16)>,
    pub dt_compatible: Vec<String>,
    pub chassis_type: Option<u32>,
    pub has_battery: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Recommendation {
    pub groups: BTreeSet<String>,
    pub aur: BTreeSet<String>,
    /// One line per matched device, with its note.
    pub notes: Vec<String>,
    pub soc: Option<Soc>,
}

const NVIDIA: u16 = 0x10de;

fn hex(s: &str) -> Result<u16> {
    u16::from_str_radix(s, 16).with_context(|| format!("{s:?} is not a 16-bit hex id"))
}

impl Rules {
    pub fn parse(text: &str) -> Result<Rules> {
        let r: Rules = toml::from_str(text).context("parsing hardware rules")?;
        if r.schema != SCHEMA {
            anyhow::bail!("hardware rules schema {} is not supported", r.schema);
        }
        for g in &r.gpus {
            hex(&g.vendor)?;
            for [lo, hi] in &g.ranges {
                if hex(lo)? > hex(hi)? {
                    anyhow::bail!("{}: range {lo}..{hi} is reversed", g.name);
                }
            }
        }
        Ok(r)
    }

    pub fn system() -> Result<Rules> {
        let p = Path::new(SYSTEM_PATH);
        if p.exists() {
            Rules::parse(&rot_sys::fsutil::read_capped(
                p,
                rot_sys::fsutil::READ_OPT_MAX,
            )?)
        } else {
            Rules::parse(BUILTIN)
        }
    }

    /// Every group named here must exist in the catalog.
    pub fn check_against(&self, catalog: &Catalog) -> Vec<String> {
        let names = self
            .gpus
            .iter()
            .flat_map(|g| g.groups.iter().chain(&g.multilib_groups))
            .chain(&self.traits.portable_groups)
            .chain(&self.traits.hybrid_nvidia_groups);
        names
            .filter(|g| catalog.group(g).is_none())
            .map(|g| format!("hardware rules name unknown group {g:?}"))
            .collect()
    }

    pub fn gpu_rule(&self, vendor: u16, device: u16) -> Option<&GpuRule> {
        self.gpus.iter().find(|r| {
            hex(&r.vendor).is_ok_and(|v| v == vendor)
                && r.ranges.iter().any(|[lo, hi]| {
                    matches!((hex(lo), hex(hi)), (Ok(l), Ok(h)) if (l..=h).contains(&device))
                })
        })
    }

    /// The Apple SoC named by DeviceTree `compatible`; an Apple SoC (`apple,t…`)
    /// missing from the rules is reported as unsupported, never guessed.
    pub fn soc(&self, compatible: &[String]) -> Option<Soc> {
        if let Some(s) = self
            .socs
            .iter()
            .find(|s| compatible.contains(&s.compatible))
        {
            return Some(s.clone());
        }
        let id = compatible.iter().find(|c| {
            c.strip_prefix("apple,t")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })?;
        Some(Soc {
            compatible: id.clone(),
            name: format!("Apple SoC {}", &id["apple,".len()..]),
            supported: false,
        })
    }

    pub fn recommend(&self, d: &Detected, multilib: bool) -> Recommendation {
        let mut r = Recommendation::default();
        for &(v, dev) in &d.gpus {
            let Some(rule) = self.gpu_rule(v, dev) else {
                r.notes.push(format!(
                    "GPU {v:04x}:{dev:04x}: no rule; Mesa is used if it supports it"
                ));
                continue;
            };
            r.groups.extend(rule.groups.iter().cloned());
            if multilib {
                r.groups.extend(rule.multilib_groups.iter().cloned());
            }
            r.aur.extend(rule.aur.iter().cloned());
            r.notes.push(match &rule.note {
                Some(n) => format!("{}: {n}", rule.name),
                None => rule.name.clone(),
            });
        }
        let nvidia = d.gpus.iter().any(|(v, _)| *v == NVIDIA);
        let integrated = d.gpus.iter().any(|(v, _)| matches!(*v, 0x8086 | 0x1002));
        if nvidia && integrated {
            r.groups
                .extend(self.traits.hybrid_nvidia_groups.iter().cloned());
        }
        let portable = d
            .chassis_type
            .is_some_and(|c| self.traits.portable_chassis.contains(&c))
            || d.has_battery;
        if portable {
            r.groups.extend(self.traits.portable_groups.iter().cloned());
        }
        r.soc = self.soc(&d.dt_compatible);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules::parse(BUILTIN).unwrap()
    }

    #[test]
    fn builtin_rules_match_catalog() {
        let c = Catalog::parse(crate::catalog::BUILTIN).unwrap();
        assert!(rules().check_against(&c).is_empty());
    }

    #[test]
    fn nvidia_generations() {
        let r = rules();
        let rec = |dev| {
            r.recommend(
                &Detected {
                    gpus: vec![(NVIDIA, dev)],
                    ..Default::default()
                },
                true,
            )
        };
        // RTX 2070 Super (Turing).
        let t = rec(0x1e84);
        assert!(t.groups.contains("nvidia-open") && t.groups.contains("nvidia-open-32"));
        // GTX 1080 (Pascal): Mesa, legacy driver only from the AUR.
        let p = rec(0x1b80);
        assert!(!p.groups.contains("nvidia-open") && p.aur.contains("nvidia-580xx-dkms"));
        // GTX 680 (Kepler GK104) and GT 610 (Fermi GF119, inside the old
        // Kepler range).
        assert!(rec(0x1180).aur.contains("nvidia-470xx-dkms"));
        let fermi = rec(0x104a);
        assert!(fermi.aur.is_empty() && fermi.groups.contains("graphics-mesa"));
        // GTX 1650 (TU117) and RTX 4090 (AD102).
        assert!(rec(0x1f82).groups.contains("nvidia-open"));
        assert!(rec(0x2684).groups.contains("nvidia-open"));
    }

    #[test]
    fn hybrid_laptop_and_apple() {
        let r = rules();
        let d = Detected {
            gpus: vec![(0x8086, 0x46a6), (NVIDIA, 0x25a2)],
            chassis_type: Some(10),
            ..Default::default()
        };
        let x = r.recommend(&d, false);
        assert!(x.groups.contains("nvidia-hybrid") && x.groups.contains("laptop"));
        assert!(!x.groups.contains("nvidia-open-32"));
        let m = r.recommend(
            &Detected {
                dt_compatible: vec!["apple,j293".into(), "apple,t8103".into()],
                has_battery: true,
                ..Default::default()
            },
            false,
        );
        assert!(
            m.soc
                .as_ref()
                .is_some_and(|s| s.supported && s.name == "Apple M1")
        );
        let m3 = r.recommend(
            &Detected {
                dt_compatible: vec!["apple,t8122".into()],
                ..Default::default()
            },
            false,
        );
        assert!(m3.soc.is_some_and(|s| !s.supported));
        let future = r.soc(&["apple,j999".into(), "apple,t9999".into()]);
        assert!(future.is_some_and(|s| !s.supported && s.name == "Apple SoC t9999"));
        assert!(r.soc(&["brcm,bcm2712".into()]).is_none());
    }
}
