use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rot_sys::ipc::{self, Caller, Listener, Order, Peer};
use rot_vault::agent::{self, Agent, Binding, Key, MAX_MESSAGE, Payload, Request};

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
    program: String,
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
    connection: u64,
    caller: Caller,
    program: String,
    bindings: Vec<Binding>,
}

enum Use {
    Login {
        user: String,
        binding: Option<Binding>,
    },
    Signature(String),
    Data,
}

impl Client {
    fn forwarded(&self) -> bool {
        self.bindings.iter().any(|b| b.forwarding)
    }

    fn bind(&mut self, binding: Binding) -> bool {
        let duplicate = self
            .bindings
            .iter()
            .any(|b| b.session_id == binding.session_id);
        let closed = self.bindings.iter().any(|b| !b.forwarding);
        if duplicate || closed || self.bindings.len() >= MAX_BINDINGS {
            return false;
        }
        self.bindings.push(binding);
        true
    }

    fn classify(&self, data: &[u8], public: &[u8]) -> Option<Use> {
        let payload = agent::payload(data);
        let Some(last) = self.bindings.last() else {
            return Some(match payload {
                Payload::Login { user, .. } => Use::Login {
                    user,
                    binding: None,
                },
                Payload::Signature { namespace } => Use::Signature(namespace),
                Payload::Data => Use::Data,
            });
        };
        match payload {
            Payload::Login {
                session_id,
                user,
                key,
                host_key,
            } if session_id == last.session_id
                && key == public
                && host_key.as_ref().is_none_or(|h| *h == last.host_key) =>
            {
                Some(Use::Login {
                    user,
                    binding: Some(last.clone()),
                })
            }
            _ => None,
        }
    }

    fn route(&self) -> String {
        let hops: Vec<String> = self
            .bindings
            .iter()
            .map(|b| {
                let names = b.host_names();
                if names.is_empty() {
                    format!("unknown host {}", b.fingerprint())
                } else {
                    names.join(", ")
                }
            })
            .collect();
        hops.join(" \u{2192} ")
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

    fn approve(&self, client: &Client, key: &Key, what: Use) -> bool {
        let policy = self.policy();
        let forwarded = client.forwarded();
        let bound_login = matches!(
            &what,
            Use::Login {
                binding: Some(_),
                ..
            }
        );
        let quiet = bound_login && !forwarded && !key.confirm();
        let which = Remembered {
            program: client.program.clone(),
            key: key.public().to_vec(),
            host: client
                .bindings
                .last()
                .map(|b| b.host_key.clone())
                .unwrap_or_default(),
        };
        if quiet && (!policy.every_key || self.remembered(&which)) {
            return true;
        }
        let name = if key.comment().is_empty() {
            key.fingerprint()
        } else {
            key.comment().to_string()
        };
        let mut details = approve::describe(&client.caller);
        details.push(("Key".to_string(), name.clone()));
        let (action, kind) = match &what {
            Use::Login {
                user,
                binding: Some(_),
            } => (format!("Sign in as {user}"), "login"),
            Use::Login {
                user,
                binding: None,
            } => (
                format!("Sign in as {user}; the program did not say to which host"),
                "unbound login",
            ),
            Use::Signature(namespace) if !namespace.is_empty() => (
                format!("Sign data for \u{201c}{namespace}\u{201d}"),
                "signature",
            ),
            Use::Signature(_) => ("Sign data".to_string(), "signature"),
            Use::Data => ("Sign arbitrary data".to_string(), "data"),
        };
        details.push(("Request".to_string(), action.clone()));
        if !client.bindings.is_empty() {
            let label = if forwarded { "Route" } else { "Host" };
            details.push((label.to_string(), client.route()));
        }
        if forwarded {
            details.push((
                "Forwarded".to_string(),
                "Yes: a remote machine is using your agent through this connection".to_string(),
            ));
        }
        let allowed = self.approver.ask(approve::Ask {
            title: "Allow use of an SSH key?".to_string(),
            allow: "Allow".to_string(),
            details,
            connection: client.connection,
            program: client.program.clone(),
            subject: format!(
                "ssh\n{}\n{}\n{kind}\n{action}\n{}",
                client.program,
                name,
                client.route()
            ),
        });
        if allowed && quiet {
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
                let Some(what) = client.classify(&data, &public) else {
                    return agent::failure();
                };
                if !self.approve(client, &key, what) {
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
                if client.bind(binding) {
                    agent::success()
                } else {
                    agent::failure()
                }
            }
            Request::Unsupported => agent::failure(),
        }
    }

    fn serve(&self, mut stream: UnixStream, _peer: Peer) {
        let caller = ipc::caller(&stream).unwrap_or_default();
        let mut client = Client {
            connection: approve::connection(),
            program: approve::program_key(&caller),
            caller,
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
