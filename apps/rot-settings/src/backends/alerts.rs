use rot_sys::process::run_tool;
use toml::Value;

use rot_desktop::store::{Env, Layers, Target};

pub const MUTED_KEY: &str = "notifications.muted";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlertState {
    pub dnd: Option<bool>,
    pub muted: Vec<String>,
    pub apps: Vec<String>,
}

pub fn shell_target() -> Option<Target> {
    crate::schemas::find("shell").map(Target::of)
}

pub fn muted_of(layers: &Layers) -> Vec<String> {
    match layers.effective(MUTED_KEY) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => Vec::new(),
    }
}

fn dnd() -> Option<bool> {
    let out = run_tool("rot-shell", &["msg", "status"]).ok()?;
    serde_json::from_str::<serde_json::Value>(&out)
        .ok()?
        .get("dnd")?
        .as_bool()
}

pub fn read_state(env: &Env) -> Result<AlertState, String> {
    let target = shell_target().ok_or("rot-shell is not installed")?;
    let muted = muted_of(&Layers::load(env, target)?);
    let mut apps: Vec<String> = rot_desktop::load_apps()
        .into_iter()
        .map(|e| e.name)
        .chain(muted.iter().cloned())
        .collect();
    apps.sort_by_key(|a| a.to_lowercase());
    apps.dedup();
    Ok(AlertState {
        dnd: dnd(),
        muted,
        apps,
    })
}

pub fn set_dnd(on: bool) -> Result<(), String> {
    run_tool("rot-shell", &["msg", "dnd", if on { "on" } else { "off" }]).map(|_| ())
}
