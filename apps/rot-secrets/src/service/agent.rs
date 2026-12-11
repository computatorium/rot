use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rot_sys::ipc::{self, Listener, Order, Peer};
use rot_vault::agent::{self, Agent, Binding, Key, MAX_MESSAGE, Request};

use super::approve::{self, Approver};
use super::{ServiceError, runtime_dir};

const SOCKET: &str = "agent.sock";
const MAX_CLIENTS: usize = 64;
const MAX_BINDINGS: usize = 16;
const IDLE: Duration = Duration::from_secs(300);
const MAX_REMEMBERED: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub every_key: bool,
    pub remember: Duration,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Remembered {
    exe: PathBuf,
    key: Vec<u8>,
    host: Vec<u8>,
}

struct Shared {
    agent: Agent,
    approver: Approver,
    policy: Mutex<Policy>,
    approved: Mutex<HashMap<Remembered, Instant>>,
}

#[derive(Clone)]
pub struct Handle {
    shared: Arc<Shared>,
}

impl Handle {
    pub fn set_policy(&self, policy: Policy) {
        *self
            .shared
            .policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = policy;
        self.forget();
    }

    pub fn forget(&self) {
        self.shared
            .approved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

struct Client {
    exe: Option<PathBuf>,
    bindings: Vec<Binding>,
}

impl Client {
    fn forwarded(&self) -> bool {
        self.bindings.iter().any(|b| b.forwarding)
    }

    fn destination(&self) -> Option<&Binding> {
        self.bindings.first()
    }
}

impl Shared {
    fn policy(&self) -> Policy {
        *self.policy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remembered(&self, which: &Remembered) -> bool {
        let mut approved = self.approved.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        approved.retain(|_, until| *until > now);
        approved.contains_key(which)
    }

    fn remember(&self, which: Remembered, policy: Policy) {
        if policy.remember.is_zero() {
            return;
        }
        let mut approved = self.approved.lock().unwrap_or_else(PoisonError::into_inner);
        if approved.len() < MAX_REMEMBERED {
            approved.insert(which, Instant::now() + policy.remember);
        }
    }

    fn approve(&self, client: &Client, key: &Key) -> bool {
        let policy = self.policy();
        let forwarded = client.forwarded();
        if !policy.every_key && !key.confirm() && !forwarded {
            return true;
        }
        let which = client.exe.as_ref().map(|exe| Remembered {
            exe: exe.clone(),
            key: key.public().to_vec(),
            host: client
                .destination()
                .map(|b| b.host_key.clone())
                .unwrap_or_default(),
        });
        let may_remember = !forwarded && !key.confirm();
        if may_remember && which.as_ref().is_some_and(|w| self.remembered(w)) {
            return true;
        }
        let name = if key.comment().is_empty() {
            key.fingerprint()
        } else {
            key.comment().to_string()
        };
        let mut details = vec![
            (
                "Program".to_string(),
                match &client.exe {
                    Some(exe) => format!(
                        "{} ({})",
                        approve::program_name(Some(exe)),
                        exe.display()
                    ),
                    None => approve::program_name(None),
                },
            ),
            ("Key".to_string(), name),
        ];
        match client.destination() {
            Some(b) => {
                let names = b.host_names();
                let host = if names.is_empty() {
                    format!("an unknown host, key {}", b.fingerprint())
                } else {
                    names.join(", ")
                };
                details.push(("Signing in to".to_string(), host));
            }
            None => details.push((
                "Signing in to".to_string(),
                "not stated by the program".to_string(),
            )),
        }
        if forwarded {
            details.push((
                "Forwarded".to_string(),
                "Yes: a remote machine is using your agent through this connection".to_string(),
            ));
        }
        let allowed = self
            .approver
            .ask("Allow use of an SSH key?", "Allow", details);
        if allowed
            && may_remember
            && let Some(which) = which
        {
            self.remember(which, policy);
        }
        allowed
    }

    fn answer(&self, request: Request, client: &mut Client) -> Vec<u8> {
        match request {
            Request::Identities => agent::identities_answer(&self.agent.identities())
                .unwrap_or_else(|_| agent::failure()),
            Request::Sign {
                public,
                data,
                flags,
            } => {
                let Some(key) = self.agent.find(&public) else {
                    return agent::failure();
                };
                if !self.approve(client, &key) {
                    return agent::failure();
                }
                key.sign(&data, flags)
                    .and_then(|s| agent::sign_response(&s))
                    .unwrap_or_else(|_| agent::failure())
            }
            Request::Add(key) => match self.agent.add(key) {
                Ok(()) => agent::success(),
                Err(_) => agent::failure(),
            },
            Request::Remove(public) => {
                if self.agent.remove(&public) {
                    agent::success()
                } else {
                    agent::failure()
                }
            }
            Request::RemoveAll => {
                self.agent.clear();
                agent::success()
            }
            Request::Bind(binding) => {
                if client.bindings.len() >= MAX_BINDINGS {
                    return agent::failure();
                }
                client.bindings.push(binding);
                agent::success()
            }
            Request::Unsupported => agent::failure(),
        }
    }

    fn serve(&self, mut stream: UnixStream, _peer: Peer) {
        let mut client = Client {
            exe: ipc::process(&stream).ok().map(|p| p.exe),
            bindings: Vec::new(),
        };
        let _ = stream.set_read_timeout(Some(IDLE));
        while let Ok(Some(message)) = ipc::read_frame(&mut stream, MAX_MESSAGE, Order::Big) {
            let reply = match agent::parse_request(&message) {
                Ok(request) => self.answer(request, &mut client),
                Err(_) => agent::failure(),
            };
            if ipc::write_frame(&mut stream, &reply, Order::Big).is_err() {
                return;
            }
        }
    }
}

pub fn start(agent: Agent, approver: Approver, policy: Policy) -> Result<Handle, ServiceError> {
    let path = runtime_dir()?.join(SOCKET);
    let listener = Listener::bind(&path).map_err(|e| ServiceError::Socket(path.clone(), e))?;
    let shared = Arc::new(Shared {
        agent,
        approver,
        policy: Mutex::new(policy),
        approved: Mutex::new(HashMap::new()),
    });
    let handle = Handle {
        shared: shared.clone(),
    };
    listener
        .serve("secrets-agent", MAX_CLIENTS, move |stream, peer| {
            shared.serve(stream, peer);
        })
        .map_err(ServiceError::Thread)?;
    Ok(handle)
}
