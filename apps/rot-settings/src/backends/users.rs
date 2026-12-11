use rot_desktop::users::{self, present};
use rot_ui::Waker;
use zbus::Connection;

use crate::live::{Op, Update};

pub use rot_desktop::users::{
    Account, UsersState, add_command, admin_command, name_command, read_state, remove_command,
    valid_full_name, valid_login,
};

pub async fn act(conn: &Connection, op: &Op) -> Result<(), String> {
    match op {
        Op::UserAdd { user, full } => users::create(conn, user, full).await,
        Op::UserRemove { user, uid } => users::delete(conn, user, *uid).await,
        Op::UserFullName { user, full } => users::set_full_name(conn, user, full).await,
        Op::UserAdmin { user, on } => users::set_admin(conn, user, *on).await,
        _ => Ok(()),
    }
}

pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    waker.send_latest("accounts", Update::Accounts(present(conn).await?));
    Ok(())
}

pub fn change_password() -> Result<(), String> {
    use rot_desktop::launch;
    let argv = launch::in_terminal(&launch::terminal(), &["passwd".to_string()]);
    launch::launch(&argv, None).map_err(|e| format!("{e:#}. Run this in a terminal: passwd"))
}
