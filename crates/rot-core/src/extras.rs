use serde::{Deserialize, Serialize};

use crate::step::Step;

const AUR_HELPERS: &[&str] = &["paru", "yay"];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdatesConfig {
    pub flatpak: bool,
    pub aur: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        UpdatesConfig {
            flatpak: true,
            aur: false,
        }
    }
}

pub fn steps(cfg: &UpdatesConfig) -> Vec<Step> {
    let mut v = Vec::new();
    if cfg.flatpak && rot_sys::tools::find("flatpak").is_some() {
        v.push(Step::new(
            "Update Flatpak applications",
            ["flatpak", "update", "--noninteractive"],
        ));
    }
    if cfg.aur
        && let Some(h) = AUR_HELPERS
            .iter()
            .find(|h| rot_sys::tools::find(h).is_some())
    {
        v.push(Step::new("Update AUR packages (review each PKGBUILD)", [*h, "-Sua"]).interactive());
    }
    v
}
