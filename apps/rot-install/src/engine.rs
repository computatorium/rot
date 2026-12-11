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
use rot_core::pacman::{InstallSize, SyncDb};
use rot_install::config::{Facts, InstallConfig, StorageChoice};
use rot_install::system::{
    FirmwareBoot, Inputs, Install, LOG_PATH, PROVISIONAL_RECEIPT, ROOT_SECRET, TargetFiles,
    USER_SECRET, check_user_free, firstboot_packages, firstboot_steps, missing_rot_repo,
    pacman_conf_for,
};
use rot_storage::receipt::ReceiptState;
use rot_storage::{
    DiscoverOptions, Executor, Ids, LUKS_SECRET, Plan, Refusal, Role, Snapshot, Step, StepInput,
    SystemRunner, Unwound, discover, execute, run_steps, unwind,
};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

pub const LIVE_REPO: &str = "/opt/rot/repo";

pub struct Env {
    pub catalog: Catalog,
    pub rules: Rules,
    pub facts: Facts,
    pub live_pacman_conf: String,
    pub dry_run: bool,
    pub firstboot: bool,
    pub log_path: PathBuf,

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
            live_pacman_conf: rot_sys::fsutil::read_capped(
                std::path::Path::new("/etc/pacman.conf"),
                1 << 20,
            )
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

    pub fn keyboard(&self, keymap: &str, graphical: bool) -> String {
        let active = if !self.dry_run && self.is_root() {
            match rot_install::keyboard::apply(keymap, graphical) {
                Ok(a) => a,
                Err(e) => {
                    return format!(
                        "The keyboard layout could not be switched to {keymap} ({e:#}); check each character you type."
                    );
                }
            }
        } else {
            rot_install::keyboard::Active::read()
        };
        active.label(keymap, graphical)
    }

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

    pub fn selection(&self, cfg: &InstallConfig, sync: Option<&SyncDb>) -> Result<Selection> {
        self.catalog.resolve(
            &cfg.groups(&self.catalog),
            cfg.desktop(&self.catalog),
            &cfg.exclude_packages,
            self.facts.platform_id(),
            cfg.multilib,
            sync,
        )
    }

    fn sync_db(&self, cfg: &InstallConfig) -> Result<SyncDb> {
        if self.firstboot {
            SyncDb::system()
        } else {
            SyncDb::refreshed(&pacman_conf_for(
                &self.catalog,
                self.facts.platform_id(),
                &self.live_pacman_conf,
                cfg.multilib,
                cfg.rot_repo.as_deref(),
            ))
        }
        .context("The package databases could not be refreshed, so the selected software cannot be checked against the repositories")
    }
}

pub fn discover_options() -> DiscoverOptions {
    DiscoverOptions {
        inspect: rot_sys::tools::is_root(),
        ..DiscoverOptions::default()
    }
}

pub fn snapshot() -> Result<Snapshot> {
    discover(discover_options(), &CancelToken::new())
}

pub fn plan_choice(choice: &StorageChoice, ids: &Ids, snap: &Snapshot) -> Result<Plan, String> {
    rot_storage::plan(&choice.request(ids.clone()), snap).map_err(|r| r.to_string())
}

pub fn offer(choice: &mut StorageChoice, ids: &Ids, snap: &Snapshot) -> Result<Plan, String> {
    match rot_storage::plan(&choice.request(ids.clone()), snap) {
        Err(Refusal::Unaccepted { risks }) => {
            choice.accept = risks;
            plan_choice(choice, ids, snap)
        }
        r => r.map_err(|r| r.to_string()),
    }
}

#[derive(Clone)]
pub struct Prepared {
    pub cfg: InstallConfig,
    pub plan: Option<Plan>,
    pub digest: String,
    pub sel: Selection,
    pub created: String,

    pub keyrings: Vec<String>,

    pub size: Option<InstallSize>,
}

impl Prepared {
    pub fn inputs<'a>(&'a self, env: &'a Env) -> Inputs<'a> {
        Inputs {
            cfg: &self.cfg,
            catalog: &env.catalog,
            facts: &env.facts,
            sel: &self.sel,
            live_pacman_conf: &env.live_pacman_conf,
            keyrings: &self.keyrings,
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

    pub fn confirm_word(&self) -> String {
        self.plan
            .as_ref()
            .map_or_else(|| "install".into(), Plan::confirm_word)
    }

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
                if let Some(size) = &self.size {
                    v.push(format!(
                        "Software: {} to download and {} installed, both on the new root file system.",
                        rot_core::fmt::bytes(size.download),
                        rot_core::fmt::bytes(size.installed)
                    ));
                }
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
        v.extend(self.sel.unavailable_note());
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
            v.push(format!(
                "Plan digest: {}",
                self.digest.get(..12).unwrap_or(&self.digest)
            ));
        }
        Ok(v)
    }
}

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
    let sync = env.sync_db(cfg)?;
    let sel = env.selection(cfg, Some(&sync))?;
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
    let mut p = Prepared {
        cfg: cfg.clone(),
        digest: plan
            .as_ref()
            .map(Plan::digest)
            .transpose()
            .map_err(|r| anyhow!("{r}"))?
            .unwrap_or_default(),
        plan,
        sel,
        created: now_utc(),
        keyrings: if env.firstboot {
            Vec::new()
        } else {
            sync.keyrings(&rot_core::pacman::installed()?)
        },
        size: None,
    };
    if let (Some(install), Some(plan)) = (p.install(env)?, &p.plan) {
        let size = sync.install_size(&install.packages).context(
            "The download and installed size of the selected software could not be determined",
        )?;
        if let Some(root) = plan.volume(Role::Root) {
            let need = size.download.saturating_add(size.installed);
            if need > root.bytes {
                bail!(
                    "The selected software needs {} on the root file system ({} of downloads and {} installed), but the root partition will be {}. Choose a larger partition or leave out some software. Nothing was changed.",
                    rot_core::fmt::bytes(need),
                    rot_core::fmt::bytes(size.download),
                    rot_core::fmt::bytes(size.installed),
                    rot_core::fmt::bytes(root.bytes)
                );
            }
        }
        p.size = Some(size);
    }
    Ok(p)
}

#[derive(Default)]
pub struct Secrets {
    pub user: Secret,
    pub root: Option<Secret>,
    pub luks: Option<Secret>,
}

pub enum Progress {
    Event(serde_json::Value),
    Finished(Result<String, String>),
}

struct SinkInner {
    file: Option<File>,
    tx: Sender<Progress>,
    buf: Vec<u8>,
}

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
    let opts = discover_options();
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
    let target = plan.request.target.clone();
    let preflight = install.preflight_steps();
    let planned = install.planned_firmware()?;
    let firmware = install.firmware_steps()?;

    log_planned(&mut sink, "preflight", &preflight)?;
    log_planned(&mut sink, "storage", &rot_storage::steps(plan))?;
    log_planned(
        &mut sink,
        "receipt",
        &[install.receipt_step(ReceiptState::Installing, planned)?],
    )?;
    log_planned(&mut sink, "pacstrap", &install.pacstrap_steps())?;
    log_planned(
        &mut sink,
        "system",
        &install.configure_steps(&TargetFiles::preview())?,
    )?;
    log_planned(&mut sink, "firmware", &firmware)?;
    let mut phases = || -> Result<Vec<String>> {
        if !env.dry_run {
            install
                .provisional_receipt()?
                .save(Path::new(PROVISIONAL_RECEIPT))?;
        }
        run_steps("preflight", &preflight, &ex)?;
        execute(plan, confirmed, &ex)?;
        run_steps(
            "receipt",
            &[install.receipt_step(ReceiptState::Installing, planned)?],
            &ex,
        )?;
        run_steps("pacstrap", &install.pacstrap_steps(), &ex)?;
        let steps = install.configure_steps(&read_target(&target))?;
        log_planned(&mut sink, "system", &steps)?;
        run_steps("system", &steps, &ex)?;
        let mut notes = Vec::new();
        let done = match run_steps("firmware", &firmware, &ex) {
            Ok(_) => FirmwareBoot {
                entry: !firmware.is_empty(),
                fallback: false,
            },
            Err(e) => {
                let fallback = install.fallback_steps()?;
                log_planned(&mut sink, "fallback", &fallback)?;
                let used = !fallback.is_empty() && run_steps("fallback", &fallback, &ex).is_ok();
                notes.push(install.firmware_note(&format!("{e}"), used));
                FirmwareBoot {
                    entry: false,
                    fallback: used,
                }
            }
        };
        run_steps(
            "receipt",
            &[install.receipt_step(ReceiptState::Installed, done)?],
            &ex,
        )?;
        if env.dry_run {
            return Ok(notes);
        }
        let dest = format!("{target}{LOG_PATH}");
        sink.flush()?;
        std::fs::copy(&env.log_path, &dest)
            .with_context(|| format!("copying the log to {dest}"))?;
        Ok(notes)
    };
    let result = phases();
    if env.dry_run {
        return result.map(|_| rot_core::cli::DRY_RUN_DONE.into());
    }
    let undone = unwind(&install.unwind_steps(), &ex);
    let report = unwound_text(&undone);
    match result {
        Ok(notes) if undone.iter().all(|u| u.error.is_none()) => {
            let _ = std::fs::remove_file(PROVISIONAL_RECEIPT);
            Ok(format!(
                "Rot is installed. Receipt: {target}/var/lib/rot/receipt.toml. Log: {LOG_PATH} (also in the new system). {report}{} Remove the installation medium and reboot.",
                notes
                    .iter()
                    .map(|n| format!(" Warning: {n}"))
                    .collect::<String>()
            ))
        }
        Ok(_) => Ok(format!(
            "Rot is installed, but the installer could not finish cleaning up. {report} Fix that, remove the installation medium and reboot."
        )),
        Err(e) => {
            let table = if plan.table.is_some() || !plan.erased.is_empty() {
                format!(
                    " If the disks were already changed, `rot-install --uninstall` finds Rot's partitions through the receipt written into them (in this session also `rot-install --uninstall --receipt {PROVISIONAL_RECEIPT}`) and removes them."
                )
            } else {
                String::new()
            };
            Err(anyhow!(
                "{e:#}\n\nThe installation did not finish. {report}{table}"
            ))
        }
    }
}

fn unwound_text(done: &[Unwound]) -> String {
    let ok: Vec<&str> = done
        .iter()
        .filter(|u| u.error.is_none())
        .map(|u| u.label.as_str())
        .collect();
    let bad: Vec<String> = done
        .iter()
        .filter_map(|u| u.error.as_ref().map(|e| format!("{}: {e}", u.label)))
        .collect();
    let mut s = match ok.is_empty() {
        true => "Nothing needed to be unmounted or closed.".to_string(),
        false => format!("Cleaned up automatically: {}.", ok.join("; ")),
    };
    if !bad.is_empty() {
        s.push_str(&format!(" Could not clean up: {}.", bad.join("; ")));
    }
    s
}

pub fn now_utc() -> String {
    let at = jiff::Timestamp::now().to_zoned(rot_core::locale::fixed_zone(0));
    rot_core::locale::strftime(&at, "%Y-%m-%dT%H:%M:%SZ")
}
