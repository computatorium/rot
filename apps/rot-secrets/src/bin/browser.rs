#![forbid(unsafe_code)]
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use rot_sys::ipc::{self, Order};
use serde_json::json;

const SOCKET: &str = "rot-secrets/browser.sock";
const MAX_MESSAGE: usize = 64 << 10;
const NOT_RUNNING: &[u8] = br#"{"type":"error","error":"Secrets is not running."}"#;
const CHROMIUM: &str = "chrome-extension://";

fn caller() -> Option<String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    args.iter()
        .find(|a| a.starts_with(CHROMIUM))
        .or_else(|| args.get(1))
        .cloned()
}

fn connect(caller: &str) -> Option<UnixStream> {
    let dir = rot_sys::fsutil::xdg_runtime_dir()?;
    let mut stream = UnixStream::connect(dir.join(SOCKET)).ok()?;
    let hello = serde_json::to_vec(&json!({ "type": "hello", "caller": caller })).ok()?;
    ipc::write_frame(&mut stream, &hello, Order::Native).ok()?;
    Some(stream)
}

fn main() -> ExitCode {
    rot_sys::secret::harden_process();
    let Some(caller) = caller() else {
        return ExitCode::FAILURE;
    };
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut vault = connect(&caller);
    while let Ok(Some(request)) = ipc::read_frame(&mut input, MAX_MESSAGE, Order::Native) {
        if vault.is_none() {
            vault = connect(&caller);
        }
        let reply = vault.as_mut().and_then(|v| {
            ipc::write_frame(v, &request, Order::Native).ok()?;
            ipc::read_frame(v, MAX_MESSAGE, Order::Native)
                .ok()
                .flatten()
        });
        let sent = match &reply {
            Some(body) => ipc::write_frame(&mut output, body, Order::Native),
            None => {
                vault = None;
                ipc::write_frame(&mut output, NOT_RUNNING, Order::Native)
            }
        };
        if sent.is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
