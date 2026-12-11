use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::audio::{self, AudioState, Device};

#[derive(Subcommand)]
pub enum AudioCmd {
    #[command(
        about = "List sound devices and their levels",
        long_about = "List the output and input devices with their volume and mute state, and mark the defaults. Needs PipeWire and WirePlumber."
    )]
    Status,

    #[command(
        about = "Set a volume",
        long_about = "Set the volume of the default output, or of the device with --id (numbers from `rot audio status`). Values above 100 amplify, up to 150 (the Sound page of Settings allows the same).",
        after_help = "Examples:\n  rot audio volume 40\n  rot audio volume 80 --id 52"
    )]
    Volume {
        #[arg(value_parser = clap::value_parser!(u16).range(0..=i64::from(audio::MAX_PERCENT)), help = "Percent, 0 to 150")]
        percent: u16,
        #[arg(
            long,
            help = "Device number from `rot audio status`; default output if omitted"
        )]
        id: Option<u32>,
    },

    #[command(about = "Silence the default output or one device")]
    Mute {
        #[arg(long, help = "Device number from `rot audio status`")]
        id: Option<u32>,
    },

    #[command(about = "Turn sound back on for the default output or one device")]
    Unmute {
        #[arg(long, help = "Device number from `rot audio status`")]
        id: Option<u32>,
    },

    #[command(
        about = "Choose the default device",
        long_about = "Make a device the default output or input. Numbers come from `rot audio status`."
    )]
    Default {
        #[arg(help = "Device number")]
        id: u32,
    },
}

impl AudioCmd {
    pub fn reports(&self) -> bool {
        matches!(self, AudioCmd::Status)
    }
}

fn state() -> Result<AudioState> {
    audio::read_state()
        .map_err(|e| anyhow!("{e}; start PipeWire (`systemctl --user start pipewire wireplumber`)"))
}

fn target(state: &AudioState, id: Option<u32>) -> Result<u32> {
    match id.or(state.default_sink) {
        Some(id) => Ok(id),
        None => usage!("there is no default output; pass --id from `rot audio status`"),
    }
}

fn row(t: &mut fmt::Table, kind: &str, d: &Device, default: Option<u32>) {
    t.row([
        d.id.to_string(),
        kind.to_string(),
        if default == Some(d.id) { "default" } else { "" }.to_string(),
        format!("{}%", d.percent),
        if d.muted { "muted" } else { "" }.to_string(),
        d.label.clone(),
    ]);
}

pub fn run(json: bool, cmd: AudioCmd) -> Result<()> {
    let set = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        AudioCmd::Status => emit(json, &state()?, |s| {
            let mut t = fmt::Table::new(&["Id", "Kind", "", "Level", "", "Device"]);
            for d in &s.sinks {
                row(&mut t, "output", d, s.default_sink);
            }
            for d in &s.sources {
                row(&mut t, "input", d, s.default_source);
            }
            crate::ui::print_table(&t);
        }),
        AudioCmd::Volume { percent, id } => {
            let s = state()?;
            set(audio::set_volume(target(&s, id)?, f64::from(percent)))
        }
        AudioCmd::Mute { id } => {
            let s = state()?;
            set(audio::set_mute(target(&s, id)?, true))
        }
        AudioCmd::Unmute { id } => {
            let s = state()?;
            set(audio::set_mute(target(&s, id)?, false))
        }
        AudioCmd::Default { id } => set(audio::set_default(id)),
    }
}
