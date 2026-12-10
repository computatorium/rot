use rot_install::config::{valid_hostname, valid_username};
use rot_sys::secret::Secret;

pub struct Account<'a> {
    pub full_name: &'a str,
    pub name: &'a str,
    pub host: &'a str,
    pub pass: &'a Secret,
    pub pass2: &'a Secret,
    pub admin: bool,
    pub root: &'a Secret,
    pub root2: &'a Secret,
}

pub fn check(a: &Account) -> Result<(), String> {
    if !valid_username(a.name) {
        return Err(
            "Choose a username that uses lowercase letters, digits, - or _, and starts with a letter."
                .into(),
        );
    }
    if !valid_hostname(a.host) {
        return Err("A computer name may use letters, digits and -.".into());
    }
    if a.full_name.contains(':') {
        return Err("The full name cannot contain a colon.".into());
    }
    if a.pass.is_empty() {
        return Err("Choose a password.".into());
    }
    if a.pass != a.pass2 {
        return Err("The passwords do not match.".into());
    }
    if !a.admin {
        if a.root.is_empty() {
            return Err("Choose an administrator password.".into());
        }
        if a.root != a.root2 {
            return Err("The administrator passwords do not match.".into());
        }
    }
    Ok(())
}

pub fn full_name(full: &str, name: &str) -> String {
    match full.trim() {
        "" => name.to_string(),
        f => f.to_string(),
    }
}
