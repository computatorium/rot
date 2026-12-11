use std::path::Path;
use std::time::Duration;

use crate::cancel::CancelToken;
use crate::process::Cmd;
use crate::secret::Secret;

#[derive(Debug)]
pub enum HttpError {
    Tool(String),
    Transport(String),
    Unauthorized,
    NotFound,
    Status(u16, &'static str),
    Decode(String),
    Disk(String),
    Cancelled,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Tool(m) => write!(f, "curl is not available: {m}"),
            HttpError::Transport(m) => write!(f, "the request could not be made: {m}"),
            HttpError::Unauthorized => f.write_str("the server refused the credentials"),
            HttpError::NotFound => f.write_str("the server has nothing at that address"),
            HttpError::Status(c, w) => write!(f, "the server answered {c} to {w}"),
            HttpError::Decode(m) => write!(f, "the answer is not understood: {m}"),
            HttpError::Disk(m) => write!(f, "the file could not be written: {m}"),
            HttpError::Cancelled => f.write_str("the transfer was cancelled"),
        }
    }
}

impl std::error::Error for HttpError {}

pub type Result<T> = std::result::Result<T, HttpError>;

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
    agent: &'a str,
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
            agent: "rot",
        }
    }

    pub fn agent(mut self, agent: &'a str) -> Request<'a> {
        self.agent = agent;
        self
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
    let mut cmd = Cmd::tool("curl").map_err(|e| HttpError::Tool(format!("{e:#}")))?;
    if req.headers.is_empty() {
        cmd = cmd.args(["-L", "--proto-redir", scheme]);
    }
    Ok(cmd
        .args([
            "-sS",
            "-K",
            "-",
            "--proto",
            scheme,
            "--max-redirs",
            if req.headers.is_empty() { "3" } else { "0" },
            "--max-filesize",
            &max.to_string(),
            "--max-time",
            &timeout.as_secs().to_string(),
            "-A",
            req.agent,
            "-X",
            req.method.verb(),
            "-H",
            "Expect:",
        ])
        .stdin_secret(config(req.url, req.headers)))
}

fn status_error(code: u16, what: &'static str) -> HttpError {
    match code {
        401 | 403 => HttpError::Unauthorized,
        404 => HttpError::NotFound,
        c => HttpError::Status(c, what),
    }
}

pub fn body(req: &Request<'_>, what: &'static str, max: usize) -> Result<Vec<u8>> {
    let cmd = base(req, max as u64, req.timeout)?
        .args(["-w", "\n%{http_code}"])
        .max_output(max.saturating_add(16));
    let done = cmd
        .capture(req.cancel)
        .map_err(|e| HttpError::Transport(format!("{e:#}")))?;
    if done.cancelled {
        return Err(HttpError::Cancelled);
    }
    if !done.success() {
        return Err(HttpError::Transport(done.describe_failure(what)));
    }
    let out: &[u8] = &done.stdout;
    let cut = out
        .iter()
        .rposition(|b| *b == b'\n')
        .ok_or_else(|| HttpError::Decode("no status line".into()))?;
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
        .map_err(|e| HttpError::Transport(format!("{e:#}")))?;
    let cleanup = || {
        let _ = std::fs::remove_file(&part);
    };
    if done.cancelled {
        cleanup();
        return Err(HttpError::Cancelled);
    }
    if !done.success() {
        cleanup();
        return Err(HttpError::Transport(done.describe_failure(what)));
    }
    let code = done.stdout_str().trim().parse::<u16>().unwrap_or(0);
    if !(200..300).contains(&code) {
        cleanup();
        return Err(status_error(code, what));
    }
    std::fs::rename(&part, dest).map_err(|e| {
        cleanup();
        HttpError::Disk(e.to_string())
    })
}
