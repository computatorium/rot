use std::collections::HashMap;
use std::thread;

use anyhow::Result;
use async_channel::Sender;
use futures_lite::StreamExt;
use rot_desktop::abus::{Ev, owner_events, uncached};
use rot_desktop::session;
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Reply};
use rot_sys::secret::Secret;
use rot_sys::user;
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::Msg;

const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const I_AUTHORITY: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT_PATH: &str = "/org/rot/PolicyKit1/AuthenticationAgent";
const HELPER: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";

type Identity = (String, HashMap<String, OwnedValue>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admin {
    pub uid: u32,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Authorized,
    Cancelled,
    Failed,
}

pub struct Begin {
    pub cookie: Secret,
    pub message: String,
    pub action: String,
    pub admins: Vec<Admin>,
    pub done: Sender<Outcome>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Prompt { secret: bool, text: String },
    Info(String),
    Problem(String),
    Success,
    Failure,
    Ended,
}

pub enum Event {
    Begin(Box<Begin>),
    Cancel(Secret),
    Helper(u64, Line),
}

fn parse(line: &str) -> Line {
    let (kind, text) = line.split_once(' ').unwrap_or((line, ""));
    let text = text.trim().to_string();
    match kind {
        "PAM_PROMPT_ECHO_OFF" => Line::Prompt { secret: true, text },
        "PAM_PROMPT_ECHO_ON" => Line::Prompt {
            secret: false,
            text,
        },
        "PAM_TEXT_INFO" => Line::Info(text),
        "PAM_ERROR_MSG" => Line::Problem(text),
        "SUCCESS" => Line::Success,
        _ => Line::Failure,
    }
}

pub struct Helper {
    reply: Reply,
    cancel: CancelToken,
}

impl Helper {
    pub fn start(user: &str, cookie: &Secret, generation: u64, waker: Waker) -> Result<Helper> {
        let cancel = CancelToken::new();
        let (mut lines, mut reply) = Cmd::path(HELPER).arg(user).spawn_conversation(&cancel)?;
        reply.send(cookie)?;
        thread::Builder::new()
            .name("rot-shell polkit".into())
            .spawn(move || {
                while let Some(text) = lines.next_line() {
                    let line = parse(&text);
                    let last = matches!(line, Line::Success | Line::Failure);
                    if !waker.send(Msg::Polkit(Box::new(Event::Helper(generation, line)))) || last {
                        break;
                    }
                }
                lines.finish();
                waker.send(Msg::Polkit(Box::new(Event::Helper(
                    generation,
                    Line::Ended,
                ))));
            })?;
        Ok(Helper { reply, cancel })
    }

    pub fn answer(&mut self, secret: &Secret) -> Result<()> {
        self.reply.send(secret)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(zbus::DBusError, Debug)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Cancelled(String),
    Failed(String),
}

struct Agent {
    tx: Waker,
}

fn admin_of((kind, details): &Identity) -> Option<Admin> {
    if kind != "unix-user" {
        return None;
    }
    let uid = details.get("uid")?.downcast_ref::<u32>().ok()?;
    Some(Admin {
        uid,
        name: user::user_name(uid)?,
    })
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<Identity>,
    ) -> Result<(), AgentError> {
        let admins: Vec<Admin> = identities.iter().filter_map(admin_of).collect();
        if admins.is_empty() {
            return Err(AgentError::Failed("no administrator can authorize".into()));
        }
        let (done, outcome) = async_channel::bounded(1);
        let begin = Begin {
            cookie: Secret::new(cookie),
            message,
            action: action_id,
            admins,
            done,
        };
        if !self
            .tx
            .send(Msg::Polkit(Box::new(Event::Begin(Box::new(begin)))))
        {
            return Err(AgentError::Failed("the shell is closing".into()));
        }
        match outcome.recv().await {
            Ok(Outcome::Authorized) => Ok(()),
            Ok(Outcome::Failed) => Err(AgentError::Failed("authentication failed".into())),
            Ok(Outcome::Cancelled) | Err(_) => {
                Err(AgentError::Cancelled("authentication cancelled".into()))
            }
        }
    }

    fn cancel_authentication(&self, cookie: String) {
        self.tx
            .send(Msg::Polkit(Box::new(Event::Cancel(Secret::new(cookie)))));
    }
}

pub fn setup(
    b: zbus::connection::Builder<'static>,
    tx: Waker,
) -> zbus::Result<zbus::connection::Builder<'static>> {
    b.serve_at(AGENT_PATH, Agent { tx })
}

async fn register(conn: &Connection) -> zbus::Result<()> {
    let session = session::id(conn).await?;
    let subject = (
        "unix-session",
        HashMap::from([("session-id", Value::from(session))]),
    );
    let locale = std::env::var("LANG").unwrap_or_else(|_| "C".into());
    uncached(conn, AUTHORITY, AUTHORITY_PATH, I_AUTHORITY)
        .await?
        .call_method(
            "RegisterAuthenticationAgent",
            &(subject, locale, ObjectPath::try_from(AGENT_PATH)?),
        )
        .await
        .map(|_| ())
}

pub async fn serve(conn: &Connection) -> Result<(), String> {
    let e = |e: zbus::Error| format!("{AUTHORITY}: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let (_, mut events) = owner_events(&dbus, AUTHORITY).await.map_err(e)?;
    register(conn).await.map_err(e)?;
    loop {
        match events.next().await {
            Some(Ev::Owner(true)) => register(conn).await.map_err(e)?,
            Some(_) => {}
            None => return Err("D-Bus connection closed".into()),
        }
    }
}
