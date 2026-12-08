//! Reading `flake.lock` (version 7 format) without Nix.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::common::fsutil;

use super::util::{short_rev, utc_date};

/// The locked state of one input of the host flake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedInput {
    pub rev: Option<String>,
    pub last_modified: Option<i64>,
    /// Human description of the locked source (`github:owner/repo`, URL…).
    pub source: String,
}

impl LockedInput {
    /// `1a2b3c4d5e6f (2026-12-01)`.
    pub fn describe(&self) -> String {
        let rev = self.rev.as_deref().map_or("unknown revision", short_rev);
        match self.last_modified {
            Some(t) => format!("{rev} ({})", utc_date(t)),
            None => rev.to_string(),
        }
    }
}

/// Parse a lockfile; `None` if it does not exist.
pub fn read(path: &Path) -> Result<Option<Value>> {
    let Some(text) = fsutil::read_opt(path)? else {
        return Ok(None);
    };
    let v = serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(Some(v))
}

/// Locked state of the top-level input `input`.
pub fn locked_input(lock: &Value, input: &str) -> Result<LockedInput> {
    let root = lock.get("root").and_then(Value::as_str).unwrap_or("root");
    let node_name = input_node(lock, root, input, 0)?;
    let node = lock
        .get("nodes")
        .and_then(|n| n.get(&node_name))
        .ok_or_else(|| anyhow!("flake.lock has no node `{node_name}`"))?;
    let locked = node
        .get("locked")
        .ok_or_else(|| anyhow!("input `{input}` is not locked in flake.lock"))?;
    let str_field = |k: &str| locked.get(k).and_then(Value::as_str).map(str::to_string);
    let kind = str_field("type").unwrap_or_else(|| "unknown".to_string());
    let source = match kind.as_str() {
        "github" | "gitlab" | "sourcehut" => format!(
            "{kind}:{}/{}",
            str_field("owner").unwrap_or_default(),
            str_field("repo").unwrap_or_default()
        ),
        "path" => str_field("path").unwrap_or_else(|| kind.clone()),
        _ => str_field("url").unwrap_or_else(|| kind.clone()),
    };
    Ok(LockedInput {
        rev: str_field("rev"),
        last_modified: locked.get("lastModified").and_then(Value::as_i64),
        source,
    })
}

/// Node name that input `input` of node `from` refers to, following
/// `follows` paths (arrays of input names starting at the root).
fn input_node(lock: &Value, from: &str, input: &str, depth: u32) -> Result<String> {
    if depth > 32 {
        bail!("flake.lock has a `follows` cycle at input `{input}`");
    }
    let spec = lock
        .get("nodes")
        .and_then(|n| n.get(from))
        .and_then(|n| n.get("inputs"))
        .and_then(|i| i.get(input))
        .ok_or_else(|| anyhow!("flake.lock has no input `{input}` (in node `{from}`)"))?;
    match spec {
        Value::String(s) => Ok(s.clone()),
        Value::Array(path) => {
            let mut node = lock
                .get("root")
                .and_then(Value::as_str)
                .unwrap_or("root")
                .to_string();
            for step in path {
                let step = step
                    .as_str()
                    .ok_or_else(|| anyhow!("malformed `follows` path in flake.lock"))?;
                node = input_node(lock, &node, step, depth + 1)?;
            }
            Ok(node)
        }
        _ => bail!("malformed input `{input}` in flake.lock"),
    }
}
