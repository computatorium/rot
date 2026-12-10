use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rot_desktop::secrets;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use rot_sys::{fsutil, tools, user};

use crate::places::Mount;

const SERVICE: &str = "rot-explorer";
const TIMEOUT: Duration = Duration::from_secs(60);
const GVFS_SMB: [&str; 2] = ["/usr/lib/gvfsd-smb", "/usr/lib/gvfs/gvfsd-smb"];
const GVFS_PREFIX: &str = "smb-share:";
const NOT_CONNECTED: i32 = 107;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Sftp,
    Smb,
    Dav,
    Davs,
}

impl Scheme {
    pub const ALL: [Scheme; 4] = [Scheme::Sftp, Scheme::Smb, Scheme::Dav, Scheme::Davs];

    pub fn title(self) -> &'static str {
        match self {
            Scheme::Sftp => "SFTP (SSH)",
            Scheme::Smb => "SMB (Windows share)",
            Scheme::Dav => "WebDAV",
            Scheme::Davs => "WebDAV (secure)",
        }
    }

    pub fn parse(s: &str) -> Option<Scheme> {
        match s {
            "sftp" | "ssh" => Some(Scheme::Sftp),
            "smb" | "cifs" => Some(Scheme::Smb),
            "webdav" | "dav" => Some(Scheme::Dav),
            "webdavs" | "davs" => Some(Scheme::Davs),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Scheme::Sftp => "sftp",
            Scheme::Smb => "smb",
            Scheme::Dav => "webdav",
            Scheme::Davs => "webdavs",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub scheme: Scheme,
    pub user: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
}

fn clean(s: &str, extra: &str) -> bool {
    !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_alphanumeric() || "._-".contains(c) || extra.contains(c))
}

impl Target {
    pub fn parse(text: &str, user: &str) -> Result<Target, String> {
        let text = text.trim();
        let (scheme, rest) = text
            .split_once("://")
            .ok_or("Start the address with sftp://, smb:// or webdav://.")?;
        let scheme = Scheme::parse(&scheme.to_ascii_lowercase())
            .ok_or("Supported addresses are sftp://, smb://, webdav:// and webdavs://.")?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (from_url, hostport) = authority.rsplit_once('@').unwrap_or(("", authority));
        let user = if from_url.is_empty() {
            user.trim()
        } else {
            from_url
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if !p.contains(']') => (
                h,
                Some(p.parse::<u16>().map_err(|_| "The port is not a number.")?),
            ),
            _ => (hostport, None),
        };
        Target::from_parts(scheme, user, host, port, path)
    }

    pub fn from_parts(
        scheme: Scheme,
        user: &str,
        host: &str,
        port: Option<u16>,
        path: &str,
    ) -> Result<Target, String> {
        let (user, host, path) = (user.trim(), host.trim(), path.trim());
        if user.contains(':') {
            return Err("Enter the password in the password field, not in the user name.".into());
        }
        if host.is_empty() || !clean(host.trim_matches(['[', ']']), ":") {
            return Err("The server name is not valid.".into());
        }
        if !clean(user, "@\\$") {
            return Err("The user name has characters that cannot be used.".into());
        }
        if scheme == Scheme::Smb {
            if path.split('/').next().is_none_or(str::is_empty) {
                return Err("Add the share to the path, for example share/folder.".into());
            }
            if path.contains(',') {
                return Err("The share name cannot contain a comma.".into());
            }
        }
        Ok(Target {
            scheme,
            user: user.to_string(),
            host: host.trim_matches(['[', ']']).to_string(),
            port,
            path: path.trim_matches('/').to_string(),
        })
    }

    pub fn url(&self) -> String {
        let user = if self.user.is_empty() {
            String::new()
        } else {
            format!("{}@", self.user)
        };
        let port = self.port.map_or_else(String::new, |p| format!(":{p}"));
        format!(
            "{}://{user}{}{port}/{}",
            self.scheme.id(),
            self.host_text(),
            self.path
        )
    }

    pub fn host_text(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    pub fn label(&self) -> String {
        match self.scheme {
            Scheme::Smb => format!("{} on {}", self.share(), self.host_text()),
            _ => self.host.clone(),
        }
    }

    fn share(&self) -> &str {
        self.path.split('/').next().unwrap_or_default()
    }

    fn subpath(&self) -> &str {
        self.path.split_once('/').map_or("", |(_, rest)| rest)
    }

    fn dir_name(&self) -> String {
        let url = self.url();
        let name: String = url
            .split_once("://")
            .map_or(url.as_str(), |(_, rest)| rest)
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || "._-@".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("{}-{}", self.scheme.id(), name.trim_end_matches('_'))
            .chars()
            .take(80)
            .collect()
    }

    fn uses_gvfs(&self) -> bool {
        self.scheme == Scheme::Smb
            && tools::find("gio").is_some()
            && GVFS_SMB.iter().any(|p| Path::new(p).exists())
    }

    fn root(&self) -> Option<PathBuf> {
        if self.uses_gvfs() {
            Some(fsutil::xdg_runtime_dir()?.join("gvfs").join(format!(
                "{GVFS_PREFIX}server={},share={}",
                self.host.to_lowercase(),
                self.share().to_lowercase()
            )))
        } else {
            Some(mounts_dir()?.join(self.dir_name()))
        }
    }

    pub fn location(&self) -> Option<PathBuf> {
        let root = self.root()?;
        Some(match self.scheme {
            Scheme::Smb if !self.subpath().is_empty() => root.join(self.subpath()),
            _ => root,
        })
    }
}

pub fn mounts_dir() -> Option<PathBuf> {
    Some(fsutil::xdg_runtime_dir()?.join("rot/mounts"))
}

fn attrs(url: &str) -> [(&str, &str); 2] {
    [("service", SERVICE), ("server", url)]
}

pub fn remember(target: &Target, password: &Secret) -> Result<(), String> {
    let url = target.url();
    async_io::block_on(async {
        let c = secrets::Client::open().await?;
        c.delete(&attrs(&url)).await?;
        c.store(
            &format!("Explorer server {}", target.label()),
            &attrs(&url),
            password,
        )
        .await
    })
    .map_err(|e| format!("The password could not be saved: {e}."))
}

pub fn recall(target: &Target) -> Option<Secret> {
    let url = target.url();
    async_io::block_on(async { secrets::Client::open().await?.lookup(&attrs(&url)).await })
        .ok()
        .flatten()
}

fn with_newline(secret: &Secret) -> Secret {
    let mut s = secret.clone();
    s.push('\n');
    s
}

fn run(cmd: &Cmd, what: &str) -> Result<String, String> {
    let end = Instant::now() + TIMEOUT;
    let done = cmd
        .capture_until(&move || Instant::now() > end)
        .map_err(|e| format!("{e:#}"))?;
    if done.success() {
        Ok(done.stdout_str())
    } else {
        Err(done.describe_failure(what))
    }
}

fn tool(name: &str, package: &str) -> Result<Cmd, String> {
    Cmd::tool(name).map_err(|_| format!("{name} is not installed. Install {package} to connect."))
}

fn prepare(root: &Path) -> Result<(), String> {
    if let Err(e) = std::fs::metadata(root)
        && e.raw_os_error() == Some(NOT_CONNECTED)
    {
        unmount_fuse(root)?;
    }
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))
}

pub fn connect(
    target: &Target,
    password: Option<&Secret>,
    mounts: &[Mount],
) -> Result<PathBuf, String> {
    let root = target
        .root()
        .ok_or("There is no runtime folder to mount in.")?;
    let location = target.location().unwrap_or_else(|| root.clone());
    let gvfs = target.uses_gvfs();
    if mounts.iter().any(|m| m.mountpoint == root) || (gvfs && root.exists()) {
        return Ok(location);
    }
    let password = password.filter(|p| !p.is_empty());
    if gvfs {
        gio_mount(target, password)?;
        return Ok(location);
    }
    prepare(&root)?;
    let result = match target.scheme {
        Scheme::Sftp => sshfs(target, &root, password),
        Scheme::Smb => cifs(target, &root, password),
        Scheme::Dav | Scheme::Davs => rclone(target, &root, password),
    };
    if let Err(why) = result {
        let _ = std::fs::remove_dir(&root);
        return Err(why);
    }
    Ok(location)
}

fn sshfs(t: &Target, root: &Path, password: Option<&Secret>) -> Result<(), String> {
    let user = if t.user.is_empty() {
        String::new()
    } else {
        format!("{}@", t.user)
    };
    let host = t.host_text();
    let mut opts = String::from(
        "reconnect,ServerAliveInterval=15,ConnectTimeout=15,StrictHostKeyChecking=accept-new",
    );
    if let Some(p) = t.port {
        opts.push_str(&format!(",port={p}"));
    }
    opts.push_str(if password.is_some() {
        ",password_stdin"
    } else {
        ",BatchMode=yes"
    });
    let mut cmd = tool("sshfs", "sshfs")?
        .arg(format!("{user}{host}:/{}", t.path))
        .arg(root)
        .arg("-o")
        .arg(opts);
    if let Some(p) = password {
        cmd = cmd.stdin_secret(with_newline(p));
    }
    run(&cmd, "sshfs").map(drop)
}

fn cifs(t: &Target, root: &Path, password: Option<&Secret>) -> Result<(), String> {
    let gid = std::fs::metadata(root).map_or(0, |m| m.gid());
    let mut opts = format!("uid={},gid={gid},iocharset=utf8,nosuid,nodev", user::uid());
    if t.user.is_empty() {
        opts.push_str(",guest");
    } else {
        opts.push_str(&format!(",user={}", t.user));
    }
    if let Some(p) = t.port {
        opts.push_str(&format!(",port={p}"));
    }
    let program = tool("mount.cifs", "cifs-utils")?;
    let mut cmd = tool("pkexec", "polkit")?
        .arg("env")
        .arg("LC_ALL=C")
        .arg(program.program())
        .arg(format!("//{}/{}", t.host_text(), t.share()))
        .arg(root)
        .arg("-o")
        .arg(opts);
    if let Some(p) = password.filter(|_| !t.user.is_empty()) {
        cmd = cmd.stdin_secret(with_newline(p));
    }
    run(&cmd, "mount.cifs").map(drop)
}

fn gio_mount(t: &Target, password: Option<&Secret>) -> Result<(), String> {
    if t.user.is_empty() {
        return Err("Enter a user name for this share.".into());
    }
    let mut answers = Secret::new("\n".into());
    if let Some(p) = password {
        for c in p.expose().chars() {
            answers.push(c);
        }
    }
    answers.push('\n');
    let cmd = tool("gio", "gvfs")?
        .arg("mount")
        .arg(format!("smb://{}@{}/{}", t.user, t.host_text(), t.share()))
        .stdin_secret(answers);
    run(&cmd, "gio mount").map(drop)
}

fn rclone(t: &Target, root: &Path, password: Option<&Secret>) -> Result<(), String> {
    let scheme = if t.scheme == Scheme::Davs {
        "https"
    } else {
        "http"
    };
    let port = t.port.map_or_else(String::new, |p| format!(":{p}"));
    let mut cmd = tool("rclone", "rclone")?
        .arg("mount")
        .arg(":webdav:")
        .arg(root)
        .arg("--webdav-url")
        .arg(format!("{scheme}://{}{port}/{}", t.host_text(), t.path))
        .arg("--vfs-cache-mode")
        .arg("writes")
        .arg("--daemon");
    if !t.user.is_empty() {
        cmd = cmd.arg("--webdav-user").arg(&t.user);
    }
    if let Some(p) = password {
        let obscure = tool("rclone", "rclone")?
            .arg("obscure")
            .arg("-")
            .stdin_secret(p.clone());
        let obscured = Secret::new(run(&obscure, "rclone obscure")?.trim().to_string());
        cmd = cmd.env("RCLONE_WEBDAV_PASS", obscured.expose());
    }
    run(&cmd, "rclone mount").map(drop)
}

fn unmount_fuse(root: &Path) -> Result<(), String> {
    let program = ["fusermount3", "fusermount"]
        .into_iter()
        .find(|n| tools::find(n).is_some())
        .ok_or("fusermount is not installed. Install fuse3 to unmount.")?;
    let cmd = tool(program, "fuse3")?.arg("-u").arg("-z").arg(root);
    run(&cmd, program).map(drop)
}

pub fn disconnect(m: &Mount) -> Result<(), String> {
    match m.fstype.as_str() {
        "gvfs" => {
            let cmd = tool("gio", "gvfs")?.arg("mount").arg("-u").arg(&m.source);
            run(&cmd, "gio mount").map(drop)?;
        }
        "cifs" | "smb3" => {
            rot_sys::process::run_elevated("umount", &[&m.mountpoint.to_string_lossy()])?;
        }
        _ => unmount_fuse(&m.mountpoint)?,
    }
    if mounts_dir().is_some_and(|d| m.mountpoint.starts_with(d)) {
        let _ = std::fs::remove_dir(&m.mountpoint);
    }
    Ok(())
}

pub fn gvfs_mounts() -> Vec<Mount> {
    let Some(dir) = fsutil::xdg_runtime_dir().map(|d| d.join("gvfs")) else {
        return Vec::new();
    };
    let mut out: Vec<Mount> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let rest = name.strip_prefix(GVFS_PREFIX)?;
            let field = |k: &str| {
                rest.split(',')
                    .find_map(|f| f.strip_prefix(k))
                    .map(str::to_string)
            };
            let (server, share) = (field("server=")?, field("share=")?);
            Some(Mount {
                mountpoint: e.path(),
                source: format!("smb://{server}/{share}"),
                fstype: "gvfs".into(),
                label: format!("{share} on {server}"),
                removable: false,
            })
        })
        .collect();
    out.sort_by(|a, b| a.mountpoint.cmp(&b.mountpoint));
    out
}
