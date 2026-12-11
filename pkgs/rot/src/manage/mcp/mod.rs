//! `rot mcp`: a Model Context Protocol server (newline-delimited JSON-RPC 2.0
//! on stdio). Tools run the `rot` subcommands in process with captured output.

mod agents;
mod capture;
mod resources;
mod tools;

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use super::Ctx;

pub use agents::{AgentsCommand, run as agents};

/// Revisions with per-request metadata, newest first.
const MODERN: &[&str] = &["2026-07-28"];
/// Revisions with the `initialize` handshake, newest first.
const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// Resource not found before 2026-07-28 (it is INVALID_PARAMS since).
const RESOURCE_NOT_FOUND: i64 = -32002;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";

const INSTRUCTIONS: &str = "Manages this Rot (NixOS) system. Read file:///etc/rot/agents/AGENTS.md \
    first. Tools that change the system only preview by default: set_settings, \
    install_packages, remove_packages and set_theme write rot.json only with write: true and \
    never build; apply builds the result for the next boot (now: true also switches to it); \
    rollback returns to an earlier generation. Look names up with search_options, \
    explain_option, list and search_packages instead of guessing. Show the user each preview \
    and apply only what they asked for. clean deletes old generations only with confirm: true.";

/// A JSON-RPC error.
pub struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn invalid_params(message: impl Into<String>) -> RpcError {
        RpcError::new(INVALID_PARAMS, message)
    }
}

/// The protocol era of one request.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Era {
    Legacy,
    Modern,
}

impl Era {
    pub fn resource_not_found(self, uri: &str) -> RpcError {
        let code = match self {
            Era::Legacy => RESOURCE_NOT_FOUND,
            Era::Modern => INVALID_PARAMS,
        };
        RpcError {
            code,
            message: "Resource not found".to_string(),
            data: Some(json!({ "uri": uri })),
        }
    }
}

struct Shared {
    out: Mutex<File>,
    /// Id of the request being processed.
    running: Mutex<Option<Value>>,
    /// The client cancelled the running request.
    cancelled: AtomicBool,
}

impl Shared {
    fn send(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        if let Ok(mut out) = self.out.lock() {
            let _ = out.write_all(line.as_bytes()).and_then(|()| out.flush());
        }
    }
}

fn server_info() -> Value {
    json!({
        "name": "rot",
        "title": "Rot",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Manage this Rot (NixOS) system",
        "websiteUrl": "https://github.com/computatorium/rot",
    })
}

fn capabilities() -> Value {
    json!({
        "tools": { "listChanged": false },
        "resources": { "listChanged": false, "subscribe": false },
    })
}

fn response(id: Value, result: Result<Value, RpcError>) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(e) => {
            let mut error = json!({ "code": e.code, "message": e.message });
            if let Some(data) = e.data {
                error["data"] = data;
            }
            json!({ "jsonrpc": "2.0", "id": id, "error": error })
        }
    }
}

/// Serve until standard input closes or the process is told to stop.
pub fn serve(ctx: &Ctx) -> Result<()> {
    let (input, output) = capture::take_protocol().context("taking over standard streams")?;
    // A new session has no controlling terminal: sudo cannot take over
    // the harness's interface to ask for a password. Fails harmlessly when
    // this process already leads a process group.
    // SAFETY: setsid has no memory-safety preconditions.
    unsafe {
        libc::setsid();
    }
    let shared = Arc::new(Shared {
        out: Mutex::new(output),
        running: Mutex::new(None),
        cancelled: AtomicBool::new(false),
    });
    let (tx, rx) = mpsc::channel::<Value>();
    {
        let shared = Arc::clone(&shared);
        let cancel = ctx.cancel.clone();
        thread::Builder::new()
            .name("rot-mcp-reader".into())
            .spawn(move || read_messages(input, &shared, &cancel, &tx))
            .context("starting the reader thread")?;
    }

    let mut server = Server { era: Era::Legacy };
    loop {
        let message = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                if ctx.cancel.is_cancelled() {
                    break;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let reply = server.handle(ctx, &shared, message);
        let client_cancelled = shared.cancelled.swap(false, Ordering::SeqCst);
        if let Ok(mut running) = shared.running.lock() {
            *running = None;
        }
        if client_cancelled {
            ctx.cancel.reset();
            continue;
        }
        if let Some(reply) = reply {
            shared.send(&reply);
        }
        if ctx.cancel.is_cancelled() {
            break;
        }
    }
    Ok(())
}

fn read_messages(
    input: File,
    shared: &Shared,
    cancel: &crate::common::cancel::CancelToken,
    tx: &mpsc::Sender<Value>,
) {
    for line in BufReader::new(input).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                shared.send(&response(
                    Value::Null,
                    Err(RpcError::new(PARSE_ERROR, format!("Parse error: {e}"))),
                ));
                continue;
            }
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            (Some("notifications/cancelled"), None) => {
                let target = message.pointer("/params/requestId");
                let running = shared.running.lock().ok().and_then(|r| r.clone());
                if target.is_some() && target == running.as_ref() {
                    shared.cancelled.store(true, Ordering::SeqCst);
                    cancel.cancel();
                }
            }
            (Some("ping"), Some(id))
                if valid_id(&id) && message.get("jsonrpc") == Some(&json!("2.0")) =>
            {
                shared.send(&response(id, Ok(json!({ "resultType": "complete" }))));
            }
            _ => {
                if tx.send(message).is_err() {
                    break;
                }
            }
        }
    }
    // Standard input closed: the main loop answers what was received, then
    // exits; a client that cannot wait sends SIGTERM, which cancels.
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

struct Server {
    /// Era of the last `initialize`, for requests without `_meta`.
    era: Era,
}

impl Server {
    fn handle(&mut self, ctx: &Ctx, shared: &Shared, message: Value) -> Option<Value> {
        let Value::Object(message) = message else {
            return Some(response(
                Value::Null,
                Err(RpcError::new(
                    INVALID_REQUEST,
                    "Invalid Request: expected one JSON-RPC object per line",
                )),
            ));
        };
        let id = message.get("id").cloned();
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return id.map(|id| {
                response(
                    id,
                    Err(RpcError::new(
                        INVALID_REQUEST,
                        "Invalid Request: jsonrpc must be \"2.0\"",
                    )),
                )
            });
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response: this server sends no requests.
            return None;
        };
        let id = id?;
        if !valid_id(&id) {
            return Some(response(
                Value::Null,
                Err(RpcError::new(
                    INVALID_REQUEST,
                    "Invalid Request: id must be a string or an integer",
                )),
            ));
        }
        let params = match message.get("params") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(p)) => p.clone(),
            Some(_) => {
                return Some(response(
                    id,
                    Err(RpcError::invalid_params("params must be an object")),
                ));
            }
        };
        if let Ok(mut running) = shared.running.lock() {
            *running = Some(id.clone());
        }
        let result = self.request(ctx, method, &params);
        Some(response(id, result))
    }

    fn request(
        &mut self,
        ctx: &Ctx,
        method: &str,
        params: &Map<String, Value>,
    ) -> Result<Value, RpcError> {
        let meta = params.get("_meta");
        let era = match meta.and_then(|m| m.get(VERSION_KEY)) {
            None => self.era,
            Some(v) => match v.as_str() {
                Some(version) if MODERN.contains(&version) => {
                    if !meta
                        .and_then(|m| m.get(CAPABILITIES_KEY))
                        .is_some_and(Value::is_object)
                    {
                        return Err(RpcError::invalid_params(format!(
                            "_meta must carry {CAPABILITIES_KEY}"
                        )));
                    }
                    Era::Modern
                }
                _ => {
                    return Err(RpcError {
                        code: UNSUPPORTED_PROTOCOL_VERSION,
                        message: "Unsupported protocol version".to_string(),
                        data: Some(json!({
                            "supported": supported(),
                            "requested": v,
                        })),
                    });
                }
            },
        };
        let mut result = match method {
            "initialize" => self.initialize(params),
            "server/discover" => Ok(json!({
                "supportedVersions": supported(),
                "capabilities": capabilities(),
                "instructions": INSTRUCTIONS,
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": tools::list(),
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            })),
            "tools/call" => tools::call(ctx, params),
            "resources/list" => Ok(json!({
                "resources": resources::list(ctx),
                "ttlMs": 0,
                "cacheScope": "private",
            })),
            "resources/templates/list" => Ok(json!({
                "resourceTemplates": [],
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            })),
            "resources/read" => resources::read(ctx, era, params).map(
                |contents| json!({ "contents": contents, "ttlMs": 0, "cacheScope": "private" }),
            ),
            _ => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("Method not found: {method}"),
            )),
        }?;
        if let Value::Object(map) = &mut result {
            map.insert("resultType".into(), json!("complete"));
            if era == Era::Modern {
                map.insert("_meta".into(), json!({ SERVER_INFO_KEY: server_info() }));
            }
        }
        Ok(result)
    }

    fn initialize(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("initialize needs protocolVersion"))?;
        let version = LEGACY
            .iter()
            .find(|v| **v == requested)
            .copied()
            .unwrap_or(LEGACY[0]);
        self.era = Era::Legacy;
        Ok(json!({
            "protocolVersion": version,
            "capabilities": capabilities(),
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        }))
    }
}

fn supported() -> Vec<&'static str> {
    MODERN.iter().chain(LEGACY).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::cancel::CancelToken;

    fn ctx() -> Ctx {
        Ctx::new(None, None, CancelToken::new()).unwrap()
    }

    fn params(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn modern(extra: Value) -> Map<String, Value> {
        let mut p = params(extra);
        p.insert(
            "_meta".into(),
            json!({ VERSION_KEY: "2026-07-28", CAPABILITIES_KEY: {} }),
        );
        p
    }

    #[test]
    fn initialize_negotiates_a_legacy_revision() {
        let mut s = Server { era: Era::Legacy };
        let r = s
            .request(
                &ctx(),
                "initialize",
                &params(json!({ "protocolVersion": "2025-06-18" })),
            )
            .ok()
            .unwrap();
        assert_eq!(r["protocolVersion"], "2025-06-18");
        assert_eq!(r["resultType"], "complete");
        let r = s
            .request(
                &ctx(),
                "initialize",
                &params(json!({ "protocolVersion": "2099-01-01" })),
            )
            .ok()
            .unwrap();
        assert_eq!(r["protocolVersion"], LEGACY[0]);
    }

    #[test]
    fn modern_requests_carry_version_and_capabilities() {
        let mut s = Server { era: Era::Legacy };
        let r = s
            .request(&ctx(), "server/discover", &modern(json!({})))
            .ok()
            .unwrap();
        assert_eq!(r["supportedVersions"][0], MODERN[0]);
        assert_eq!(r["_meta"][SERVER_INFO_KEY]["name"], "rot");

        let missing = params(json!({ "_meta": { VERSION_KEY: "2026-07-28" } }));
        let e = s.request(&ctx(), "tools/list", &missing).err().unwrap();
        assert_eq!(e.code, INVALID_PARAMS);

        let old = params(json!({ "_meta": { VERSION_KEY: "1900-01-01", CAPABILITIES_KEY: {} } }));
        let e = s.request(&ctx(), "tools/list", &old).err().unwrap();
        assert_eq!(e.code, UNSUPPORTED_PROTOCOL_VERSION);
        assert_eq!(e.data.unwrap()["supported"], json!(supported()));
    }

    #[test]
    fn resource_errors_follow_the_era() {
        let mut s = Server { era: Era::Legacy };
        let uri = json!({ "uri": "file:///etc/shadow" });
        let e = s
            .request(&ctx(), "resources/read", &params(uri.clone()))
            .err()
            .unwrap();
        assert_eq!(e.code, RESOURCE_NOT_FOUND);
        let e = s
            .request(&ctx(), "resources/read", &modern(uri))
            .err()
            .unwrap();
        assert_eq!(e.code, INVALID_PARAMS);
        let e = s.request(&ctx(), "nope", &Map::new()).err().unwrap();
        assert_eq!(e.code, METHOD_NOT_FOUND);
    }
}
