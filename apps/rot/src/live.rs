use anyhow::{Result, anyhow};
use rot_desktop::wm;

pub fn reload_wm() -> Result<()> {
    match wm::socket() {
        Some(sock) => wm::reload_at(&sock).map_err(|e| anyhow!("saved, but {e}")),
        None => Ok(()),
    }
}

pub fn apply(component: &str, key: &str) -> Result<()> {
    match component {
        "wm" => reload_wm(),
        "rot" if key == "appearance" || key.starts_with("appearance.") => {
            crate::theme::apply_user()?;
            reload_wm()
        }
        _ => Ok(()),
    }
}
