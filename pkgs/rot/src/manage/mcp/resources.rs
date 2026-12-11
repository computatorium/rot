//! The resources of `rot mcp`: the machine-readable description of this
//! system, the agent guide, the host's rot.json and the Rot documentation,
//! as `file://` URIs of the files themselves. Only listed files are served.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::super::Ctx;
use super::super::settings::SETTINGS_FILE;
use super::{Era, RpcError};

const DOCS: &str = "/run/current-system/sw/share/doc/rot";

/// Fixed files: path, name, title, description, MIME type.
const FILES: &[(&str, &str, &str, &str, &str)] = &[
    (
        "/etc/rot/agents/AGENTS.md",
        "AGENTS.md",
        "Managing this system",
        "How an agent inspects and changes this Rot system safely. Read first.",
        "text/markdown",
    ),
    (
        "/etc/rot/schema.json",
        "schema.json",
        "Rot options and choices",
        "Every documented rot.* option and rot.json key, the desktops, groups, themes, \
         machines, palettes and foreign distributions of this system.",
        "application/json",
    ),
    (
        "/etc/rot/rot.schema.json",
        "rot.schema.json",
        "JSON Schema of rot.json",
        "JSON Schema (draft 2020-12) of the host's rot.json.",
        "application/schema+json",
    ),
    (
        "/etc/rot/palettes.json",
        "palettes.json",
        "Palettes and accents",
        "The colour palettes and named accents of this system.",
        "application/json",
    ),
    (
        "/etc/rot/catalog.json",
        "catalog.json",
        "Catalog",
        "Desktops, themes, application groups and machine profiles.",
        "application/json",
    ),
];

struct Entry {
    path: PathBuf,
    name: String,
    title: String,
    description: String,
    mime: &'static str,
}

impl Entry {
    fn uri(&self) -> String {
        format!("file://{}", self.path.display())
    }
}

fn entries(ctx: &Ctx) -> Vec<Entry> {
    let mut out: Vec<Entry> = FILES
        .iter()
        .map(|(path, name, title, description, mime)| Entry {
            path: PathBuf::from(path),
            name: (*name).to_string(),
            title: (*title).to_string(),
            description: (*description).to_string(),
            mime,
        })
        .collect();
    if let Some(dir) = ctx.flake_dir_unchecked() {
        out.push(Entry {
            path: dir.join(SETTINGS_FILE),
            name: SETTINGS_FILE.to_string(),
            title: "Host settings".to_string(),
            description: "The host flake's rot.json: the explicit Rot choices. Change it with \
                          the set_settings tool."
                .to_string(),
            mime: "application/json",
        });
    }
    let mut docs: Vec<PathBuf> = fs::read_dir(DOCS)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    docs.sort();
    for path in docs {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(Entry {
            title: title_of(&path).unwrap_or_else(|| name.clone()),
            description: format!("Rot documentation: {name}"),
            name,
            path,
            mime: "text/markdown",
        });
    }
    out.retain(|e| e.path.is_file());
    out
}

/// The first Markdown heading of a document.
fn title_of(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("# "))
        .map(|t| t.trim().to_string())
}

/// `resources/list`.
pub fn list(ctx: &Ctx) -> Vec<Value> {
    entries(ctx)
        .into_iter()
        .map(|e| {
            let mut v = json!({
                "uri": e.uri(),
                "name": e.name,
                "title": e.title,
                "description": e.description,
                "mimeType": e.mime,
            });
            if let Ok(meta) = fs::metadata(&e.path) {
                v["size"] = json!(meta.len());
            }
            v
        })
        .collect()
}

/// `resources/read`.
pub fn read(ctx: &Ctx, era: Era, params: &Map<String, Value>) -> Result<Value, RpcError> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("resources/read needs a uri"))?;
    let entry = entries(ctx)
        .into_iter()
        .find(|e| e.uri() == uri)
        .ok_or_else(|| era.resource_not_found(uri))?;
    let text = fs::read_to_string(&entry.path).map_err(|_| era.resource_not_found(uri))?;
    Ok(json!([{ "uri": uri, "mimeType": entry.mime, "text": text }]))
}
