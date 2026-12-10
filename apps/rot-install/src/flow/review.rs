use rot_storage::lsblk::device_name;

use crate::engine::Prepared;
use crate::flow::packages::packages;

pub fn confirmed(input: &str, p: &Prepared) -> bool {
    input.trim() == p.confirm_word()
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

pub fn rows(p: &Prepared) -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Some(plan) = &p.plan {
        let disks: Vec<String> = plan
            .disks
            .iter()
            .map(|d| format!("{} ({})", device_name(d.model.as_deref(), &d.path), d.path))
            .collect();
        v.push(("Disk", disks.join(", ")));
        v.push(("Installation type", sentence(plan.request.mode.name())));
    }
    if let Some(s) = &p.cfg.storage {
        v.push((
            "Encryption",
            if s.encrypt { "On" } else { "Off" }.to_string(),
        ));
        v.push(("File system", s.filesystem.id().to_string()));
    }
    let on_off = |b: bool| if b { "On" } else { "Off" }.to_string();
    v.push(("Secure Boot setup", on_off(p.cfg.security.secure_boot)));
    if p.cfg.storage.as_ref().is_some_and(|s| s.encrypt) {
        v.push(("TPM unlock", on_off(p.cfg.security.tpm2_unlock)));
    }
    let u = &p.cfg.user;
    v.push((
        "Account",
        format!(
            "{}, {}",
            u.name,
            if u.admin {
                "administrator"
            } else {
                "standard user"
            }
        ),
    ));
    v.push(("Software", packages(p.sel.repo.len())));
    v.push(("Language", p.cfg.locale.clone()));
    v.push(("Keyboard", p.cfg.keymap.clone()));
    v.push(("Time zone", p.cfg.timezone.clone()));
    v
}
