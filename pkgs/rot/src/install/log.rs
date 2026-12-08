//! Secrets never reach the log: they only travel on a child's standard input.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::common::process::Cmd;

pub const WORK_DIR: &str = "/tmp/rot-install";

/// Refuses symlinks and directories owned by others, so nothing in a shared /tmp can redirect files.
pub fn private_dir(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            if !m.file_type().is_dir() {
                bail!("{} exists and is not a directory", path.display());
            }
            // SAFETY: geteuid cannot fail.
            let uid = unsafe { libc::geteuid() };
            if m.uid() != uid {
                bail!(
                    "{} belongs to another user; remove it or pass other paths",
                    path.display()
                );
            }
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                .with_context(|| format!("restricting {}", path.display()))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            DirBuilder::new()
                .mode(0o700)
                .recursive(false)
                .create(path)
                .with_context(|| format!("creating {}", path.display()))?;
        }
        Err(e) => return Err(e).with_context(|| format!("inspecting {}", path.display())),
    }
    Ok(())
}

#[derive(Clone)]
pub struct Log {
    file: Arc<Mutex<File>>,
    path: PathBuf,
}

fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    format!("{h:02}:{m:02}:{s:02}Z")
}

impl Log {
    pub fn open(path: &Path) -> Result<Log> {
        if let Some(parent) = path.parent()
            && parent == Path::new(WORK_DIR)
        {
            private_dir(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .with_context(|| format!("opening the log {}", path.display()))?;
        let meta = file.metadata()?;
        // SAFETY: geteuid cannot fail.
        if meta.uid() != unsafe { libc::geteuid() } {
            bail!("the log {} belongs to another user", path.display());
        }
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let log = Log {
            file: Arc::new(Mutex::new(file)),
            path: path.to_path_buf(),
        };
        log.line(&format!(
            "==== rot-install {} started ====",
            env!("CARGO_PKG_VERSION")
        ));
        Ok(log)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn line(&self, s: &str) {
        if let Ok(mut f) = self.file.lock() {
            let _ = writeln!(f, "[{}] {s}", timestamp());
        }
    }

    pub fn cmd(&self, c: &Cmd) {
        self.line(&format!("$ {}", c.display()));
    }

    pub fn output(&self, s: &str) {
        if let Ok(mut f) = self.file.lock() {
            let _ = writeln!(f, "  {s}");
        }
    }
}
