use anyhow::Result;

pub fn apply(component: &str, key: &str) -> Result<()> {
    if component == "rot" && (key == "appearance" || key.starts_with("appearance.")) {
        crate::theme::apply_user()?;
    }
    Ok(())
}
