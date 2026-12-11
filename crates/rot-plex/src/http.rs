use std::path::Path;
use std::time::Duration;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;

use crate::error::{PlexError, Result};

pub const JSON_MAX: usize = 32 << 20;
pub const IMAGE_MAX: u64 = 16 << 20;
const TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    fn verb(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }
}

pub struct Request<'a> {
    method: Method,
    url: &'a str,
    headers: &'a [(String, Secret)],
    cancel: &'a CancelToken,
    timeout: Duration,
}

impl<'a> Request<'a> {
    pub fn new(
        method: Method,
        url: &'a str,
        headers: &'a [(String, Secret)],
        cancel: &'a CancelToken,
    ) -> Request<'a> {
        Request {
            method,
            url,
            headers,
            cancel,
            timeout: TIMEOUT,
        }
    }

    pub fn within(mut self, timeout: Duration) -> Request<'a> {
        self.timeout = timeout;
        self
    }
}

fn quote(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn config(url: &str, headers: &[(String, Secret)]) -> Secret {
    let mut text = format!("url = \"{}\"\n", quote(url));
    for (k, v) in headers {
        text.push_str(&format!(
            "header = \"{}: {}\"\n",
            quote(k),
            quote(v.expose())
        ));
    }
    Secret::new(text)
}

fn base(req: &Request<'_>, max: u64, timeout: Duration) -> Result<Cmd> {
    let scheme = if req.url.starts_with("https://") {
        "=https"
    } else {
        "=http"
    };
    Ok(Cmd::tool("curl")
        .map_err(|e| PlexError::Tool(format!("{e:#}")))?
        .args([
            "-sS",
            "-K",
            "-",
            "-L",
            "--max-redirs",
            "3",
            "--proto",
            scheme,
            "--proto-redir",
            scheme,
            "--max-filesize",
            &max.to_string(),
            "--max-time",
            &timeout.as_secs().to_string(),
            "-A",
            "rot-plex",
            "-X",
            req.method.verb(),
            "-H",
            "Expect:",
        ])
        .stdin_secret(config(req.url, req.headers)))
}

fn status_error(code: u16, what: &'static str) -> PlexError {
    match code {
        401 | 403 => PlexError::Unauthorized,
        404 => PlexError::NotFound,
        c => PlexError::Status(c, what),
    }
}

pub fn body(req: &Request<'_>, what: &'static str, max: usize) -> Result<Vec<u8>> {
    let cmd = base(req, max as u64, req.timeout)?
        .args(["-w", "\n%{http_code}"])
        .max_output(max.saturating_add(16));
    let done = cmd
        .capture(req.cancel)
        .map_err(|e| PlexError::Transport(format!("{e:#}")))?;
    if done.cancelled {
        return Err(PlexError::Cancelled);
    }
    if !done.success() {
        return Err(PlexError::Transport(done.describe_failure(what)));
    }
    let out: &[u8] = &done.stdout;
    let cut = out
        .iter()
        .rposition(|b| *b == b'\n')
        .ok_or_else(|| PlexError::Decode("no status line".into()))?;
    let (payload, tail) = out.split_at(cut);
    let code = std::str::from_utf8(tail)
        .ok()
        .and_then(|t| t.trim().parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&code) {
        return Err(status_error(code, what));
    }
    Ok(payload.to_vec())
}

pub fn json<T: serde::de::DeserializeOwned>(req: &Request<'_>, what: &'static str) -> Result<T> {
    let bytes = body(req, what, JSON_MAX)?;
    serde_json::from_slice(&bytes).map_err(|e| PlexError::Decode(format!("{what}: {e}")))
}

pub fn send(req: &Request<'_>, what: &'static str) -> Result<()> {
    body(req, what, 1 << 20).map(|_| ())
}

pub fn download(req: &Request<'_>, dest: &Path, max: u64, what: &'static str) -> Result<()> {
    let part = dest.with_extension("part");
    let cmd = base(req, max, req.timeout.max(DOWNLOAD_TIMEOUT))?
        .args(["-w", "%{http_code}", "-o"])
        .arg(&part);
    let done = cmd
        .capture(req.cancel)
        .map_err(|e| PlexError::Transport(format!("{e:#}")))?;
    let cleanup = || {
        let _ = std::fs::remove_file(&part);
    };
    if done.cancelled {
        cleanup();
        return Err(PlexError::Cancelled);
    }
    if !done.success() {
        cleanup();
        return Err(PlexError::Transport(done.describe_failure(what)));
    }
    let code = done.stdout_str().trim().parse::<u16>().unwrap_or(0);
    if !(200..300).contains(&code) {
        cleanup();
        return Err(status_error(code, what));
    }
    std::fs::rename(&part, dest).map_err(|e| {
        cleanup();
        PlexError::Disk(e.to_string())
    })
}
