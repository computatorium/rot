use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use rot_core::config;
use rot_core::fmt;
use rot_core::schema;
use rot_sys::cancel::CancelToken;
use rot_sys::hw::{devices, system};
use rot_sys::process::Cmd;
use serde::Serialize;

use rot_core::cli::emit;
use rot_core::usage;

fn os_release() -> (String, String) {
    let text = rot_sys::fsutil::read_capped(std::path::Path::new("/etc/os-release"), 1 << 20)
        .unwrap_or_default();
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(|v| v.trim_matches('"').to_string())
    };
    (
        get("PRETTY_NAME").unwrap_or_else(|| "unknown".into()),
        get("ID").unwrap_or_default(),
    )
}

#[derive(Serialize)]
struct Status {
    os: String,
    os_id: String,
    kernel: String,
    platform: Option<&'static str>,
    firmware: &'static str,
    machine: String,
    packages: usize,
    explicit: usize,
    foreign: usize,
    orphans: usize,
    failed_units: Vec<String>,
    pending_updates: Option<usize>,

    updates_checked: Option<u64>,
}

pub fn status(json: bool, updates: bool) -> Result<()> {
    use rot_core::pacman;
    let (os, os_id) = os_release();
    let machine = system::machine_info();
    let (_, known) = system::system_string();
    let mut s = Status {
        os,
        os_id,
        kernel: rot_sys::fsutil::read_capped(
            std::path::Path::new("/proc/sys/kernel/osrelease"),
            1 << 20,
        )
        .unwrap_or_default()
        .trim()
        .to_string(),
        platform: system::platform(known, &machine).map(|p| p.id()),
        firmware: if system::uefi_booted() {
            "UEFI"
        } else {
            "BIOS"
        },
        machine: machine.description(),
        packages: pacman::installed()?.len(),
        explicit: pacman::explicit()?.len(),
        foreign: pacman::foreign()?.len(),
        orphans: pacman::orphans()?.len(),
        failed_units: rot_core::service::failed(rot_core::service::Manager::System),
        pending_updates: None,
        updates_checked: None,
    };
    if updates {
        s.pending_updates = Some(pacman::pending_updates()?.len());
    } else if let Ok(Some(r)) = pacman::Recorded::load(std::path::Path::new(pacman::UPDATES_STATE))
    {
        s.pending_updates = Some(r.updates.len());
        s.updates_checked = Some(r.checked);
    }
    emit(json, &s, |s| {
        let mut facts: Vec<(&str, String)> = vec![
            ("System", s.os.clone()),
            ("Kernel", s.kernel.clone()),
            (
                "Machine",
                format!(
                    "{} ({}, {})",
                    s.machine,
                    s.platform.unwrap_or("unsupported"),
                    s.firmware
                ),
            ),
            (
                "Packages",
                format!(
                    "{} installed, {} explicit, {} foreign, {} orphaned",
                    s.packages, s.explicit, s.foreign, s.orphans
                ),
            ),
        ];
        if let Some(n) = s.pending_updates {
            let when = s.updates_checked.map(|t| {
                format!(
                    " (checked {})",
                    rot_core::fmt::ago(t as i64, rot_core::fmt::now())
                )
            });
            facts.push((
                "Updates",
                format!("{n} pending{}", when.unwrap_or_default()),
            ));
        }
        facts.push((
            "Services",
            if s.failed_units.is_empty() {
                "no failed units".to_string()
            } else {
                format!("failed: {}", s.failed_units.join(" "))
            },
        ));
        print!("{}", fmt::kv(&facts));
    })
}

#[derive(Serialize)]
struct Hardware {
    machine: String,
    chassis: Option<&'static str>,
    platform: Option<&'static str>,
    firmware: &'static str,
    cpu: String,
    threads: usize,
    virtualization: Option<&'static str>,
    gpus: Vec<GpuRow>,
    displays: Vec<String>,
    network: Vec<String>,
    batteries: Vec<String>,
    bluetooth: Vec<String>,
    soc: Option<rot_core::hardware::Soc>,
    recommended: rot_core::hardware::Recommendation,
}

#[derive(Serialize)]
struct GpuRow {
    name: String,
    driver: Option<String>,
    class: Option<String>,
}

pub fn hardware(json: bool) -> Result<()> {
    let m = system::machine_info();
    let (_, known) = system::system_string();
    let cpu = system::cpu_info(&m);
    let rules = rot_core::hardware::Rules::system()?;
    let found = devices::gpus(&CancelToken::new());
    let detected = rot_core::hardware::Detected {
        gpus: found.iter().map(|g| (g.vendor_id, g.device_id)).collect(),
        dt_compatible: m.dt_compatible.clone(),
        chassis_type: m.chassis_type,
        has_battery: !devices::batteries().is_empty(),
    };
    let mut gpus: Vec<GpuRow> = found
        .into_iter()
        .map(|g| GpuRow {
            name: g.label(),
            class: rules
                .gpu_rule(g.vendor_id, g.device_id)
                .map(|r| r.name.clone()),
            driver: g.driver,
        })
        .collect();
    if let Some(a) = devices::apple_gpu() {
        gpus.push(GpuRow {
            name: a,
            driver: Some("asahi".into()),
            class: None,
        });
    }
    let rec = rules.recommend(&detected, rot_core::pacman::multilib_enabled());
    let h = Hardware {
        machine: m.description(),
        chassis: m.chassis_name(),
        platform: system::platform(known, &m).map(|p| p.name()),
        firmware: if system::uefi_booted() {
            "UEFI"
        } else {
            "BIOS"
        },
        cpu: cpu.model,
        threads: cpu.threads,
        virtualization: cpu.virt_flag,
        gpus,
        displays: devices::displays()
            .into_iter()
            .filter(|d| d.connected)
            .map(|d| {
                let mode = d.preferred_mode.clone().unwrap_or_default();
                let ppi = d
                    .ppi_hint()
                    .map(|p| format!(", {p:.0} ppi"))
                    .unwrap_or_default();
                format!(
                    "{} {mode}{ppi}{}",
                    d.connector,
                    if d.internal { " (internal)" } else { "" }
                )
            })
            .collect(),
        network: devices::network()
            .into_iter()
            .map(|n| {
                let kind = if n.wireless { "wireless" } else { "wired" };
                format!(
                    "{} ({kind}, {})",
                    n.name,
                    n.driver.unwrap_or_else(|| "no driver".into())
                )
            })
            .collect(),
        batteries: devices::batteries(),
        bluetooth: devices::bluetooth(),
        soc: rec.soc.clone(),
        recommended: rec,
    };
    emit(json, &h, |h| {
        let mut facts: Vec<(&str, String)> = vec![
            (
                "Machine",
                format!(
                    "{}{}",
                    h.machine,
                    h.chassis.map(|c| format!(" ({c})")).unwrap_or_default()
                ),
            ),
            (
                "Platform",
                format!("{} ({})", h.platform.unwrap_or("unsupported"), h.firmware),
            ),
            (
                "CPU",
                format!(
                    "{} ({} threads{})",
                    h.cpu,
                    h.threads,
                    h.virtualization
                        .map(|v| format!(", {v}"))
                        .unwrap_or_default()
                ),
            ),
        ];
        for g in &h.gpus {
            let fam = g
                .class
                .as_ref()
                .map(|f| format!(", {f}"))
                .unwrap_or_default();
            facts.push((
                "GPU",
                format!(
                    "{} [{}{fam}]",
                    g.name,
                    g.driver.as_deref().unwrap_or("no driver")
                ),
            ));
        }
        if let Some(s) = &h.soc {
            let st = if s.supported {
                "supported by Asahi Linux"
            } else {
                "NOT yet supported by Asahi Linux"
            };
            facts.push(("SoC", format!("{} ({st})", s.name)));
        }
        for (label, list) in [
            ("Display", &h.displays),
            ("Network", &h.network),
            ("Battery", &h.batteries),
            ("Bluetooth", &h.bluetooth),
        ] {
            facts.extend(list.iter().map(|x| (label, x.clone())));
        }
        print!("{}", fmt::kv(&facts));
        let r = &h.recommended;
        if !r.groups.is_empty() {
            println!(
                "\nRecommended groups: {}",
                r.groups.iter().cloned().collect::<Vec<_>>().join(" ")
            );
        }
        if !r.aur.is_empty() {
            println!(
                "Optional AUR packages: {}",
                r.aur.iter().cloned().collect::<Vec<_>>().join(" ")
            );
        }
        for n in &r.notes {
            println!("  {n}");
        }
    })
}

pub struct LogQuery {
    pub json: bool,
    pub unit: Option<String>,
    pub priority: crate::Priority,
    pub since: Option<String>,
    pub until: Option<String>,

    pub boot: Option<i32>,
    pub kernel: bool,
    pub user: bool,
    pub grep: Option<String>,
    pub lines: Option<u32>,
    pub follow: bool,
}

impl LogQuery {
    pub fn argv(&self) -> Result<Vec<String>> {
        let p = match self.priority {
            crate::Priority::Emerg => "emerg",
            crate::Priority::Alert => "alert",
            crate::Priority::Crit => "crit",
            crate::Priority::Err => "err",
            crate::Priority::Warning => "warning",
            crate::Priority::Notice => "notice",
            crate::Priority::Info => "info",
            crate::Priority::Debug => "debug",
        };
        let mut a = vec![
            "--no-hostname".to_string(),
            "--no-pager".into(),
            format!("--priority={p}"),
        ];
        if let Some(b) = self.boot {
            a.push(format!("--boot={b}"));
        }
        if self.user {
            a.push("--user".into());
        }
        if self.kernel {
            a.push("--dmesg".into());
        }
        for (opt, v) in [
            ("unit", &self.unit),
            ("since", &self.since),
            ("until", &self.until),
            ("grep", &self.grep),
        ] {
            if let Some(v) = v {
                if v.is_empty() || v.chars().any(char::is_control) {
                    usage!("--{opt} needs a one-line value");
                }
                if opt == "unit" {
                    a.push(format!(
                        "--{}={v}",
                        if self.user { "user-unit" } else { "unit" }
                    ));
                } else {
                    a.push(format!("--{opt}={v}"));
                }
            }
        }
        if self.grep.is_some() {
            a.push("--case-sensitive=false".into());
        }
        if let Some(n) = self.lines {
            a.push(format!("--lines={n}"));
        }
        if self.follow {
            a.push("--follow".into());
        }
        if self.json {
            a.push("--output=json".into());
        }
        Ok(a)
    }
}

pub fn logs(q: &LogQuery) -> Result<()> {
    let status = Cmd::tool("journalctl")?
        .args(q.argv()?)
        .interactive()
        .run_attached(&CancelToken::new())?;
    match status.code() {
        Some(0) => Ok(()),

        _ => usage!("journalctl failed ({status}); check the --since/--until/--boot values"),
    }
}

#[derive(Subcommand)]
pub enum ConfigCmd {
    #[command(
        about = "Print the files a component is read from",
        long_about = "Print the user file and the machine file of the component, in that order of priority. The files need not exist."
    )]
    Path,

    #[command(
        about = "Print one setting or all of them",
        long_about = "Print the effective value of a setting after layering the defaults, the machine file and your file. Without KEY the whole configuration is printed.",
        after_help = "Examples:\n  rot config get appearance.palette\n  rot config --component wm get general.gaps_inner\n  rot config get --json"
    )]
    Get {
        #[arg(help = "Dotted setting name, e.g. appearance.palette; omit for everything")]
        key: Option<String>,
    },

    #[command(
        about = "Change a setting in your file",
        long_about = "Write a setting to your file (or the machine file with --system), after checking it against the schema. The change is applied at once: window manager settings are picked up by the running rot-wm, appearance settings regenerate the theme.",
        after_help = "Examples:\n  rot config set appearance.palette nord\n  rot config --component wm set general.gaps_inner 8\n  sudo rot config set --system privacy.clear_trash true"
    )]
    Set {
        #[arg(help = "Dotted setting name; `rot config defaults` lists them")]
        key: String,
        #[arg(help = "New value; text, number, true/false or a TOML list as the setting requires")]
        value: String,
        #[arg(long, help = "Write /etc/rot instead of your own file (root)")]
        system: bool,
    },

    #[command(
        about = "Go back to the default for a setting",
        long_about = "Remove a setting from your file (or the machine file with --system) so the default or the machine value applies again."
    )]
    Reset {
        #[arg(help = "Dotted setting name")]
        key: String,
        #[arg(long, help = "Edit /etc/rot instead of your own file (root)")]
        system: bool,
    },

    #[command(
        about = "Validate the configuration files",
        long_about = "Check the layered configuration of every component, or of one with --component, against its schema, and report every problem with its file and key. Exits with status 2 if anything is wrong. With --schema the given schema files are checked instead.",
        after_help = "Examples:\n  rot config check\n  rot config --component wm check --json"
    )]
    Check {
        #[arg(long, value_hint = clap::ValueHint::FilePath, help = "Check this schema file instead; may be repeated")]
        schema: Vec<PathBuf>,
    },

    #[command(
        about = "Print a component's defaults",
        long_about = "Print every setting of the component with its default value and description, in the form of a commented configuration file."
    )]
    Defaults {
        #[arg(long, value_hint = clap::ValueHint::FilePath, help = "Render this schema file instead of an installed component")]
        schema: Option<PathBuf>,
    },

    #[command(
        about = "List the components",
        long_about = "List the components that have a schema, with their number of settings and commands."
    )]
    List,
}

impl ConfigCmd {
    pub fn reports(&self) -> bool {
        !matches!(
            self,
            ConfigCmd::Set { .. } | ConfigCmd::Reset { .. } | ConfigCmd::Defaults { .. }
        )
    }
}

const DEFAULT_COMPONENT: &str = "rot";

fn target(component: &str, system: bool) -> Result<PathBuf> {
    if system {
        Ok(config::machine_file(component))
    } else {
        config::user_file(component)
    }
}

fn applied(system: bool, component: &str, key: &str) -> Result<()> {
    if system {
        return Ok(());
    }
    crate::live::apply(component, key)
}

fn print_value(json: bool, v: &toml::Value) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(v)?);
    } else if let toml::Value::Table(t) = v {
        print!("{}", toml::to_string_pretty(t)?);
    } else {
        println!("{v}");
    }
    Ok(())
}

fn unknown_component(name: &str) -> anyhow::Error {
    let known: Vec<String> = schema::registry()
        .iter()
        .map(|s| s.component().to_string())
        .collect();
    anyhow::Error::new(rot_core::cli::Usage(format!(
        "no schema for component {name:?}; known: {}",
        known.join(", ")
    )))
}

fn check_problems(problems: Vec<config::Diagnostic>) -> Result<()> {
    if problems.is_empty() {
        Ok(())
    } else {
        Err(anyhow::Error::new(config::Invalid(problems)))
    }
}

fn check_files(files: &[PathBuf]) -> Vec<config::Diagnostic> {
    let mut problems = Vec::new();
    for f in files {
        match schema::load_file(f) {
            Ok(s) => problems.extend(
                config::component_from_layers::<toml::Table>(&s, &[], &[])
                    .problems
                    .into_iter()
                    .map(|mut d| {
                        d.file = Some(f.clone());
                        d
                    }),
            ),
            Err(config::Invalid(ds)) => problems.extend(ds.into_iter().map(|mut d| {
                d.file = Some(f.clone());
                d
            })),
        }
    }
    problems
}

fn check(json: bool, component: Option<String>, files: &[PathBuf]) -> Result<()> {
    if !files.is_empty() {
        let problems = check_files(files);
        if problems.is_empty() {
            println!("{} schema(s) are valid.", files.len());
        }
        return check_problems(problems);
    }
    let mut problems = Vec::new();
    let (all, broken) = schema::load_registry();
    problems.extend(broken);
    let wanted = |name: &str| component.as_deref().is_none_or(|c| c == name);
    for s in all.iter().filter(|s| wanted(s.component())) {
        problems.extend(config::load_component::<toml::Table>(s, &[]).problems);
    }
    if let Some(c) = &component
        && !all.iter().any(|s| s.component() == c)
    {
        return Err(unknown_component(c));
    }
    if json {
        let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "problems": lines }))?
        );
    } else if problems.is_empty() {
        println!("Configuration is valid.");
    }
    check_problems(problems)
}

fn list(json: bool) -> Result<()> {
    #[derive(Serialize)]
    struct Row {
        component: String,
        title: String,
        app: Option<String>,
        schema: i64,
        keys: usize,
        commands: usize,
    }
    let (all, broken) = schema::load_registry();
    for d in &broken {
        eprintln!("{d}");
    }
    let rows: Vec<Row> = all
        .iter()
        .map(|s| Row {
            component: s.component().into(),
            title: s.title().into(),
            app: s.app().map(Into::into),
            schema: s.version(),
            keys: s.keys().len(),
            commands: s.commands().len(),
        })
        .collect();
    emit(json, &rows, |rows| {
        for r in rows {
            println!(
                "{:<12} schema {}  {} keys, {} commands  {}",
                r.component, r.schema, r.keys, r.commands, r.title
            );
        }
    })
}

fn defaults(component: Option<String>, file: Option<PathBuf>) -> Result<()> {
    let s = match file {
        Some(f) => schema::load_file(&f)?,
        None => {
            let name = component.as_deref().unwrap_or(DEFAULT_COMPONENT);
            schema::find(name).ok_or_else(|| unknown_component(name))?
        }
    };
    print!("{}", s.render_defaults());
    Ok(())
}

fn with_schema(json: bool, s: &schema::Schema, cmd: ConfigCmd) -> Result<()> {
    let name = s.component();
    match cmd {
        ConfigCmd::Path => {
            let paths = [
                config::user_file(name)?.display().to_string(),
                config::machine_file(name).display().to_string(),
            ];
            emit(json, &paths, |p| p.iter().for_each(|x| println!("{x}")))
        }
        ConfigCmd::Get { key } => {
            let loaded = config::load_component::<toml::Table>(s, &[]);
            for d in &loaded.problems {
                eprintln!("{d}");
            }
            match key {
                Some(k) => {
                    let v = config::lookup(&loaded.value, &k)
                        .with_context(|| format!("{k} is not set and has no default"))?;
                    print_value(json, v)
                }
                None => print_value(json, &toml::Value::Table(loaded.value)),
            }
        }
        ConfigCmd::Set { key, value, system } => {
            if s.key(&key).is_none()
                && !key
                    .strip_prefix("keys.")
                    .is_some_and(|c| s.command(c).is_some())
            {
                usage!(
                    "{name} has no setting {key:?}; `rot config --component {name} defaults` lists them"
                );
            }
            let f = target(name, system)?;
            let v = s.value_from_text(&key, &value);
            config::set_key(&f, &key, v, s.version(), &config::schema_validator(s, &[]))?;
            eprintln!("{key} set in {}", f.display());
            applied(system, name, &key)
        }
        ConfigCmd::Reset { key, system } => {
            let f = target(name, system)?;
            if config::unset_key(&f, &key, &config::parses_as_toml)? {
                eprintln!("{key} reset in {}", f.display());
                applied(system, name, &key)
            } else {
                eprintln!("{key} was not set in {}", f.display());
                Ok(())
            }
        }
        ConfigCmd::Check { .. } | ConfigCmd::Defaults { .. } | ConfigCmd::List => Ok(()),
    }
}

pub fn config(json: bool, component: Option<String>, cmd: ConfigCmd) -> Result<()> {
    match cmd {
        ConfigCmd::List => list(json),
        ConfigCmd::Check { schema } => check(json, component, &schema),
        ConfigCmd::Defaults { schema } => defaults(component, schema),
        cmd => {
            let name = component.as_deref().unwrap_or(DEFAULT_COMPONENT);
            match schema::find(name) {
                Some(s) => with_schema(json, &s, cmd),
                None => Err(unknown_component(name)),
            }
        }
    }
}
