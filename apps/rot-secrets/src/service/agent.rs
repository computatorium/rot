use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rot_desktop::notify::{self, Notification, Urgency};
use rot_vault::agent::{self, Agent, Key, Request};

const SOCKET: &str = "agent.sock";
const MAX_CLIENTS: usize = 64;
const IDLE: Duration = Duration::from_secs(300);
const ASK_FOR: Duration = Duration::from_secs(30);
const ALLOW: &str = "allow";
const MAX_REMEMBERED: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub every_key: bool,
    pub remember: Duration,
}

struct Shared {
    agent: Agent,
    policy: Mutex<Policy>,
    approved: Mutex<HashMap<(PathBuf, Vec<u8>), Instant>>,
    asking: Mutex<()>,
    clients: AtomicUsize,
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
        self.shared
            .approved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

pub fn socket() -> Result<PathBuf, String> {
    Ok(super::runtime_dir()?.join(SOCKET))
}

fn program_name(exe: Option<&Path>) -> String {
    exe.and_then(|p| p.file_name()).map_or_else(
        || "A program".to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl Shared {
    fn policy(&self) -> Policy {
        *self.policy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remembered(&self, exe: &Path, key: &Key) -> bool {
        let mut approved = self.approved.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        approved.retain(|_, until| *until > now);
        approved.contains_key(&(exe.to_path_buf(), key.public().to_vec()))
    }

    fn remember(&self, exe: PathBuf, key: &Key, policy: Policy) {
        if policy.remember.is_zero() {
            return;
        }
        let mut approved = self.approved.lock().unwrap_or_else(PoisonError::into_inner);
        if approved.len() < MAX_REMEMBERED {
            approved.insert(
                (exe, key.public().to_vec()),
                Instant::now() + policy.remember,
            );
        }
    }

    fn approve(&self, exe: Option<&Path>, key: &Key) -> bool {
        let policy = self.policy();
        if !policy.every_key && !key.confirm() {
            return true;
        }
        if let Some(exe) = exe
            && !key.confirm()
            && self.remembered(exe, key)
        {
            return true;
        }
        let _turn = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        let program = program_name(exe);
        let name = if key.comment().is_empty() {
            key.fingerprint()
        } else {
            key.comment().to_string()
        };
        let mut body = format!("{program} wants to sign in with the SSH key {name}.");
        if let Some(path) = exe {
            body.push_str(&format!("\n{}", path.display()));
        }
        let note = Notification::new("Secrets", "Allow use of an SSH key?")
            .body(&body)
            .icon("dialog-password")
            .action(ALLOW, "Allow")
            .action("deny", "Deny")
            .urgency(Urgency::Critical)
            .resident(false);
        let allowed = match notify::show_and_wait(&note, ASK_FOR) {
            Ok((id, answer)) => {
                let _ = notify::close(id);
                answer.as_deref() == Some(ALLOW)
            }
            Err(_) => false,
        };
        if allowed
            && let Some(exe) = exe
            && !key.confirm()
        {
            self.remember(exe.to_path_buf(), key, policy);
        }
        allowed
    }

    fn answer(&self, request: Request, exe: Option<&Path>) -> Vec<u8> {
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
                if !self.approve(exe, &key) {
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
            Request::Unsupported => agent::failure(),
        }
    }

    fn serve(&self, mut stream: UnixStream) {
        let Ok(peer) = rot_sys::ipc::peer(&stream) else {
            return;
        };
        if peer.uid != rot_sys::user::euid() {
            return;
        }
        let exe = peer.exe();
        let _ = stream.set_read_timeout(Some(IDLE));
        while let Ok(Some(message)) = agent::read_message(&mut stream) {
            let reply = match agent::parse_request(&message) {
                Ok(request) => self.answer(request, exe.as_deref()),
                Err(_) => agent::failure(),
            };
            if stream.write_all(&reply).is_err() {
                return;
            }
        }
    }
}

struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept(shared: &Arc<Shared>, stream: UnixStream) {
    if shared.clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
        shared.clients.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let shared = shared.clone();
    let spawned = std::thread::Builder::new()
        .name("secrets-agent-client".into())
        .spawn(move || {
            let _slot = Slot(&shared.clients);
            shared.serve(stream);
        });
    if spawned.is_err() {
        eprintln!("rot-secrets: cannot serve an SSH agent client");
    }
}

pub fn start(agent: Agent, policy: Policy) -> Result<Handle, String> {
    let path = socket()?;
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            return Err("another SSH agent already listens on the Secrets socket".into());
        }
        let _ = std::fs::remove_file(&path);
    }
    let listener = UnixListener::bind(&path)
        .map_err(|e| format!("cannot listen on {}: {e}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot protect {}: {e}", path.display()))?;
    let shared = Arc::new(Shared {
        agent,
        policy: Mutex::new(policy),
        approved: Mutex::new(HashMap::new()),
        asking: Mutex::new(()),
        clients: AtomicUsize::new(0),
    });
    let handle = Handle {
        shared: shared.clone(),
    };
    std::thread::Builder::new()
        .name("secrets-agent".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                accept(&shared, stream);
            }
        })
        .map_err(|e| format!("cannot start the SSH agent: {e}"))?;
    Ok(handle)
}
