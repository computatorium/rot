use std::fs::File;
use std::io::{Read, Write};
use std::process::ExitCode;

use zeroize::Zeroizing;

pub fn requested() -> bool {
    std::env::var_os(crate::app::keys::backend::ASKPASS_ENV).is_some()
}

pub fn run() -> ExitCode {
    let Ok(mut stdin) = File::open("/dev/stdin") else {
        return ExitCode::FAILURE;
    };
    let mut line: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::new());
    let mut byte = [0u8; 1];
    while let Ok(1) = stdin.read(&mut byte) {
        let [b] = byte;
        if b == b'\n' {
            break;
        }
        line.push(b);
    }
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    if out.write_all(&line).and_then(|()| out.flush()).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
