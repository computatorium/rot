use anyhow::Result;
use clap::Subcommand;
use rot_core::cli::emit;
use rot_desktop::privacy;

#[derive(Subcommand)]
pub enum PrivacyCmd {
    #[command(
        about = "Clear what the privacy policy says",
        long_about = "Clear the recent-files list, the trash and the temporary files, each only if the `privacy` section of rot.toml asks for it, and report what was removed.",
        after_help = "Example:\n  rot config set privacy.clear_trash true\n  rot privacy clean"
    )]
    Clean,

    #[command(
        about = "Forget the recent-files list",
        long_about = "Empty the list of recently used files that applications show."
    )]
    ClearRecent,
}

impl PrivacyCmd {
    pub fn reports(&self) -> bool {
        matches!(self, PrivacyCmd::Clean)
    }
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
