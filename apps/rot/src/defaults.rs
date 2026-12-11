use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::defaults::{self, MimeState, ROLES, RoleView};
use serde::Serialize;

#[derive(Subcommand)]
pub enum DefaultsCmd {
    #[command(
        about = "List the default applications",
        long_about = "List every role (web browser, mail, text editor and so on) with the application that handles it now."
    )]
    Status,

    #[command(
        about = "Show or choose the application for a role",
        long_about = "Without an application, list the applications that can fill the role. With one, make it the default (the same as Settings, Default applications).",
        after_help = "Examples:\n  rot defaults app browser\n  rot defaults app browser firefox.desktop"
    )]
    App {
        #[arg(help = "Role from `rot defaults status`, e.g. browser")]
        role: String,
        #[arg(help = "Application id such as firefox.desktop; omit to list the choices")]
        app: Option<String>,
    },
}

impl DefaultsCmd {
    pub fn reports(&self) -> bool {
        matches!(
            self,
            DefaultsCmd::App { app: None, .. } | DefaultsCmd::Status
        )
    }
}

#[derive(Serialize)]
struct Role {
    role: &'static str,
    label: &'static str,
    current: Option<String>,
    choices: Vec<Choice>,
}

#[derive(Serialize)]
struct Choice {
    id: String,
    name: String,
}

fn roles(state: &MimeState) -> Vec<Role> {
    state
        .roles
        .iter()
        .filter_map(|v: &RoleView| {
            let r = ROLES.get(v.role)?;
            Some(Role {
                role: r.id,
                label: r.label,
                current: v.current.clone(),
                choices: v
                    .candidates
                    .iter()
                    .map(|(id, name)| Choice {
                        id: id.clone(),
                        name: name.clone(),
                    })
                    .collect(),
            })
        })
        .collect()
}

pub fn run(json: bool, cmd: DefaultsCmd) -> Result<()> {
    let env = crate::store::env()?;
    let state = defaults::read_state(&env).map_err(|e| anyhow!(e))?;
    let all = roles(&state);
    let names = || all.iter().map(|r| r.role).collect::<Vec<_>>().join(", ");
    match cmd {
        DefaultsCmd::Status => emit(json, &all, |rows| {
            let mut t = fmt::Table::new(&["Role", "Application"]);
            for r in rows {
                t.row([r.role.to_string(), r.current.clone().unwrap_or_default()]);
            }
            crate::ui::print_table(&t);
        }),
        DefaultsCmd::App { role, app } => {
            let Some(index) = defaults::role_index(&role) else {
                usage!("no role {role:?}; roles: {}", names());
            };
            let Some(row) = all.iter().find(|r| r.role == role) else {
                usage!("no role {role:?}; roles: {}", names());
            };
            match app {
                None => emit(json, &row.choices, |rows| {
                    for c in rows {
                        let mark = if row.current.as_deref() == Some(c.id.as_str()) {
                            "*"
                        } else {
                            " "
                        };
                        println!("{mark} {}  {}", c.id, c.name);
                    }
                }),
                Some(app) => {
                    if !row.choices.iter().any(|c| c.id == app) {
                        let ids: Vec<&str> = row.choices.iter().map(|c| c.id.as_str()).collect();
                        usage!(
                            "{app:?} cannot fill {role}; choose one of: {}",
                            ids.join(", ")
                        );
                    }
                    defaults::set(&env, index, &app).map_err(|e| anyhow!(e))
                }
            }
        }
    }
}
