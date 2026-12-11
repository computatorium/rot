use anyhow::Result;
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::shortcuts::{self, app_label};

#[derive(Subcommand)]
pub enum ShortcutsCmd {
    #[command(
        about = "List the keys apps were given",
        long_about = "List the keyboard shortcuts that apps asked for through the GlobalShortcuts portal and that you allowed: the app, the shortcut, what it does and its keys. They work while any app has focus."
    )]
    List,

    #[command(
        about = "Take back an app's keys",
        long_about = "Remove every key an app was given through the GlobalShortcuts portal and release them in the running session. The app asks again the next time it wants them.",
        after_help = "Example:\n  rot shortcuts list\n  rot shortcuts revoke org.example.Recorder"
    )]
    Revoke {
        #[arg(help = "The app id, as `rot shortcuts list` shows it")]
        app: String,
    },
}

impl ShortcutsCmd {
    pub fn reports(&self) -> bool {
        matches!(self, ShortcutsCmd::List)
    }
}

pub fn run(json: bool, cmd: ShortcutsCmd) -> Result<()> {
    match cmd {
        ShortcutsCmd::List => {
            let grants = shortcuts::load()?;
            let v: Vec<serde_json::Value> = grants
                .iter()
                .map(|g| {
                    serde_json::json!({
                        "app": g.app,
                        "id": g.id,
                        "description": g.description,
                        "keys": g.keys,
                    })
                })
                .collect();
            emit(json, &v, |_| {
                if grants.is_empty() {
                    println!("No app has been given keyboard shortcuts.");
                }
                for g in &grants {
                    let what = if g.description.is_empty() {
                        &g.id
                    } else {
                        &g.description
                    };
                    println!("{}\t{}\t{what}", app_label(&g.app), g.keys);
                }
            })
        }
        ShortcutsCmd::Revoke { app } => {
            let app = if app == app_label("") {
                String::new()
            } else {
                app
            };
            let gone = shortcuts::revoke(&app)?;
            if gone == 0 {
                anyhow::bail!("{} has no keyboard shortcuts", app_label(&app));
            }
            if let Err(e) =
                rot_desktop::wm::request(serde_json::json!({"request": "ungrab", "app": app}))
            {
                eprintln!(
                    "rot: removed, but the running session still holds them until the app closes: {e}"
                );
            }
            println!("Removed {gone} shortcut(s) of {}", app_label(&app));
            Ok(())
        }
    }
}
