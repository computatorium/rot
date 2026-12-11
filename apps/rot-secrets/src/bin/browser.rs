use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use zeroize::Zeroizing;

const SOCKET: &str = "rot-secrets/browser.sock";
const MAX_MESSAGE: usize = 64 << 10;
const NOT_RUNNING: &[u8] = br#"{"type":"error","error":"Secrets is not running."}"#;

fn read_frame(from: &mut impl Read) -> Option<Zeroizing<Vec<u8>>> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).ok()?;
    let len = usize::try_from(u32::from_ne_bytes(len)).ok()?;
    if len == 0 || len > MAX_MESSAGE {
        return None;
    }
    let mut body = Zeroizing::new(vec![0u8; len]);
    from.read_exact(&mut body).ok()?;
    Some(body)
}

fn write_frame(to: &mut impl Write, body: &[u8]) -> bool {
    let Ok(len) = u32::try_from(body.len()) else {
        return false;
    };
    to.write_all(&len.to_ne_bytes()).is_ok() && to.write_all(body).is_ok() && to.flush().is_ok()
}

fn connect() -> Option<UnixStream> {
    let dir = rot_sys::fsutil::xdg_runtime_dir()?;
    UnixStream::connect(dir.join(SOCKET)).ok()
}

fn main() -> ExitCode {
    rot_sys::secret::harden_process();
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut vault = connect();
    while let Some(request) = read_frame(&mut input) {
        if vault.is_none() {
            vault = connect();
        }
        let reply = vault.as_mut().and_then(|v| {
            write_frame(v, &request).then_some(())?;
            read_frame(v)
        });
        let sent = match &reply {
            Some(body) => write_frame(&mut output, body),
            None => {
                vault = None;
                write_frame(&mut output, NOT_RUNNING)
            }
        };
        if !sent {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
