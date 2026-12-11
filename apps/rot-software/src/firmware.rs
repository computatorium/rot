use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use serde_json::Value;

pub const TOOL: &str = "fwupdmgr";

const NOTHING_TO_DO: i32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub device: String,
    pub from: String,
    pub to: String,
    pub summary: String,
}

pub fn available() -> bool {
    rot_sys::tools::find(TOOL).is_some()
}

pub fn parse(json: &str) -> Result<Vec<Update>, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| format!("fwupdmgr: unreadable output: {e}"))?;
    let text = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let devices = root
        .get("Devices")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(devices
        .iter()
        .filter_map(|d| {
            let release = d.get("Releases")?.as_array()?.first()?;
            Some(Update {
                device: text(d, "Name"),
                from: text(d, "Version"),
                to: text(release, "Version"),
                summary: text(release, "Summary"),
            })
        })
        .collect())
}

pub fn pending() -> Result<Vec<Update>, String> {
    if !available() {
        return Ok(Vec::new());
    }
    let run = |args: &[&str]| {
        Cmd::tool(TOOL)
            .map_err(|e| format!("{e:#}"))?
            .env("LC_ALL", "C")
            .args(args)
            .capture(&CancelToken::new())
            .map_err(|e| format!("{e:#}"))
    };
    let _ = run(&["refresh", "--assume-yes"]);
    let done = run(&["get-updates", "--json", "--no-unreported-check"])?;
    if done.status.code() == Some(NOTHING_TO_DO) {
        return Ok(Vec::new());
    }
    if !done.success() {
        return Err(done.describe_failure(TOOL));
    }
    parse(&done.stdout_str())
}

pub fn argv() -> Vec<String> {
    [TOOL, "update"].map(String::from).to_vec()
}
