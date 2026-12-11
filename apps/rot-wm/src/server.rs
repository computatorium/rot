use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, Mode, PostAction, Readiness};
use tracing::{debug, info, warn};

use crate::action::Action;
use crate::ipc::{self, Client, Request};
use crate::state::Rot;
use rot_desktop::wm::BindingInfo;

pub fn start(rot: &mut Rot, path: &Path) -> Result<()> {
    let listener = ipc::bind(path).with_context(|| format!("IPC socket {}", path.display()))?;
    rot.c
        .handle
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            |_, l, rot| {
                loop {
                    match l.accept() {
                        Ok((s, _)) => accept(rot, s),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) => {
                            warn!(error = %e, "IPC accept");
                            break;
                        }
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| anyhow!("{e}"))?;
    rot.c.ipc_path = Some(path.to_path_buf());
    info!(socket = %path.display(), "IPC listening");
    Ok(())
}

fn accept(rot: &mut Rot, s: UnixStream) {
    match rot_sys::ipc::peer_uid(&s) {
        Ok(uid) if uid == rot_sys::user::uid() => {}
        Ok(uid) => {
            warn!(uid, "IPC: rejecting a peer with another uid");
            return;
        }
        Err(e) => {
            warn!(error = %e, "IPC: no peer credentials");
            return;
        }
    }
    let Ok(watch) = s.try_clone() else { return };
    let portal = crate::protocols::is_portal_peer(&s);
    if s.set_nonblocking(true).is_err() {
        return;
    }
    let id = rot.c.ipc.next;
    rot.c.ipc.next += 1;
    let token = rot.c.handle.insert_source(
        Generic::new(watch, Interest::BOTH, Mode::Edge),
        move |r, _, rot| {
            ready(rot, id, r);
            Ok(PostAction::Continue)
        },
    );
    let Ok(token) = token else { return };
    let mut c = Client::new(s);
    c.token = Some(token);
    c.portal = portal;
    rot.c.ipc.map.insert(id, c);
    debug!(client = id, "IPC client connected");
}

fn ready(rot: &mut Rot, id: u64, r: Readiness) {
    let Some(c) = rot.c.ipc.map.get_mut(&id) else {
        return;
    };
    if r.writable
        && let Err(e) = c.out.flush(&mut c.stream)
    {
        debug!(client = id, error = %e, "IPC write");
        rot.c.drop_ipc_client(id);
        return;
    }
    if !(r.readable || r.error) {
        return;
    }
    let lines = match c.read_lines() {
        Ok(l) => l,
        Err(e) => {
            let _ = c.send(&ipc::reply_err(&e));
            debug!(client = id, reason = %e, "IPC client closed");
            rot.c.drop_ipc_client(id);
            return;
        }
    };
    for line in lines {
        let reply = handle(rot, id, &line);
        let Some(c) = rot.c.ipc.map.get_mut(&id) else {
            return;
        };
        if let Err(e) = c.send(&reply) {
            warn!(client = id, error = %e, "dropping IPC client");
            rot.c.drop_ipc_client(id);
            return;
        }
    }
}

fn handle(rot: &mut Rot, id: u64, line: &str) -> String {
    let req = match ipc::parse_request(line) {
        Ok(r) => r,
        Err(e) => return ipc::reply_err(&e.to_string()),
    };
    match req {
        Request::Version {} => ipc::reply_ok(json!({
            "protocol": ipc::VERSION,
            "version": env!("CARGO_PKG_VERSION"),
            "socket": rot.c.socket_name,
        })),
        Request::Outputs {} => ipc::reply_ok(rot.c.outputs_json()),
        Request::Windows {} => ipc::reply_ok(rot.c.windows_json()),
        Request::Tags {} => ipc::reply_ok(rot.c.tags_json()),
        Request::Keyboard {} => ipc::reply_ok(rot.keyboard_json()),
        Request::Capturing {} => ipc::reply_ok(rot.capture_json()),
        Request::Bindings {} => ipc::reply(
            &rot.c
                .config
                .bindings
                .iter()
                .map(|b| BindingInfo {
                    keys: b.combo.shown(),
                    action: b.text.clone(),
                    about: b.about(),
                })
                .collect::<Vec<_>>(),
        ),
        Request::Grab { .. } if !rot.c.ipc.map.get(&id).is_some_and(|c| c.portal) => {
            ipc::reply_err("grab: only the Rot shortcuts portal may grab keys")
        }
        Request::Grab { app, shortcuts } => {
            let bindings = &rot.c.config.bindings;
            match rot.c.grabs.set(id, &app, shortcuts, bindings) {
                Ok(v) => ipc::reply(&v),
                Err(e) => ipc::reply_err(&e),
            }
        }
        Request::Ungrab { app } => {
            rot.c.grabs.ungrab(&app);
            ipc::reply_ok(Value::Null)
        }
        Request::Action { action } => match action.parse::<Action>() {
            Ok(a) => match rot.run(a) {
                Ok(()) => ipc::reply_ok(Value::Null),
                Err(e) => ipc::reply_err(&e),
            },
            Err(e) => ipc::reply_err(&e),
        },
        Request::Subscribe { events } => {
            if let Some(c) = rot.c.ipc.map.get_mut(&id) {
                c.subscribe(&events);
            }
            ipc::reply_ok(json!({ "subscribed": events }))
        }
    }
}
