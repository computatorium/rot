use crate::engine::Prepared;
use crate::flow::packages::packages;

pub struct Where<'a> {
    pub kind: &'a str,
    pub disk: &'a str,
}

pub fn rows(p: &Prepared, at: Option<Where>) -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Some(a) = at {
        v.push(("Disk", a.disk.to_string()));
        v.push(("Installation type", a.kind.to_string()));
    }
    if let Some(s) = &p.cfg.storage {
        v.push((
            "Encryption",
            if s.encrypt { "On" } else { "Off" }.to_string(),
        ));
        v.push(("File system", s.filesystem.id().to_string()));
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
