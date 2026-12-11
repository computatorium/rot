use serde_json::Value as Json;
use toml::{Table, Value};

use crate::wm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub w: i32,
    pub h: i32,
    pub mhz: i32,
    pub preferred: bool,
}

impl Mode {
    pub fn label(&self) -> String {
        let hz = f64::from(self.mhz) / 1000.0;
        format!("{}x{} @ {:.2} Hz", self.w, self.h, hz)
    }

    pub fn config_string(&self) -> String {
        let hz = format!("{:.3}", f64::from(self.mhz) / 1000.0);
        let hz = hz.trim_end_matches('0').trim_end_matches('.');
        format!("{}x{}@{hz}", self.w, self.h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Normal,
    R90,
    R180,
    R270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const ROTATIONS: [Transform; 4] = [
        Transform::Normal,
        Transform::R90,
        Transform::R180,
        Transform::R270,
    ];

    pub const ALL: [Transform; 8] = [
        Transform::Normal,
        Transform::R90,
        Transform::R180,
        Transform::R270,
        Transform::Flipped,
        Transform::Flipped90,
        Transform::Flipped180,
        Transform::Flipped270,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Transform::Normal => "normal",
            Transform::R90 => "90",
            Transform::R180 => "180",
            Transform::R270 => "270",
            Transform::Flipped => "flipped",
            Transform::Flipped90 => "flipped-90",
            Transform::Flipped180 => "flipped-180",
            Transform::Flipped270 => "flipped-270",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Transform::Normal => "Normal",
            Transform::R90 => "90\u{b0}",
            Transform::R180 => "180\u{b0}",
            Transform::R270 => "270\u{b0}",
            Transform::Flipped => "Flipped",
            Transform::Flipped90 => "Flipped 90\u{b0}",
            Transform::Flipped180 => "Flipped 180\u{b0}",
            Transform::Flipped270 => "Flipped 270\u{b0}",
        }
    }

    pub fn parse(text: &str) -> Option<Transform> {
        let t = text.trim();
        Transform::ALL.into_iter().find(|x| {
            let name = x.name();
            t == name
                || t.strip_prefix('_') == Some(name)
                || t.eq_ignore_ascii_case(&name.replace('-', ""))
        })
    }
}

pub fn identity_key(make: &str, model: &str, serial: &str) -> String {
    [make, model, serial]
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn resolve_keys(heads: &[(&str, &str)]) -> Vec<String> {
    heads
        .iter()
        .map(|(connector, raw)| {
            let twins = heads.iter().filter(|(_, r)| r == raw).count();
            match (raw.is_empty(), twins > 1) {
                (true, _) => (*connector).to_string(),
                (false, true) => format!("{raw} {connector}"),
                (false, false) => (*raw).to_string(),
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeadCfg {
    pub name: String,
    pub key: String,
    pub enabled: bool,
    pub mode: Option<Mode>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
}

pub fn running() -> Result<Vec<HeadCfg>, wm::Error> {
    let reply = wm::request(serde_json::json!({"request": "outputs"}))?;
    let list = reply.as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(list.iter().filter_map(head_from_ipc).collect())
}

fn head_from_ipc(o: &Json) -> Option<HeadCfg> {
    let int = |v: &Json, k: &str| {
        v.get(k)
            .and_then(Json::as_i64)
            .and_then(|n| i32::try_from(n).ok())
    };
    let mode = o.get("mode").filter(|m| !m.is_null()).and_then(|m| {
        Some(Mode {
            w: int(m, "width")?,
            h: int(m, "height")?,
            mhz: int(m, "refresh_mhz")?,
            preferred: false,
        })
    });
    let name = o.get("name")?.as_str()?.to_string();
    Some(HeadCfg {
        key: o
            .get("key")
            .and_then(Json::as_str)
            .filter(|k| !k.is_empty())
            .map_or_else(|| name.clone(), str::to_string),
        name,
        enabled: true,
        mode,
        scale: o.get("scale").and_then(Json::as_f64).unwrap_or(1.0),
        x: int(o, "x")?,
        y: int(o, "y")?,
        transform: o
            .get("transform")
            .and_then(Json::as_str)
            .and_then(Transform::parse)
            .unwrap_or(Transform::Normal),
    })
}

fn entry(c: &HeadCfg) -> Table {
    let mut t = Table::new();
    let name = if c.key.is_empty() { &c.name } else { &c.key };
    t.insert("name".into(), Value::String(name.clone()));
    t.insert(
        "enable".into(),
        Value::String(if c.enabled { "yes" } else { "no" }.into()),
    );
    if !c.enabled {
        return t;
    }
    if let Some(m) = c.mode {
        t.insert("mode".into(), Value::String(m.config_string()));
    }
    t.insert("scale".into(), Value::Float(c.scale));
    t.insert("position".into(), Value::String(format!("{},{}", c.x, c.y)));
    t.insert("transform".into(), Value::String(c.transform.name().into()));
    t
}

pub fn upsert(existing: &[Value], fresh: Table, connector: &str) -> Vec<Value> {
    let mut out: Vec<Value> = existing.to_vec();
    let key = fresh
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let slot = out.iter_mut().find(|v| {
        let n = v.get("name").and_then(Value::as_str);
        n == key.as_deref() || n == Some(connector)
    });
    match slot {
        Some(Value::Table(t)) => t.extend(fresh),
        _ => out.push(Value::Table(fresh)),
    }
    out
}

pub fn merge(existing: &[Value], cfgs: &[HeadCfg]) -> Vec<Value> {
    cfgs.iter()
        .fold(existing.to_vec(), |all, c| upsert(&all, entry(c), &c.name))
}
