use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use anyhow::{Context, Result, bail};
use rot_sys::secret::{Secret, wipe_bytes};
use serde::{Deserialize, Serialize};

const MAX_REPLY: usize = 1 << 20;

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request<'a> {
    CreateSession {
        username: &'a str,
    },
    PostAuthMessageResponse {
        response: Option<&'a str>,
    },
    StartSession {
        cmd: &'a [String],
        env: &'a [String],
    },
    CancelSession,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Prompt {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    AuthError,
    Error,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Success,
    Error {
        error_type: Failure,
        description: String,
    },
    AuthMessage {
        auth_message_type: Prompt,
        auth_message: String,
    },
}

pub struct Client {
    stream: UnixStream,
}

impl Client {
    pub fn connect() -> Result<Client> {
        let path = std::env::var_os("GREETD_SOCK")
            .context("GREETD_SOCK is not set: rot-greeter is started by greetd")?;
        let stream = UnixStream::connect(&path)
            .with_context(|| format!("connecting to {}", path.to_string_lossy()))?;
        Ok(Client { stream })
    }

    fn call(&mut self, request: &Request<'_>) -> Result<Reply> {
        let mut body = serde_json::to_vec(request)?;
        let sent = self
            .stream
            .write_all(&u32::try_from(body.len())?.to_ne_bytes())
            .and_then(|()| self.stream.write_all(&body));
        wipe_bytes(&mut body);
        sent.context("writing to greetd")?;
        let mut len = [0u8; 4];
        self.stream
            .read_exact(&mut len)
            .context("reading from greetd")?;
        let len = u32::from_ne_bytes(len) as usize;
        if len > MAX_REPLY {
            bail!("greetd sent a reply of {len} bytes");
        }
        let mut reply = vec![0u8; len];
        self.stream
            .read_exact(&mut reply)
            .context("reading from greetd")?;
        serde_json::from_slice(&reply).context("greetd sent a reply that is not understood")
    }

    pub fn create_session(&mut self, user: &str) -> Result<Reply> {
        self.call(&Request::CreateSession { username: user })
    }

    pub fn respond(&mut self, answer: Option<&Secret>) -> Result<Reply> {
        self.call(&Request::PostAuthMessageResponse {
            response: answer.map(Secret::expose),
        })
    }

    pub fn start_session(&mut self, cmd: &[String], env: &[String]) -> Result<Reply> {
        self.call(&Request::StartSession { cmd, env })
    }

    pub fn cancel_session(&mut self) -> Result<Reply> {
        self.call(&Request::CancelSession)
    }
}
