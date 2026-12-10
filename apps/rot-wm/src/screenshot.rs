use std::path::PathBuf;
use std::time::Duration;

use rot_layout::WindowId;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use tracing::warn;

use crate::action::Shot;
use crate::state::Rot;

const TIMEOUT: Duration = Duration::from_secs(30);
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(10);
const FALLBACK_DIR: &str = "Pictures";
const SUBDIR: &str = "Screenshots";

enum Target {
    Output(String),
    Region(String),
    Pick,
}

struct Job {
    target: Target,
    folder: String,
    copy: bool,
    env: Vec<(String, String)>,
}

impl Rot {
    pub fn screenshot(&mut self, shot: Shot, focused: Option<WindowId>) {
        let target = match shot {
            Shot::Area => Some(Target::Pick),
            Shot::Output => self.c.focused_output().map(|o| Target::Output(o.name())),
            Shot::Window => focused
                .and_then(|id| self.c.windows.get(&id))
                .and_then(|w| self.c.space.element_geometry(w))
                .map(|g| {
                    Target::Region(format!("{},{} {}x{}", g.loc.x, g.loc.y, g.size.w, g.size.h))
                }),
        };
        let Some(target) = target else {
            return;
        };
        let s = &self.c.config.raw.screenshot;
        let job = Job {
            target,
            folder: s.folder.clone(),
            copy: s.copy,
            env: self.c.child_env.clone(),
        };
        let spawned = std::thread::Builder::new()
            .name("rot-screenshot".into())
            .spawn(move || {
                if let Err(e) = take(&job) {
                    warn!(error = %e, "screenshot");
                }
            });
        if let Err(e) = spawned {
            warn!(error = %e, "screenshot worker");
        }
    }
}

fn tool(name: &str, env: &[(String, String)]) -> Result<Cmd, String> {
    let mut c = Cmd::tool(name).map_err(|e| format!("{e:#}"))?;
    for (k, v) in env {
        c = c.env(k, v);
    }
    Ok(c.timeout(TIMEOUT))
}

fn pictures() -> PathBuf {
    let home = rot_sys::fsutil::home().unwrap_or_else(|_| PathBuf::from("/"));
    rot_sys::process::run_tool("xdg-user-dir", &["PICTURES"])
        .map(|p| PathBuf::from(p.trim()))
        .ok()
        .filter(|p| p.is_absolute() && *p != home)
        .unwrap_or_else(|| home.join(FALLBACK_DIR))
}

fn folder(configured: &str) -> PathBuf {
    if configured.is_empty() {
        pictures().join(SUBDIR)
    } else {
        PathBuf::from(configured)
    }
}

fn take(job: &Job) -> Result<(), String> {
    let cancel = CancelToken::new();
    let region = match &job.target {
        Target::Pick => {
            let f = tool("slurp", &job.env)?
                .unbounded()
                .capture(&cancel)
                .map_err(|e| format!("{e:#}"))?;
            if !f.success() {
                return Ok(());
            }
            Some(f.stdout_str().trim().to_owned())
        }
        Target::Region(r) => Some(r.clone()),
        Target::Output(_) => None,
    };
    let mut grim = tool("grim", &job.env)?;
    grim = match (&region, &job.target) {
        (Some(r), _) => grim.args(["-g", r]),
        (None, Target::Output(name)) => grim.args(["-o", name]),
        (None, _) => grim,
    };
    let shot = grim
        .args(["-t", "png", "-"])
        .capture(&cancel)
        .map_err(|e| format!("{e:#}"))?;
    if !shot.success() {
        return Err(shot.describe_failure("grim"));
    }
    let dir = folder(&job.folder);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stamp = rot_core::fmt::iso_local(rot_core::fmt::now())
        .replace('T', " ")
        .replace(':', "-");
    let path = dir.join(format!("Screenshot from {stamp}.png"));
    rot_sys::fsutil::atomic_write(&path, &shot.stdout, 0o600).map_err(|e| format!("{e:#}"))?;
    if job.copy {
        let copied = tool("wl-copy", &job.env)?
            .args(["--type", "image/png"])
            .stdin_bytes(shot.stdout.to_vec())
            .timeout(CLIPBOARD_TIMEOUT)
            .capture(&cancel)
            .map_err(|e| format!("{e:#}"))?;
        if !copied.success() {
            return Err(copied.describe_failure("wl-copy"));
        }
    }
    rot_desktop::notify::send(
        "Screenshot",
        "Screenshot saved",
        &path.display().to_string(),
    )
    .map(|_| ())
    .map_err(|e| format!("{e:#}"))
}
