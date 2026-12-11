use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rot_desktop::notify::{self, Notification, Urgency};

const ASK_FOR: Duration = Duration::from_secs(30);
const ALLOW: &str = "allow";
const DENY: &str = "deny";

static ASKING: Mutex<()> = Mutex::new(());

pub fn program_name(exe: Option<&Path>) -> String {
    exe.and_then(|p| p.file_name()).map_or_else(
        || "A program".to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

pub fn ask(summary: &str, body: &str) -> bool {
    let _turn = ASKING.lock().unwrap_or_else(PoisonError::into_inner);
    let note = Notification::new("Secrets", summary)
        .body(body)
        .icon("dialog-password")
        .action(ALLOW, "Allow")
        .action(DENY, "Deny")
        .urgency(Urgency::Critical)
        .resident(false);
    match notify::show_and_wait(&note, ASK_FOR) {
        Ok((id, answer)) => {
            let _ = notify::close(id);
            answer.as_deref() == Some(ALLOW)
        }
        Err(_) => false,
    }
}
