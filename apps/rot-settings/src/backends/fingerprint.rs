use rot_core::{fingerprint, helper};
use rot_desktop::launch;

use crate::live::Op;

pub const ENROLL: &str = "fprintd-enroll";
const DELETE: &str = "fprintd-delete";

pub fn installed() -> bool {
    rot_sys::tools::find(ENROLL).is_some()
}

pub fn lock_on() -> bool {
    fingerprint::lock_enabled()
}

fn in_terminal(argv: Vec<String>) -> Result<(), String> {
    let line = argv.join(" ");
    launch::launch(&launch::in_terminal(&launch::terminal(), &argv), None)
        .map_err(|e| format!("{e:#}. Run this in a terminal: {line}"))
}

pub fn act(op: &Op) -> Result<(), String> {
    match op {
        Op::FingerprintEnroll => in_terminal(vec![ENROLL.into()]),
        Op::FingerprintRemove => {
            let uid = rot_sys::user::uid();
            let name = rot_sys::user::user_name(uid)
                .ok_or_else(|| "Your user name could not be read.".to_string())?;
            in_terminal(vec![DELETE.into(), name])
        }
        Op::FingerprintLock { on } => helper::run(
            &["fingerprint-lock", if *on { "enable" } else { "disable" }],
            None,
        )
        .map(|_| ()),
        _ => Ok(()),
    }
}
