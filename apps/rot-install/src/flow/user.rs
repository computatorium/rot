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
            "Choose a user name: lowercase letters, digits, '-' or '_', starting with a letter."
                .into(),
        );
    }
    if !valid_hostname(a.host) {
        return Err("The computer name may use letters, digits and '-'.".into());
    }
    if a.full_name.contains(':') {
        return Err("The full name must not contain ':'.".into());
    }
    if a.pass.is_empty() {
        return Err("Choose a password.".into());
    }
    if a.pass != a.pass2 {
        return Err("The two passwords differ.".into());
    }
    if !a.admin {
        if a.root.is_empty() {
            return Err("Choose a root password (the user is not an administrator).".into());
        }
        if a.root != a.root2 {
            return Err("The two root passwords differ.".into());
        }
    }
    Ok(())
}
