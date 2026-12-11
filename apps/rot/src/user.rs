use anyhow::{Result, anyhow};
use clap::{Subcommand, ValueEnum};
use rot_core::cli::{confirm_word, emit};
use rot_core::{fmt, usage};
use rot_desktop::abus::block_on_bus;
use rot_desktop::users::{self, Account, UsersState};

#[derive(Clone, Copy, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum UserCmd {
    #[command(about = "List the people who can sign in")]
    List,

    #[command(
        about = "Add a user",
        long_about = "Create a user with a home folder through AccountsService (administrator authorization). Set the password afterwards with `sudo passwd NAME`.",
        after_help = "Example:\n  rot user add ada --name 'Ada Lovelace'"
    )]
    Add {
        #[arg(help = "Login name: lowercase letters, digits, - and _")]
        login: String,
        #[arg(long, default_value = "", help = "Full name")]
        name: String,
    },

    #[command(about = "Change a user's full name")]
    Rename {
        #[arg(help = "Login name")]
        login: String,
        #[arg(help = "New full name")]
        name: String,
    },

    #[command(about = "Give or take away administrator rights")]
    Admin {
        #[arg(help = "Login name")]
        login: String,
        #[arg(value_enum)]
        state: Switch,
    },

    #[command(
        about = "Remove a user",
        long_about = "Remove the account but keep its home folder. Asks you to type the login name first."
    )]
    Remove {
        #[arg(help = "Login name")]
        login: String,
    },
}

impl UserCmd {
    pub fn reports(&self) -> bool {
        matches!(self, UserCmd::List)
    }
}

fn state() -> Result<UsersState> {
    users::read_state().map_err(|e| anyhow!(e))
}

fn account(state: &UsersState, login: &str) -> Result<Account> {
    match state.accounts.iter().find(|a| a.login == login) {
        Some(a) => Ok(a.clone()),
        None => {
            let names: Vec<&str> = state.accounts.iter().map(|a| a.login.as_str()).collect();
            usage!("no user {login:?}; known: {}", names.join(", "))
        }
    }
}

pub fn run(json: bool, yes: bool, cmd: UserCmd) -> Result<()> {
    let done = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        UserCmd::List => emit(json, &state()?, |s| {
            let mut t = fmt::Table::new(&["Login", "Name", "Uid", "Administrator"]);
            for a in &s.accounts {
                t.row([
                    a.login.clone(),
                    a.full_name.clone(),
                    a.uid.to_string(),
                    if a.admin { "yes" } else { "" }.to_string(),
                ]);
            }
            crate::ui::print_table(&t);
        }),
        UserCmd::Add { login, name } => done(block_on_bus(true, async |c| {
            users::create(c, &login, &name).await
        })),
        UserCmd::Rename { login, name } => {
            account(&state()?, &login)?;
            done(block_on_bus(true, async |c| {
                users::set_full_name(c, &login, &name).await
            }))
        }
        UserCmd::Admin { login, state: on } => {
            account(&state()?, &login)?;
            done(block_on_bus(true, async |c| {
                users::set_admin(c, &login, matches!(on, Switch::On)).await
            }))
        }
        UserCmd::Remove { login } => {
            let a = account(&state()?, &login)?;
            if !confirm_word(&login, yes)? {
                rot_core::cli::declined();
                return Ok(());
            }
            done(block_on_bus(true, async |c| {
                users::delete(c, &a.login, a.uid).await
            }))
        }
    }
}
