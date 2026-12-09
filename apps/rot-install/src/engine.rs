//! Orchestration shared by the TUI and the unattended mode: load the
//! environment, plan, run the phases on a worker thread and report
//! progress from the JSON-lines log.

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;

use anyhow::{Context, Result, anyhow, bail};
use rot_core::catalog::{Catalog, Selection};
use rot_core::hardware::{Detected, Rules};
use rot_install::config::{Facts, InstallConfig, StorageChoice};
use rot_install::system::{
    Inputs, Install, LOG_PATH, ROOT_SECRET, TargetFiles, USER_SECRET, check_user_free,
    firstboot_packages, firstboot_steps, missing_rot_repo,
};
use rot_storage::{
    DiscoverOptions, Executor, Ids, LUKS_SECRET, Plan, Snapshot, Step, StepInput, SystemRunner,
    discover, execute, run_steps,
};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

/// The Rot repository copy on the live medium (`ci/rot-dev.py iso`).
pub const LIVE_REPO: &str = "/opt/rot/repo";

/// Everything read once from the live system.
pub struct Env {
    pub catalog: Catalog,
    pub rules: Rules,
    pub facts: Facts,
    pub live_pacman_conf: String,
    pub dry_run: bool,
    pub firstboot: bool,
    pub log_path: PathBuf,
    /// Rot repository server for pacstrap (`--rot-repo`, or the live copy).
    pub rot_repo: Option<String>,
}

impl Env {
    pub fn load(
        dry_run: bool,
        firstboot: bool,
        log_path: PathBuf,
        rot_repo: Option<String>,
    ) -> Result<Env> {
        let rot_repo = rot_repo.or_else(|| {
            Path::new(LIVE_REPO)
                .join("rot.db")
                .exists()
                .then(|| format!("file://{LIVE_REPO}"))
        });
        Ok(Env {
            catalog: Catalog::system()?,
            rules: Rules::system()?,
            facts: rot_install::facts::gather(),
            live_pacman_conf: std::fs::read_to_string("/etc/pacman.conf")
                .context("reading /etc/pacman.conf")?,
            dry_run,
            firstboot,
            log_path,
            rot_repo,
        })
    }

    pub fn is_root(&self) -> bool {
        rot_sys::tools::is_root()
    }

    /// Hardware facts for the recommendation rules.
    pub fn detected(&self) -> Detected {
        let m = rot_sys::hw::system::machine_info();
        Detected {
            gpus: rot_sys::hw::devices::gpus(&CancelToken::new())
                .iter()
                .map(|g| (g.vendor_id, g.device_id))
                .collect(),
            dt_compatible: m.dt_compatible.clone(),
            chassis_type: m.chassis_type,
            has_battery: !rot_sys::hw::devices::batteries().is_empty(),
        }
    }

    /// Discovery options: the inspections need root; a dry run as a normal
    /// user plans without them (modes that need them are refused).
    pub fn discover_options(&self) -> DiscoverOptions {
        DiscoverOptions {
            inspect: self.is_root(),
            ..DiscoverOptions::default()
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        discover(self.discover_options(), &CancelToken::new())
    }

    pub fn selection(&self, cfg: &InstallConfig) -> Result<Selection> {
        self.catalog.resolve(
            &cfg.groups(&self.catalog),
            cfg.desktop(&self.catalog),
            &cfg.exclude_packages,
            &self.facts.platform,
            cfg.multilib,
        )
    }
}

/// Plan a storage choice; the error is the planner's refusal message.
pub fn plan_choice(choice: &StorageChoice, ids: &Ids, snap: &Snapshot) -> Result<Plan, String> {
    rot_storage::plan(&choice.request(ids.clone()), snap).map_err(|r| r.to_string())
}

/// A reviewed installation: configuration, storage plan and packages.
#[derive(Clone)]
pub struct Prepared {
    pub cfg: InstallConfig,
    pub plan: Option<Plan>,
    pub digest: String,
    pub sel: Selection,
    pub created: String,
}

impl Prepared {
    pub fn inputs<'a>(&'a self, env: &'a Env) -> Inputs<'a> {
        Inputs {
            cfg: &self.cfg,
            catalog: &env.catalog,
            facts: &env.facts,
            sel: &self.sel,
            live_pacman_conf: &env.live_pacman_conf,
            rot_version: env!("CARGO_PKG_VERSION"),
            created: &self.created,
        }
    }

    pub fn install<'a>(&'a self, env: &'a Env) -> Result<Option<Install<'a>>> {
        match &self.plan {
            Some(p) => Ok(Some(Install::new(self.inputs(env), p)?)),
            None => Ok(None),
        }
    }

    /// The word the user types to confirm.
    pub fn confirm_word(&self) -> &'static str {
        match &self.plan {
            Some(p)
                if !p.erased.is_empty()
                    || p.table.as_ref().is_some_and(|t| t.new_label.is_some()) =>
            {
                "erase"
            }
            _ => "install",
        }
    }

    /// Review lines: the storage plan, boot loader, packages and digest.
    pub fn review(&self, env: &Env) -> Result<Vec<String>> {
        let mut v = Vec::new();
        if let Some(p) = &self.plan {
            v.extend(p.describe());
        } else {
            v.push("First boot: configure this installed system; no disk is changed.".into());
        }
        let install = self.install(env)?;
        let packages = match &install {
            Some(i) => {
                v.push(i.boot.describe());
                v.extend(i.notes(&self.cfg.keymap));
                i.packages.len()
            }
            None => {
                let (install, left_out) =
                    firstboot_packages(&self.inputs(env), &TargetFiles::preview());
                if !left_out.is_empty() {
                    v.push(format!(
                        "Not installed now (Rot's repository is not published yet): {}.",
                        left_out.join(", ")
                    ));
                }
                install.len()
            }
        };
        v.push(format!(
            "Packages: {packages} from the repositories{}.",
            match &self.cfg.desktop(&env.catalog) {
                Some(d) => format!(", desktop {d}"),
                None => ", no desktop".into(),
            }
        ));
        if !self.sel.aur.is_empty() {
            v.push(format!(
                "AUR packages are not installed by the installer (install them later with paru): {}.",
                self.sel.aur.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        for (g, why) in &self.sel.skipped {
            v.push(format!("Group {g} skipped: {why}."));
        }
        v.push(format!(
            "User {} ({}), host {}, {} / {} / {}.",
            self.cfg.user.name,
            if self.cfg.user.admin {
                "administrator; root is locked"
            } else {
                "standard user"
            },
            self.cfg.hostname,
            self.cfg.locale,
            self.cfg.keymap,
            self.cfg.timezone
        ));
        if self.plan.is_some() {
            v.push(format!("Plan digest: {}", &self.digest[..12]));
        }
        Ok(v)
    }
}

/// Validate the configuration, plan storage and resolve packages.
pub fn prepare(env: &Env, cfg: &InstallConfig, snap: Option<&Snapshot>) -> Result<Prepared> {
    let problems = cfg.validate(&env.catalog, &env.facts);
    if !problems.is_empty() {
        rot_core::diagnosed!(
            "invalid configuration:\n{}",
            problems
                .iter()
                .map(|(k, m)| format!("  {k}: {m}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let mut cfg = cfg.clone();
    if cfg.rot_repo.is_none() {
        cfg.rot_repo = env.rot_repo.clone();
    }
    let cfg = &cfg;
    let sel = env.selection(cfg)?;
    if !env.firstboot
        && let Some(why) = missing_rot_repo(&env.catalog, cfg, &sel)
    {
        bail!("{why}");
    }
    let plan = if env.firstboot {
        None
    } else {
        let choice = cfg
            .storage
            .as_ref()
            .ok_or_else(|| anyhow!("No storage was chosen ([storage] in the configuration)."))?;
        let snap = snap.ok_or_else(|| anyhow!("the disks were not read"))?;
        let ids = Ids::generate()?;
        Some(plan_choice(choice, &ids, snap).map_err(|e| anyhow!("{e}"))?)
    };
    let p = Prepared {
        cfg: cfg.clone(),
        digest: plan.as_ref().map(Plan::digest).unwrap_or_default(),
        plan,
        sel,
        created: now_utc(),
    };
    // Refuse unsupported boot combinations and missing kernels before review.
    p.install(env)?;
    Ok(p)
}

/// Passwords and the passphrase, kept only in memory.
#[derive(Default)]
pub struct Secrets {
    pub user: Secret,
    pub root: Option<Secret>,
    pub luks: Option<Secret>,
}

/// Progress for the UI, parsed from the log.
pub enum Progress {
    Event(serde_json::Value),
    Finished(Result<String, String>),
}

/// Writes the JSON-lines log to a file and forwards every complete line.
struct SinkInner {
    file: Option<File>,
    tx: Sender<Progress>,
    buf: Vec<u8>,
}

/// Shared handle: the executor and the engine's own `planned` lines write
/// to the same log.
#[derive(Clone)]
struct Sink(Rc<RefCell<SinkInner>>);

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(b)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

/// Log every step of `phase` before it runs (`planned` lines: label, argv,
/// text on standard input; secrets only as `<secret:name>`), so recovery
/// notes can point at the log for the steps after a failure.
fn log_planned(sink: &mut Sink, phase: &str, steps: &[Step]) -> std::io::Result<()> {
    for (i, s) in steps.iter().enumerate() {
        let stdin = match &s.input {
            StepInput::None => serde_json::Value::Null,
            StepInput::Text(t) => serde_json::json!(t),
            StepInput::Secret(n) => serde_json::json!(format!("<secret:{n}>")),
        };
        let argv: Vec<&str> = std::iter::once(s.program.as_str())
            .chain(s.args.iter().map(String::as_str))
            .collect();
        writeln!(
            sink,
            "{}",
            serde_json::json!({
                "event": "planned", "phase": phase, "index": i,
                "label": s.label, "argv": argv, "stdin": stdin,
            })
        )?;
    }
    sink.flush()
}

impl Write for SinkInner {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if let Some(f) = &mut self.file {
            f.write_all(b)?;
        }
        self.buf.extend_from_slice(b);
        while let Some(n) = self.buf.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=n).collect();
            if let Ok(v) = serde_json::from_slice(&line) {
                let _ = self.tx.send(Progress::Event(v));
            }
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.file {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

/// Run every phase; blocks (call it on a worker thread). Sends
/// [`Progress::Finished`] at the end.
pub fn run(
    env: &Env,
    p: &Prepared,
    confirmed: &str,
    secrets: Secrets,
    cancel: CancelToken,
    tx: Sender<Progress>,
) {
    let r = run_inner(env, p, confirmed, secrets, cancel, tx.clone());
    let _ = tx.send(Progress::Finished(r.map_err(|e| format!("{e:#}"))));
}

fn run_inner(
    env: &Env,
    p: &Prepared,
    confirmed: &str,
    secrets: Secrets,
    cancel: CancelToken,
    tx: Sender<Progress>,
) -> Result<String> {
    let file = if env.dry_run {
        None
    } else {
        if let Some(d) = env.log_path.parent() {
            std::fs::create_dir_all(d)?;
        }
        Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&env.log_path)
                .with_context(|| format!("opening {}", env.log_path.display()))?,
        )
    };
    let mut sink = Sink(Rc::new(RefCell::new(SinkInner {
        file,
        tx,
        buf: Vec::new(),
    })));
    let mut ex_sink = sink.clone();
    let opts = env.discover_options();
    let rediscover_cancel = cancel.clone();
    let rediscover = move || discover(opts, &rediscover_cancel);
    let mut ex = Executor::new(&SystemRunner, &mut ex_sink);
    ex.dry_run = env.dry_run;
    ex.cancel = cancel;
    ex.rediscover = Some(&rediscover);
    let user = &p.cfg.user.name;
    ex.secret(
        USER_SECRET,
        Secret::new(format!("{user}:{}", secrets.user.expose())),
    );
    if let Some(r) = &secrets.root {
        ex.secret(ROOT_SECRET, Secret::new(format!("root:{}", r.expose())));
    }
    if let Some(l) = secrets.luks {
        ex.secret(LUKS_SECRET, l);
    }
    let session = p
        .cfg
        .desktop(&env.catalog)
        .and_then(|d| env.catalog.desktop(d))
        .map(|d| d.session.clone());
    let read_target = |root: &str| {
        if env.dry_run {
            TargetFiles::preview()
        } else {
            TargetFiles::read(root, session.as_deref())
        }
    };

    if env.firstboot {
        let inputs = p.inputs(env);
        let before = read_target("/");
        check_user_free(&before, user)?;
        let all = firstboot_steps(&inputs, &before);
        let (packages, firstboot) = all
            .split_at_checked(1)
            .ok_or_else(|| anyhow!("no first-boot steps"))?;
        log_planned(&mut sink, "packages", packages)?;
        log_planned(&mut sink, "firstboot", firstboot)?;
        run_steps("packages", packages, &ex)?;
        let again = firstboot_steps(&inputs, &read_target("/"));
        let (_, rest) = again
            .split_at_checked(1)
            .ok_or_else(|| anyhow!("no first-boot steps"))?;
        log_planned(&mut sink, "firstboot", rest)?;
        run_steps("firstboot", rest, &ex)?;
        return Ok(
            "This system is configured. Log out, or reboot to start the login screen.".into(),
        );
    }

    let plan = p.plan.as_ref().ok_or_else(|| anyhow!("no storage plan"))?;
    let install = p.install(env)?.ok_or_else(|| anyhow!("no storage plan"))?;
    // Everything known now goes to the log first (the system phase's
    // target-dependent files are templates until pacstrap has run).
    log_planned(&mut sink, "storage", &rot_storage::steps(plan))?;
    log_planned(&mut sink, "pacstrap", &install.pacstrap_steps())?;
    log_planned(
        &mut sink,
        "system",
        &install.configure_steps(&TargetFiles::preview())?,
    )?;
    execute(plan, confirmed, &ex)?;
    run_steps("pacstrap", &install.pacstrap_steps(), &ex)?;
    let target = plan.request.target.clone();
    let steps = install.configure_steps(&read_target(&target))?;
    log_planned(&mut sink, "system", &steps)?;
    run_steps("system", &steps, &ex)?;
    drop(ex);
    if env.dry_run {
        return Ok(rot_core::cli::DRY_RUN_DONE.into());
    }
    let dest = format!("{target}{LOG_PATH}");
    sink.flush()?;
    std::fs::copy(&env.log_path, &dest).with_context(|| format!("copying the log to {dest}"))?;
    Ok(format!(
        "Rot is installed. Receipt: {target}/var/lib/rot/receipt.toml. Log: {LOG_PATH} (also in the new system). Unmount with `umount -R {target}`{}, remove the installation medium and reboot.",
        if plan.luks.is_some() {
            " and `cryptsetup close cryptroot`"
        } else {
            ""
        }
    ))
}

/// UTC timestamp (RFC 3339, seconds) for the receipt.
pub fn now_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn timestamp_shape() {
        let t = super::now_utc();
        assert_eq!(t.len(), 20);
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T');
    }
}

#[cfg(test)]
mod planned_tests {
    use super::*;

    #[test]
    fn planned_lines_show_text_and_hide_secrets() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let path = std::env::temp_dir().join(format!("rot-planned-{}", std::process::id()));
        let mut sink = Sink(Rc::new(RefCell::new(SinkInner {
            file: Some(File::create(&path).unwrap()),
            tx,
            buf: Vec::new(),
        })));
        let steps = [
            Step::new("Write", "install", ["-D", "/mnt/etc/hostname"], "r")
                .input(StepInput::Text("rotbox\n".into())),
            Step::new("Password", "chpasswd", Vec::<&str>::new(), "r")
                .secret(rot_install::system::USER_SECRET),
        ];
        log_planned(&mut sink, "system", &steps).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["event"], "planned");
        assert_eq!(lines[0]["stdin"], "rotbox\n");
        assert_eq!(lines[0]["argv"][0], "install");
        assert_eq!(lines[1]["stdin"], "<secret:user>");
    }
}
