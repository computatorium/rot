use std::fs;
use std::path::{Path, PathBuf};

use rot_kdbx::Value;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;

use super::{Record, SECRET_OUTPUT, run, tool_error};
use crate::edit::EntryDraft;
use crate::error::{Result, VaultError};

const EXTENSION: &str = "gpg";
const OTP_SCHEME: &str = "otpauth://";
const USER_KEYS: [&str; 4] = ["user", "username", "login", "email"];
const URL_KEYS: [&str; 4] = ["url", "website", "site", "link"];

pub(crate) fn looks_like_store(dir: &Path) -> bool {
    dir.join(".gpg-id").is_file()
}

fn collect(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let mut names: Vec<_> = fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    names.sort_by_key(fs::DirEntry::file_name);
    for entry in names {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            collect(&path, found)?;
        } else if kind.is_file() && path.extension().is_some_and(|e| e == EXTENSION) {
            found.push(path);
        }
    }
    Ok(())
}

fn parse(title: &str, folder: Vec<String>, text: &str) -> Record {
    let mut lines = text.lines();
    let mut draft = EntryDraft {
        title: title.to_string(),
        password: Secret::new(lines.next().unwrap_or_default().to_string()),
        ..EntryDraft::default()
    };
    let mut notes: Vec<&str> = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with(OTP_SCHEME) {
            if draft.otp.is_none() {
                draft.otp = Some(Secret::new(trimmed.to_string()));
            }
            continue;
        }
        match trimmed.split_once(':') {
            Some((key, value))
                if !key.is_empty()
                    && !key.contains(char::is_whitespace)
                    && !value.trim().is_empty() =>
            {
                let lower = key.to_ascii_lowercase();
                let value = value.trim().to_string();
                if USER_KEYS.contains(&lower.as_str()) && draft.username.is_empty() {
                    draft.username = value;
                } else if URL_KEYS.contains(&lower.as_str()) && draft.url.is_empty() {
                    draft.url = value;
                } else {
                    draft.custom.push((key.to_string(), Value::Plain(value)));
                }
            }
            _ => notes.push(line),
        }
    }
    draft.notes = notes.join("\n").trim().to_string();
    Record::new(folder, draft)
}

pub(crate) fn import(
    root: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(Vec<Record>, Vec<String>)> {
    let mut files = Vec::new();
    collect(root, &mut files)?;
    let total = files.len();
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for (done, file) in files.into_iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(VaultError::Invalid("the import was cancelled".into()));
        }
        progress(done, total);
        let relative = file.strip_prefix(root).unwrap_or(&file);
        let title = relative
            .with_extension("")
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder: Vec<String> = relative
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let cmd = Cmd::tool("gpg")
            .map_err(tool_error)?
            .args(["--decrypt", "--batch", "--quiet", "--"])
            .arg(&file)
            .max_output(SECRET_OUTPUT);
        match run(&cmd, cancel, "gpg") {
            Ok(plain) => out.push(parse(&title, folder, &String::from_utf8_lossy(&plain))),
            Err(_) if cancel.is_cancelled() => {
                return Err(VaultError::Invalid("the import was cancelled".into()));
            }
            Err(e) => skipped.push(format!("{}: {e}", relative.display())),
        }
    }
    progress(total, total);
    Ok((out, skipped))
}
