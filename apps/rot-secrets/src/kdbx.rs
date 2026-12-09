use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::service::NewItem;

pub fn read(
    path: &Path,
    password: &Zeroizing<String>,
    collection: &str,
) -> Result<Vec<NewItem>, String> {
    let cmd = Cmd::tool("keepassxc-cli")
        .map_err(|_| "Install keepassxc to import KeePass databases.".to_string())?
        .args(["export", "--format", "csv"])
        .arg(path)
        .stdin_secret(Secret::new(format!("{}\n", password.as_str())));
    let mut out = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("{e:#}"))?;
    if !out.success() {
        return Err(out.describe_failure("keepassxc-cli export"));
    }
    let text = Zeroizing::new(out.stdout_str());
    rot_sys::secret::wipe_bytes(&mut out.stdout);
    crate::import::parse(&text, collection)
}
