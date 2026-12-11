use anyhow::{Result, anyhow};
use clap::{Args, Subcommand, ValueEnum};
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::outputs::{self, HeadCfg, Transform};
use rot_desktop::store::{Env, Layers, Scope, Target};
use serde::Serialize;
use toml::{Table, Value};

#[derive(Clone, Copy, ValueEnum)]
pub enum Vrr {
    Off,
    On,
    Fullscreen,
}

impl Vrr {
    fn name(self) -> &'static str {
        match self {
            Vrr::Off => "off",
            Vrr::On => "on",
            Vrr::Fullscreen => "fullscreen",
        }
    }
}

#[derive(Args, Default)]
pub struct Edit {
    #[arg(
        long,
        value_name = "WIDTHxHEIGHT[@HZ]",
        help = "Resolution and optional refresh rate, or `preferred`"
    )]
    mode: Option<String>,

    #[arg(long, help = "Scale factor, e.g. 1, 1.25 or 2")]
    scale: Option<f64>,

    #[arg(
        long,
        value_name = "X,Y",
        help = "Top-left corner in the layout, e.g. 1920,0"
    )]
    position: Option<String>,

    #[arg(
        long,
        value_name = "ROTATION",
        help = "normal, 90, 180, 270, flipped, flipped-90, flipped-180 or flipped-270"
    )]
    transform: Option<String>,

    #[arg(
        long,
        value_enum,
        help = "Variable refresh rate: off, on or only for fullscreen windows"
    )]
    vrr: Option<Vrr>,
}

#[derive(Subcommand)]
pub enum DisplayCmd {
    #[command(
        about = "List the connected displays",
        long_about = "List the outputs rot-wm is driving with their current mode, scale, position and rotation. Position is the top-left corner in the shared layout, in logical pixels."
    )]
    List,

    #[command(
        about = "Change one display",
        long_about = "Change the mode, scale, position, rotation or variable refresh rate of one display, The change is written to ~/.config/rot/wm.toml, so it is kept for next time, and rot-wm picks it up at once. Only the options you give are changed. Use `rot display list` for the names.",
        after_help = "Examples:\n  rot display set DP-1 --mode 2560x1440@144\n  rot display set eDP-1 --scale 1.5\n  rot display set HDMI-A-1 --position 2560,0 --transform 90\n  rot display power HDMI-A-1 off"
    )]
    Set {
        #[arg(help = "Output name from `rot display list`, e.g. DP-1")]
        name: String,

        #[command(flatten)]
        edit: Edit,
    },

    #[command(
        about = "Switch a display on or off",
        long_about = "Switch one display on or off. The change is written to ~/.config/rot/wm.toml and applied at once.",
        after_help = "Example:\n  rot display power HDMI-A-1 off"
    )]
    Power {
        #[arg(help = "Output name from `rot display list`, e.g. DP-1")]
        name: String,
        #[arg(value_enum)]
        state: crate::ui::Switch,
    },

    #[command(
        about = "Keep the current layout",
        long_about = "Write the layout that is running now (mode, scale, position and rotation of every display) to ~/.config/rot/wm.toml so it is restored at the next login. Use after arranging displays with Settings or another tool."
    )]
    Save,
}

impl DisplayCmd {
    pub fn reports(&self) -> bool {
        matches!(self, DisplayCmd::List)
    }
}

#[derive(Serialize)]
struct Row {
    name: String,
    monitor: String,
    mode: Option<String>,
    scale: f64,
    x: i32,
    y: i32,
    transform: &'static str,
}

fn running() -> Result<Vec<HeadCfg>> {
    outputs::running().map_err(|e| anyhow!("{e}; start a rot-wm session first"))
}

fn existing(env: &Env) -> Result<Vec<Value>> {
    let layers = Layers::load(env, Target::WM).map_err(|e| anyhow!(e))?;
    Ok(match layers.effective("output") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    })
}

fn write(env: &Env, records: Vec<Value>) -> Result<()> {
    let saved = crate::store::write(
        env,
        Scope::User,
        Target::WM,
        "output",
        &Value::Array(records),
    )?;
    crate::store::report(env, Scope::User, Target::WM, "output", &saved);
    Ok(())
}

pub fn lock() -> Result<()> {
    rot_desktop::wm::action("lock")
        .map(|_| ())
        .map_err(|e| anyhow!("{e}; start a rot-wm session first"))
}

pub fn run(json: bool, cmd: DisplayCmd) -> Result<()> {
    match cmd {
        DisplayCmd::List => {
            let rows: Vec<Row> = running()?
                .into_iter()
                .map(|h| Row {
                    monitor: h.key,
                    name: h.name,
                    mode: h.mode.map(|m| m.config_string()),
                    scale: h.scale,
                    x: h.x,
                    y: h.y,
                    transform: h.transform.name(),
                })
                .collect();
            emit(json, &rows, |rows| {
                let mut t = fmt::Table::new(&[
                    "Output", "Monitor", "Mode", "Scale", "Position", "Rotation",
                ]);
                for r in rows {
                    t.row([
                        r.name.clone(),
                        r.monitor.clone(),
                        r.mode.clone().unwrap_or_else(|| "off".into()),
                        r.scale.to_string(),
                        format!("{},{}", r.x, r.y),
                        r.transform.to_string(),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        DisplayCmd::Set { name, edit } => set(&name, edit, None),
        DisplayCmd::Power { name, state } => set(&name, Edit::default(), Some(state.on())),
        DisplayCmd::Save => {
            let env = crate::store::env()?;
            let heads = running()?;
            if heads.is_empty() {
                usage!("rot-wm reports no displays");
            }
            write(&env, outputs::merge(&existing(&env)?, &heads))
        }
    }
}

fn set(name: &str, args: Edit, power: Option<bool>) -> Result<()> {
    let Edit {
        mode,
        scale,
        position,
        transform,
        vrr,
    } = args;
    let running = outputs::running().ok();
    let heads = running.as_deref().unwrap_or_default();
    let head = heads.iter().find(|h| h.name == name || h.key == name);
    if power != Some(true) && running.is_some() && head.is_none() {
        let names: Vec<&str> = heads.iter().map(|h| h.name.as_str()).collect();
        usage!("no display {name:?}; connected: {}", names.join(", "));
    }
    let key = head.map_or(name, |h| h.key.as_str());
    let connector = head.map_or(name, |h| h.name.as_str());
    let mut edit = Table::new();
    edit.insert("name".into(), Value::String(key.into()));
    if let Some(m) = mode {
        edit.insert("mode".into(), Value::String(m));
    }
    if let Some(s) = scale {
        edit.insert("scale".into(), Value::Float(s));
    }
    if let Some(p) = position {
        edit.insert("position".into(), Value::String(p));
    }
    if let Some(t) = transform {
        let Some(t) = Transform::parse(&t) else {
            let names: Vec<&str> = Transform::ALL.iter().map(|t| t.name()).collect();
            usage!("unknown rotation {t:?}; use one of {}", names.join(", "));
        };
        edit.insert("transform".into(), Value::String(t.name().into()));
    }
    if let Some(v) = vrr {
        edit.insert("vrr".into(), Value::String(v.name().into()));
    }
    if let Some(on) = power {
        edit.insert(
            "enable".into(),
            Value::String(if on { "yes" } else { "no" }.into()),
        );
    }
    if edit.len() == 1 {
        usage!("nothing to change; give --mode, --scale, --position, --transform or --vrr");
    }
    let env = crate::store::env()?;
    write(&env, outputs::upsert(&existing(&env)?, edit, connector))
}
