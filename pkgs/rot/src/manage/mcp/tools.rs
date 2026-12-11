//! The tools of `rot mcp`.
//!
//! Most tools run the matching `rot` subcommand in process (see
//! [`run_cli`]): the same validation, locking, preview and build steps, with
//! the command's report and messages as the result. Tools that change the
//! system preview unless the call says otherwise (`write`, `confirm`, or an
//! explicit `apply`).

use std::fs;
use std::panic::{self, AssertUnwindSafe};

use anyhow::Result;
use clap::Parser;
use serde_json::{Map, Value, json};

use super::super::build::StageArgs;
use super::super::settings::{self, ApplyArgs, Document};
use super::super::system::{self, SystemState};
use super::super::util::{Cancelled, UsageError, utc_stamp};
use super::super::{Cli, Ctx, dispatch};
use super::RpcError;
use super::capture::{self, Captured};

const SCHEMA_JSON: &str = "/etc/rot/schema.json";

/// A call's arguments could not be used: reported as a tool error.
struct Invalid(String);

type ToolResult = Result<Value, Invalid>;

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    /// Properties of the input object.
    properties: fn() -> Value,
    required: &'static [&'static str],
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
    run: fn(&Ctx, &Args) -> ToolResult,
}

fn none() -> Value {
    json!({})
}

fn stage_properties(what: &str) -> Value {
    json!({
        "now": {
            "type": "boolean",
            "description": format!("Also switch the running system to {what} at once (default: only the next boot)"),
        },
        "dry_run": {
            "type": "boolean",
            "description": "Only show what would change",
        },
    })
}

fn write_property() -> Value {
    json!({
        "type": "boolean",
        "description": "Write rot.json (default false: only show the change). Never builds; \
                        call apply afterwards.",
    })
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "status",
        title: "System status",
        description: "The Rot release, the booted, active and next-boot generations, and changes \
                      to the configuration that are not built yet (`rot status`).",
        properties: none,
        required: &[],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: |ctx, _| Ok(run_cli(ctx, &["status"]).into_result(Map::new())),
    },
    Tool {
        name: "doctor",
        title: "Health check",
        description: "Check the configuration and the running system for problems, each with \
                      its fix (`rot doctor --json`). Run it first when something is wrong.",
        properties: || {
            json!({
                "quick": {
                    "type": "boolean",
                    "description": "Skip evaluating the host configuration (seconds instead of a minute)",
                },
            })
        },
        required: &[],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: doctor,
    },
    Tool {
        name: "search_options",
        title: "Search Rot options",
        description: "Search the documented rot.* options and rot.json keys of this system by \
                      words in their name or description (from /etc/rot/schema.json). Use it to \
                      find the exact name before changing anything.",
        properties: || {
            json!({
                "query": { "type": "string", "description": "Words that must all appear" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Most results (default 25)" },
            })
        },
        required: &["query"],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: search_options,
    },
    Tool {
        name: "explain_option",
        title: "Explain a NixOS option",
        description: "Type, current value, default, description and the files that set any \
                      NixOS option of this host, e.g. services.openssh.enable (`rot option`). \
                      Evaluates the configuration.",
        properties: || json!({ "name": { "type": "string", "description": "Option name" } }),
        required: &["name"],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: |ctx, a| {
            let name = a.string("name")?;
            Ok(run_cli(ctx, &["option", &name]).into_result(Map::new()))
        },
    },
    Tool {
        name: "get_settings",
        title: "Read the settings",
        description: "rot.json as written, and the value of each setting in the running system \
                      (`rot get`).",
        properties: none,
        required: &[],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: get_settings,
    },
    Tool {
        name: "list",
        title: "List choices",
        description: "List desktops, themes, machine profiles, the programs installed with \
                      install_packages, the application groups with their state, or the colour \
                      palettes and accents.",
        properties: || {
            json!({
                "what": {
                    "enum": ["desktops", "themes", "machines", "packages", "groups", "palettes"],
                },
            })
        },
        required: &["what"],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: list_choices,
    },
    Tool {
        name: "set_settings",
        title: "Change settings",
        description: "Change rot.json with a JSON Merge Patch (RFC 7386): objects merge, null \
                      removes a key so its default applies again. Example: {\"desktop\": \
                      \"plasma\", \"groups\": {\"gaming\": {\"enable\": true}}}. Keys and values \
                      are those of /etc/rot/rot.schema.json. The whole result is validated; \
                      nothing is written unless write is true, and nothing is built: call apply \
                      after writing.",
        properties: || {
            json!({
                "patch": { "type": "object", "description": "JSON Merge Patch of rot.json" },
                "write": write_property(),
            })
        },
        required: &["patch"],
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: set_settings,
    },
    Tool {
        name: "search_packages",
        title: "Search Nixpkgs",
        description: "Search this system's Nixpkgs for programs by name or description \
                      (`rot search`).",
        properties: || {
            json!({
                "terms": {
                    "type": "array", "items": { "type": "string" }, "minItems": 1,
                    "description": "Words that must all match",
                },
            })
        },
        required: &["terms"],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: |ctx, a| {
            let terms = a.strings("terms")?;
            let mut argv = vec!["search"];
            argv.extend(terms.iter().map(String::as_str));
            Ok(run_cli(ctx, &argv).into_result(Map::new()))
        },
    },
    Tool {
        name: "install_packages",
        title: "Install programs",
        description: "Add Nixpkgs attribute paths (e.g. ripgrep, kdePackages.kate) to rot.json \
                      (`rot install`). Shows the change unless write is true; never builds.",
        properties: || {
            json!({
                "packages": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "write": write_property(),
            })
        },
        required: &["packages"],
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: |ctx, a| edit_packages(ctx, a, "install"),
    },
    Tool {
        name: "remove_packages",
        title: "Remove programs",
        description: "Remove programs added with install_packages from rot.json (`rot remove`). \
                      Shows the change unless write is true; never builds.",
        properties: || {
            json!({
                "packages": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "write": write_property(),
            })
        },
        required: &["packages"],
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: |ctx, a| edit_packages(ctx, a, "remove"),
    },
    Tool {
        name: "set_theme",
        title: "Choose the palette",
        description: "Choose the system colour palette, accent and default mode in rot.json \
                      (`rot theme set`). Ids from list {what: palettes}. Shows the change unless \
                      write is true; never builds.",
        properties: || {
            json!({
                "palette": { "type": "string" },
                "accent": { "type": "string", "description": "palette, a named accent or #rrggbb" },
                "mode": { "enum": ["dark", "light"] },
                "write": write_property(),
            })
        },
        required: &["palette"],
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: set_theme,
    },
    Tool {
        name: "apply",
        title: "Build and stage the configuration",
        description: "Build the host configuration and make it the default for the next boot \
                      (`rot apply`); with now, also switch to it at once. The previous \
                      generation stays available for rollback. Use dry_run first to see what \
                      would change. Steps that need a password fail here: then ask the user to \
                      run the command shown in a terminal.",
        properties: || stage_properties("the result"),
        required: &[],
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: |ctx, a| stage(ctx, a, &["apply"]),
    },
    Tool {
        name: "update",
        title: "Update Rot and Nixpkgs",
        description: "Update the Rot release and Nixpkgs in the host flake's lock file, build, \
                      and make the result the next-boot default (`rot update`). Downloads.",
        properties: || stage_properties("the result"),
        required: &[],
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: true,
        run: |ctx, a| stage(ctx, a, &["update"]),
    },
    Tool {
        name: "list_generations",
        title: "List generations",
        description: "The system generations: number, date, and which is booted, active and the \
                      next-boot default (`rot generations`).",
        properties: none,
        required: &[],
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        run: list_generations,
    },
    Tool {
        name: "rollback",
        title: "Return to a generation",
        description: "Make an earlier generation the next-boot default (`rot rollback`); with \
                      now, also switch to it at once. Default: the generation before the \
                      next-boot default.",
        properties: || {
            let mut p = stage_properties("that generation");
            p["generation"] = json!({ "type": "integer", "minimum": 1 });
            p
        },
        required: &[],
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
        run: rollback,
    },
    Tool {
        name: "clean",
        title: "Delete old generations",
        description: "Delete old generations and unused packages to free disk space (`rot \
                      clean`). Never deletes the booted, active or next-boot generation. Only \
                      lists what would go unless confirm is true; deleted generations cannot be \
                      rolled back to.",
        properties: || {
            json!({
                "older_than_days": { "type": "integer", "minimum": 0, "description": "Default 30 unless keep is given" },
                "keep": { "type": "integer", "minimum": 1, "description": "Always keep the newest N generations" },
                "confirm": { "type": "boolean", "description": "Delete (default false: only list)" },
            })
        },
        required: &[],
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
        run: clean,
    },
    Tool {
        name: "foreign_packages",
        title: "Packages from other distributions",
        description: "Packages from Arch and the AUR, Debian, Fedora and others in containers \
                      (`rot pkg`). list, search and review only read; add, remove, upgrade and \
                      sync change the containers and run only with confirm (add, remove and \
                      upgrade show what would change otherwise). Packages are distro:name.",
        properties: || {
            json!({
                "action": { "enum": ["list", "search", "review", "add", "remove", "upgrade", "sync"] },
                "distro": { "type": "string", "description": "search, review; optional for upgrade and sync" },
                "term": { "type": "string", "description": "search" },
                "package": { "type": "string", "description": "review" },
                "packages": { "type": "array", "items": { "type": "string" }, "description": "add, remove: distro:name" },
                "confirm": { "type": "boolean" },
            })
        },
        required: &["action"],
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: true,
        run: foreign_packages,
    },
];

/// `tools/list`.
pub fn list() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": {
                    "type": "object",
                    "properties": (t.properties)(),
                    "required": t.required,
                    "additionalProperties": false,
                },
                "annotations": {
                    "title": t.title,
                    "readOnlyHint": t.read_only,
                    "destructiveHint": t.destructive,
                    "idempotentHint": t.idempotent,
                    "openWorldHint": t.open_world,
                },
            })
        })
        .collect()
}

/// `tools/call`.
pub fn call(ctx: &Ctx, params: &Map<String, Value>) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("tools/call needs a tool name"))?;
    let tool = TOOLS
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| RpcError::invalid_params(format!("Unknown tool: {name}")))?;
    let empty = Map::new();
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => return Ok(tool_error("arguments must be an object")),
    };
    let props = (tool.properties)();
    if let Some(extra) = arguments.keys().find(|k| props.get(k.as_str()).is_none()) {
        return Ok(tool_error(&format!(
            "{name} takes no argument `{extra}`; it takes: {}",
            props
                .as_object()
                .map(|p| p.keys().cloned().collect::<Vec<_>>().join(", "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "none".to_string())
        )));
    }
    if let Some(missing) = tool.required.iter().find(|r| !arguments.contains_key(**r)) {
        return Ok(tool_error(&format!("{name} needs `{missing}`")));
    }
    Ok(match (tool.run)(ctx, &Args(arguments)) {
        Ok(v) => v,
        Err(Invalid(message)) => tool_error(&message),
    })
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "structuredContent": { "ok": false, "error": message },
        "isError": true,
    })
}

struct Args<'a>(&'a Map<String, Value>);

impl Args<'_> {
    fn flag(&self, name: &str) -> Result<bool, Invalid> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(Invalid(format!("`{name}` must be true or false"))),
        }
    }

    fn opt_string(&self, name: &str) -> Result<Option<String>, Invalid> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() && !s.trim().starts_with('-') => {
                Ok(Some(s.trim().to_string()))
            }
            Some(_) => Err(Invalid(format!(
                "`{name}` must be a non-empty string that does not start with `-`"
            ))),
        }
    }

    fn string(&self, name: &str) -> Result<String, Invalid> {
        self.opt_string(name)?
            .ok_or_else(|| Invalid(format!("`{name}` is required")))
    }

    fn strings(&self, name: &str) -> Result<Vec<String>, Invalid> {
        let bad = || Invalid(format!("`{name}` must be a non-empty list of strings"));
        let list = match self.0.get(name) {
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with('-'))
                        .map(str::to_string)
                        .ok_or_else(bad)
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(Value::String(s)) if !s.trim().is_empty() && !s.starts_with('-') => {
                vec![s.trim().to_string()]
            }
            _ => return Err(bad()),
        };
        if list.is_empty() {
            return Err(bad());
        }
        Ok(list)
    }

    fn opt_u64(&self, name: &str) -> Result<Option<u64>, Invalid> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_u64()
                .map(Some)
                .ok_or_else(|| Invalid(format!("`{name}` must be a whole number"))),
        }
    }
}

/// What a subcommand did.
pub struct Outcome {
    command: String,
    error: Option<String>,
    captured: Captured,
}

impl Outcome {
    fn new(argv: &[&str], error: Option<String>, captured: Captured) -> Outcome {
        let mut command = String::from("rot");
        for a in argv {
            command.push(' ');
            if !a.is_empty()
                && a.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.:/+@=#,".contains(c))
            {
                command.push_str(a);
            } else {
                command.push('\'');
                command.push_str(&a.replace('\'', r"'\''"));
                command.push('\'');
            }
        }
        Outcome {
            command,
            error,
            captured,
        }
    }

    /// The tool result, with `extra` added to the structured content.
    fn into_result(self, extra: Map<String, Value>) -> Value {
        let Captured { report, messages } = self.captured;
        let mut text = report.trim_end().to_string();
        let messages = messages.trim_end().to_string();
        let hint = self.error.as_ref().and_then(|e| {
            let all = format!("{e}\n{messages}");
            (all.contains("sudo") && (all.contains("terminal") || all.contains("password"))).then(
                || {
                    format!(
                        "This step needs administrator rights, and sudo cannot ask for a password \
                         here. Ask the user to run `{}` in a terminal.",
                        self.command
                    )
                },
            )
        });
        for part in [Some(&messages), self.error.as_ref(), hint.as_ref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
        {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(part);
        }
        if text.is_empty() {
            text = format!("`{}` finished with no output.", self.command);
        }
        let mut structured = json!({
            "ok": self.error.is_none(),
            "command": self.command,
            "output": report,
            "messages": messages,
        });
        if let Some(e) = &self.error {
            structured["error"] = json!(e);
        }
        if let Some(h) = hint {
            structured["hint"] = json!(h);
        }
        if let Value::Object(s) = &mut structured {
            s.extend(extra);
        }
        json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": structured,
            "isError": self.error.is_some(),
        })
    }
}

/// Describe an error the way `rot` reports it on the terminal.
fn describe(err: &anyhow::Error) -> String {
    if err.downcast_ref::<Cancelled>().is_some() {
        return "cancelled".to_string();
    }
    if let Some(u) = err.downcast_ref::<UsageError>() {
        return format!("usage: {u}");
    }
    let mut s = format!("error: {err}");
    for cause in err.chain().skip(1) {
        s.push_str(&format!("\n  caused by: {cause}"));
    }
    s
}

/// Run `f` with its output captured; errors and panics become the error.
fn in_process(argv: &[&str], f: impl FnOnce() -> Result<()>) -> Outcome {
    match capture::capture(|| panic::catch_unwind(AssertUnwindSafe(f))) {
        Ok((result, captured)) => {
            let error = match result {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(describe(&e)),
                Err(_) => Some("error: rot stopped unexpectedly (a bug); see the messages".into()),
            };
            Outcome::new(argv, error, captured)
        }
        Err(e) => Outcome::new(
            argv,
            Some(format!("error: could not capture the output: {e}")),
            Captured {
                report: String::new(),
                messages: String::new(),
            },
        ),
    }
}

/// Run `rot <argv>` in this process, with this server's host flake and host.
pub fn run_cli(ctx: &Ctx, argv: &[&str]) -> Outcome {
    let cli = match Cli::try_parse_from(std::iter::once("rot").chain(argv.iter().copied())) {
        Ok(c) => c,
        Err(e) => {
            return Outcome::new(
                argv,
                Some(format!("usage: {}", e.render().to_string().trim_end())),
                Captured {
                    report: String::new(),
                    messages: String::new(),
                },
            );
        }
    };
    in_process(argv, || dispatch(ctx, cli.command))
}

fn doctor(ctx: &Ctx, a: &Args) -> ToolResult {
    let mut argv = vec!["doctor", "--json"];
    if a.flag("quick")? {
        argv.push("--quick");
    }
    let mut outcome = run_cli(ctx, &argv);
    let Ok(report) = serde_json::from_str::<Value>(&outcome.captured.report) else {
        return Ok(outcome.into_result(Map::new()));
    };
    // Failed checks are the answer, not a failure of the tool.
    outcome.error = None;
    let checks = report.get("checks").and_then(Value::as_array);
    let mut summary = String::new();
    let mut passed = 0;
    for check in checks.into_iter().flatten() {
        let field = |k: &str| check.get(k).and_then(Value::as_str).unwrap_or_default();
        if field("status") == "pass" {
            passed += 1;
            continue;
        }
        summary.push_str(&format!(
            "{} {}/{}: {}\n",
            field("status"),
            field("area"),
            field("name"),
            field("detail")
        ));
        if !field("hint").is_empty() {
            summary.push_str(&format!("    fix: {}\n", field("hint")));
        }
    }
    summary.push_str(&format!("{passed} other check(s) passed."));
    outcome.captured.report = summary;
    let mut extra = Map::new();
    extra.insert("report".into(), report);
    Ok(outcome.into_result(extra))
}

fn search_options(_: &Ctx, a: &Args) -> ToolResult {
    let query = a.string("query")?.to_lowercase();
    let limit = a.opt_u64("limit")?.unwrap_or(25).clamp(1, 200) as usize;
    let text = fs::read_to_string(SCHEMA_JSON).map_err(|e| {
        Invalid(format!(
            "{SCHEMA_JSON}: {e}; this system was built before it existed: `rot update` or `rot \
             apply` adds it. explain_option works without it."
        ))
    })?;
    let schema: Value =
        serde_json::from_str(&text).map_err(|e| Invalid(format!("{SCHEMA_JSON}: {e}")))?;
    let terms: Vec<&str> = query.split_whitespace().collect();
    let matches = |entry: &Value, name: &str| {
        let hay = format!(
            "{name} {}",
            entry
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
        )
        .to_lowercase();
        terms.iter().all(|t| hay.contains(t))
    };
    let pick = |list: &str, key: &str| -> Vec<Value> {
        schema
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|e| matches(e, e.get(key).and_then(Value::as_str).unwrap_or_default()))
            .cloned()
            .collect()
    };
    let settings = pick("settings", "key");
    let mut options = pick("options", "name");
    // Names that contain the query rank first.
    options.sort_by_key(|o| {
        let name = o.get("name").and_then(Value::as_str).unwrap_or_default();
        !name.to_lowercase().contains(&query)
    });
    let total = options.len();
    options.truncate(limit);
    let mut text = String::new();
    if !settings.is_empty() {
        text.push_str("rot.json keys:\n");
        for s in &settings {
            text.push_str(&format!(
                "  {}: {}\n",
                s.get("key").and_then(Value::as_str).unwrap_or_default(),
                s.get("expect").and_then(Value::as_str).unwrap_or_default()
            ));
        }
    }
    text.push_str(&format!("{total} option(s)"));
    if total > options.len() {
        text.push_str(&format!(", the first {} shown", options.len()));
    }
    text.push_str(":\n");
    for o in &options {
        let field = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
        text.push_str(&format!("  {} ({})", field("name"), field("type")));
        if let Some(d) = o.get("default").and_then(Value::as_str) {
            let d = d.split_whitespace().collect::<Vec<_>>().join(" ");
            text.push_str(&format!(", default {d}"));
        }
        text.push('\n');
        let desc = field("description");
        if !desc.is_empty() {
            let first = desc.lines().next().unwrap_or_default();
            text.push_str(&format!("      {first}\n"));
        }
    }
    Ok(json!({
        "content": [{ "type": "text", "text": text.trim_end() }],
        "structuredContent": {
            "ok": true,
            "query": query,
            "settings": settings,
            "options": options,
            "total": total,
        },
        "isError": false,
    }))
}

fn get_settings(ctx: &Ctx, _: &Args) -> ToolResult {
    let mut extra = Map::new();
    if let Some(dir) = ctx.flake_dir_unchecked() {
        let path = dir.join(settings::SETTINGS_FILE);
        extra.insert("file".into(), json!(path));
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v) => {
                    extra.insert("settings".into(), v);
                }
                Err(e) => {
                    extra.insert("settings".into(), Value::Null);
                    extra.insert("parseError".into(), json!(e.to_string()));
                }
            },
            Err(_) => {
                extra.insert("settings".into(), json!({}));
            }
        }
    }
    Ok(run_cli(ctx, &["get"]).into_result(extra))
}

fn list_choices(ctx: &Ctx, a: &Args) -> ToolResult {
    let what = a.string("what")?;
    let argv: &[&str] = match what.as_str() {
        "desktops" => &["list", "desktops"],
        "themes" => &["list", "themes"],
        "machines" => &["list", "machines"],
        "packages" => &["list", "packages"],
        "groups" => &["group", "list"],
        "palettes" => &["theme", "list"],
        other => {
            return Err(Invalid(format!(
                "cannot list `{other}`: desktops, themes, machines, packages, groups or palettes"
            )));
        }
    };
    Ok(run_cli(ctx, argv).into_result(Map::new()))
}

/// Apply a JSON Merge Patch to the document under `path`.
fn merge(doc: &mut Document, path: &[String], patch: &Map<String, Value>) {
    for (k, v) in patch {
        let mut at = path.to_vec();
        at.push(k.clone());
        let keys: Vec<&str> = at.iter().map(String::as_str).collect();
        match v {
            Value::Null => {
                doc.remove(&keys);
            }
            Value::Object(sub) => {
                if !doc.get(&keys).is_some_and(Value::is_object) {
                    doc.set(&keys, Value::Object(Map::new()));
                }
                merge(doc, &at, sub);
                if doc
                    .get(&keys)
                    .and_then(Value::as_object)
                    .is_some_and(Map::is_empty)
                {
                    doc.remove(&keys);
                }
            }
            _ => doc.set(&keys, v.clone()),
        }
    }
}

/// The changed leaves between two values, as dotted keys.
fn changes(key: &str, before: Option<&Value>, after: Option<&Value>, out: &mut Vec<Value>) {
    if let (Some(Value::Object(a)), Some(Value::Object(b))) = (before, after) {
        let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
        keys.sort();
        keys.dedup();
        for k in keys {
            changes(&format!("{key}.{k}"), a.get(k), b.get(k), out);
        }
    } else if before != after {
        out.push(json!({ "key": key, "before": before, "after": after }));
    }
}

fn set_settings(ctx: &Ctx, a: &Args) -> ToolResult {
    let patch = match a.0.get("patch") {
        Some(Value::Object(p)) if !p.is_empty() => p.clone(),
        _ => return Err(Invalid("`patch` must be a non-empty JSON object".into())),
    };
    let write = a.flag("write")?;
    let apply = ApplyArgs {
        stage: StageArgs {
            now: false,
            dry_run: !write,
        },
        no_apply: true,
    };
    let mut extra = Map::new();
    let mut outcome = in_process(&[], || {
        settings::edit_settings(ctx, apply, |_, doc| {
            let before: Vec<(String, Option<Value>)> = patch
                .keys()
                .map(|k| (k.clone(), doc.get(&[k.as_str()]).cloned()))
                .collect();
            merge(doc, &[], &patch);
            let mut changed = Vec::new();
            for (k, old) in &before {
                changes(k, old.as_ref(), doc.get(&[k.as_str()]), &mut changed);
            }
            extra.insert("file".into(), json!(doc.path));
            extra.insert("changes".into(), Value::Array(changed));
            extra.insert("written".into(), json!(write && doc.changed()?));
            Ok(())
        })
    });
    if outcome.error.is_some() {
        extra.insert("written".into(), json!(false));
    }
    outcome.command = format!("set_settings ({})", if write { "write" } else { "preview" });
    Ok(outcome.into_result(extra))
}

fn edit_packages(ctx: &Ctx, a: &Args, verb: &str) -> ToolResult {
    let packages = a.strings("packages")?;
    let write = a.flag("write")?;
    let mut argv = vec![verb];
    argv.extend(packages.iter().map(String::as_str));
    argv.push("--no-apply");
    if !write {
        argv.push("--dry-run");
    }
    Ok(run_cli(ctx, &argv).into_result(Map::new()))
}

fn set_theme(ctx: &Ctx, a: &Args) -> ToolResult {
    let palette = a.string("palette")?;
    let accent = a.opt_string("accent")?;
    let mode = a.opt_string("mode")?;
    let write = a.flag("write")?;
    let mut argv = vec!["theme", "set", palette.as_str()];
    if let Some(accent) = &accent {
        argv.extend(["--accent", accent.as_str()]);
    }
    if let Some(mode) = &mode {
        argv.extend(["--mode", mode.as_str()]);
    }
    argv.push("--no-apply");
    if !write {
        argv.push("--dry-run");
    }
    Ok(run_cli(ctx, &argv).into_result(Map::new()))
}

fn stage(ctx: &Ctx, a: &Args, command: &[&str]) -> ToolResult {
    let mut argv = command.to_vec();
    if a.flag("now")? {
        argv.push("--now");
    }
    if a.flag("dry_run")? {
        argv.push("--dry-run");
    }
    Ok(run_cli(ctx, &argv).into_result(Map::new()))
}

fn rollback(ctx: &Ctx, a: &Args) -> ToolResult {
    let generation = a.opt_u64("generation")?.map(|n| n.to_string());
    let mut argv = vec!["rollback"];
    if let Some(g) = &generation {
        argv.push(g);
    }
    let mut args = Map::new();
    for k in ["now", "dry_run"] {
        if let Some(v) = a.0.get(k) {
            args.insert(k.to_string(), v.clone());
        }
    }
    stage(ctx, &Args(&args), &argv)
}

fn list_generations(ctx: &Ctx, _: &Args) -> ToolResult {
    let mut extra = Map::new();
    if let Ok(state) = SystemState::read() {
        let generations: Vec<Value> = state
            .generations
            .iter()
            .map(|g| {
                let path = g.path.as_deref();
                json!({
                    "id": g.id,
                    "created": g.created.map(utc_stamp),
                    "label": path.and_then(system::nixos_label),
                    "nextBoot": state.target_id == Some(g.id),
                    "active": path.is_some() && path == state.active.as_deref(),
                    "booted": path.is_some() && path == state.booted.as_deref(),
                    "path": path,
                })
            })
            .collect();
        extra.insert("generations".into(), Value::Array(generations));
    }
    Ok(run_cli(ctx, &["generations"]).into_result(extra))
}

fn clean(ctx: &Ctx, a: &Args) -> ToolResult {
    let older = a.opt_u64("older_than_days")?.map(|d| format!("{d}d"));
    let keep = a.opt_u64("keep")?.map(|n| n.to_string());
    let mut argv = vec!["clean"];
    if let Some(o) = &older {
        argv.extend(["--older-than", o.as_str()]);
    }
    if let Some(k) = &keep {
        argv.extend(["--keep", k.as_str()]);
    }
    if !a.flag("confirm")? {
        argv.push("--dry-run");
    }
    Ok(run_cli(ctx, &argv).into_result(Map::new()))
}

fn foreign_packages(ctx: &Ctx, a: &Args) -> ToolResult {
    let action = a.string("action")?;
    let confirm = a.flag("confirm")?;
    let distro = a.opt_string("distro")?;
    let mut argv: Vec<String> = vec!["pkg".into(), action.clone()];
    match action.as_str() {
        "list" => {}
        "search" => {
            argv.push(distro.ok_or_else(|| Invalid("search needs `distro`".into()))?);
            argv.push(a.string("term")?);
        }
        "review" => {
            argv.push(distro.ok_or_else(|| Invalid("review needs `distro`".into()))?);
            argv.push(a.string("package")?);
        }
        "add" | "remove" => {
            argv.extend(a.strings("packages")?);
            if !confirm {
                argv.push("--dry-run".into());
            }
        }
        "upgrade" | "sync" => {
            argv.extend(distro);
            if !confirm {
                if action == "sync" {
                    return Err(Invalid(
                        "sync changes the containers at once and has no preview; call it with \
                         confirm: true once the user agreed (list shows what is declared)"
                            .into(),
                    ));
                }
                argv.push("--dry-run".into());
            }
        }
        other => {
            return Err(Invalid(format!(
                "unknown action `{other}`: list, search, review, add, remove, upgrade or sync"
            )));
        }
    }
    if argv
        .iter()
        .skip(2)
        .any(|s| s.starts_with('-') && s != "--dry-run")
    {
        return Err(Invalid("arguments must not start with `-`".into()));
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    Ok(run_cli(ctx, &argv).into_result(Map::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        let dir = std::env::temp_dir().join(format!(
            "rot-mcp-test-{}-{}",
            std::process::id(),
            text.len()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(settings::SETTINGS_FILE), text).unwrap();
        let doc = Document::load(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        doc
    }

    #[test]
    fn merge_patch_follows_rfc_7386() {
        let mut d = doc(r#"{"desktop":"sway","appearance":{"mode":"dark","accent":"blue"}}"#);
        let patch = json!({
            "appearance": { "mode": null, "accent": "teal" },
            "groups": { "office": { "enable": true } },
            "desktop": null
        });
        merge(&mut d, &[], patch.as_object().unwrap());
        assert_eq!(
            d.render().unwrap(),
            "{\n  \"appearance\": {\n    \"accent\": \"teal\"\n  },\n  \"groups\": {\n    \"office\": {\n      \"enable\": true\n    }\n  }\n}\n"
        );
        merge(
            &mut d,
            &[],
            json!({ "appearance": { "accent": null } })
                .as_object()
                .unwrap(),
        );
        assert!(d.get(&["appearance"]).is_none());
    }

    #[test]
    fn changes_lists_changed_leaves() {
        let mut out = Vec::new();
        let before = json!({ "mode": "dark", "accent": "blue" });
        let after = json!({ "mode": "light", "accent": "blue", "palette": "nord" });
        changes("appearance", Some(&before), Some(&after), &mut out);
        assert_eq!(
            out,
            vec![
                json!({ "key": "appearance.mode", "before": "dark", "after": "light" }),
                json!({ "key": "appearance.palette", "before": null, "after": "nord" }),
            ]
        );
    }

    #[test]
    fn tool_schemas_are_closed_objects() {
        for tool in list() {
            let schema = &tool["inputSchema"];
            assert_eq!(schema["type"], "object");
            assert_eq!(schema["additionalProperties"], false);
            for r in schema["required"].as_array().unwrap() {
                assert!(schema["properties"].get(r.as_str().unwrap()).is_some());
            }
        }
    }
}
