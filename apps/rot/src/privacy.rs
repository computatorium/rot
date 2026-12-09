use anyhow::Result;
use clap::Subcommand;
use rot_core::cli::emit;
use rot_desktop::privacy;

#[derive(Subcommand)]
pub enum PrivacyCmd {
    Clean,

    ClearRecent,
}

pub fn run(json: bool, cmd: PrivacyCmd) -> Result<()> {
    match cmd {
        PrivacyCmd::Clean => {
            let policy = rot_core::appearance::load_config()?.privacy;
            let done = privacy::clean(&policy)?;
            emit(
                json,
                &serde_json::json!({
                    "recent": done.recent,
                    "trash": done.trash,
                    "temp": done.temp,
                }),
                |v| println!("Removed {v}"),
            )
        }
        PrivacyCmd::ClearRecent => privacy::clear_recent(),
    }
}
