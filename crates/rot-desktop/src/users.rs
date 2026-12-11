use std::path::Path;

use rot_sys::fsutil;
use rot_sys::process::shell_quote;
use zbus::Connection;
use zbus::zvariant::OwnedObjectPath;

pub const ACCOUNTS: &str = "org.freedesktop.Accounts";
const PATH: &str = "/org/freedesktop/Accounts";
const I_MANAGER: &str = "org.freedesktop.Accounts";
const I_USER: &str = "org.freedesktop.Accounts.User";

const UID_MIN: u32 = 1000;
const UID_MAX: u32 = 60000;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Account {
    pub login: String,
    pub uid: u32,
    pub full_name: String,

    pub admin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct UsersState {
    pub accounts: Vec<Account>,
    pub current: String,
}

pub fn parse_wheel(group: &str) -> (Option<u32>, Vec<String>) {
    let Some(line) = group.lines().find(|l| l.starts_with("wheel:")) else {
        return (None, Vec::new());
    };
    let f: Vec<&str> = line.trim().split(':').collect();
    let gid = f.get(2).and_then(|g| g.parse().ok());
    let members = f
        .get(3)
        .map(|m| {
            m.split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    (gid, members)
}

pub fn parse_passwd(passwd: &str, wheel: &str) -> Vec<Account> {
    let (wheel_gid, members) = parse_wheel(wheel);
    let mut out: Vec<Account> = passwd
        .lines()
        .filter_map(|l| {
            let &[login, _, uid, gid, gecos, _, _, ..] =
                l.split(':').collect::<Vec<&str>>().as_slice()
            else {
                return None;
            };
            if login.is_empty() {
                return None;
            }
            let uid: u32 = uid.parse().ok()?;
            let gid: Option<u32> = gid.parse().ok();
            if !(UID_MIN..UID_MAX).contains(&uid) {
                return None;
            }
            Some(Account {
                login: login.to_string(),
                uid,
                full_name: gecos.split(',').next().unwrap_or("").trim().to_string(),
                admin: members.iter().any(|m| m == login)
                    || (wheel_gid.is_some() && gid == wheel_gid),
            })
        })
        .collect();
    out.sort_by_key(|a| a.uid);
    out
}

fn read_db(path: &str) -> Result<String, String> {
    fsutil::read_opt(Path::new(path))
        .map(Option::unwrap_or_default)
        .map_err(|e| format!("{e:#}"))
}

pub fn current_user() -> String {
    rot_sys::user::user_name(rot_sys::user::uid()).unwrap_or_default()
}

pub fn read_state() -> Result<UsersState, String> {
    let passwd = read_db("/etc/passwd")?;
    let wheel = read_db("/etc/group")?;
    let current = current_user();
    let mut accounts = parse_passwd(&passwd, &wheel);
    accounts.sort_by_key(|a| (a.login != current, a.uid));
    Ok(UsersState { accounts, current })
}

pub fn valid_login(s: &str) -> Result<(), String> {
    let ok = !s.is_empty()
        && s.len() <= 32
        && s.chars().enumerate().all(|(i, c)| {
            c.is_ascii_lowercase() || c == '_' || (i > 0 && (c.is_ascii_digit() || c == '-'))
        });
    if ok {
        Ok(())
    } else {
        Err(
            "A user name has 1 to 32 characters: lowercase letters, digits, - and _, \
             not starting with a digit or -."
                .into(),
        )
    }
}

pub fn valid_full_name(s: &str) -> Result<(), String> {
    if s.chars().count() > 100 || s.chars().any(|c| c.is_control() || ":,=".contains(c)) {
        Err("A full name is at most 100 characters without : , = or control characters.".into())
    } else {
        Ok(())
    }
}

pub fn name_command(login: &str, full: &str) -> String {
    format!("chfn -f {} {}", shell_quote(full), shell_quote(login))
}

pub fn add_command(login: &str, full: &str) -> String {
    let (l, f) = (shell_quote(login), shell_quote(full));
    format!("sudo useradd -m -c {f} {l} && sudo passwd {l}")
}

pub fn remove_command(login: &str) -> String {
    format!("sudo userdel {}", shell_quote(login))
}

pub fn admin_command(login: &str, on: bool) -> String {
    let flag = if on { "-a" } else { "-d" };
    format!("sudo gpasswd {flag} {} wheel", shell_quote(login))
}

fn service_missing(e: &zbus::Error) -> bool {
    const MISSING: [&str; 2] = [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
    ];
    match e {
        zbus::Error::FDO(b) => matches!(
            **b,
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)
        ),
        zbus::Error::MethodError(name, _, _) => MISSING.contains(&name.as_str()),
        _ => false,
    }
}

async fn call<B>(
    conn: &Connection,
    path: &str,
    iface: &'static str,
    method: &'static str,
    body: &B,
    cmd: &str,
) -> Result<zbus::Message, String>
where
    B: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    conn.call_method(Some(ACCOUNTS), path, Some(iface), method, body)
        .await
        .map_err(|e| {
            if service_missing(&e) {
                format!(
                    "AccountsService is not installed (package accountsservice). \
                     Run this in a terminal: {cmd}"
                )
            } else {
                format!(
                    "AccountsService: {e}. Changing accounts needs a polkit authorization prompt, \
                     which a text terminal or SSH session cannot show. Run this instead: {cmd}"
                )
            }
        })
}

async fn find(conn: &Connection, user: &str, cmd: &str) -> Result<String, String> {
    let m = call(conn, PATH, I_MANAGER, "FindUserByName", &(user,), cmd).await?;
    let p: OwnedObjectPath = m
        .body()
        .deserialize()
        .map_err(|e| format!("AccountsService: {e}"))?;
    Ok(p.as_str().to_string())
}

pub async fn present(conn: &Connection) -> Result<bool, String> {
    let e = |e: zbus::Error| e.to_string();
    let bus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let name = zbus::names::BusName::try_from(ACCOUNTS).map_err(|e| e.to_string())?;
    if bus.name_has_owner(name).await.map_err(|e| e.to_string())? {
        return Ok(true);
    }
    Ok(bus
        .list_activatable_names()
        .await
        .map_err(|e| e.to_string())?
        .iter()
        .any(|n| n.as_str() == ACCOUNTS))
}

pub async fn create(conn: &Connection, login: &str, full: &str) -> Result<(), String> {
    valid_login(login)?;
    valid_full_name(full)?;
    let cmd = add_command(login, full);
    call(
        conn,
        PATH,
        I_MANAGER,
        "CreateUser",
        &(login, full, 0i32),
        &cmd,
    )
    .await?;
    Ok(())
}

pub fn guard_removal(state: &UsersState, login: &str) -> Result<(), String> {
    if login == state.current {
        return Err("You cannot remove the account you are signed in with.".into());
    }
    guard_last_admin(state, login, "remove")
}

pub fn guard_demotion(state: &UsersState, login: &str) -> Result<(), String> {
    if login == state.current {
        return Err("You cannot take administrator rights from your own account.".into());
    }
    guard_last_admin(state, login, "demote")
}

fn guard_last_admin(state: &UsersState, login: &str, verb: &str) -> Result<(), String> {
    let admins = state.accounts.iter().filter(|a| a.admin).count();
    let is_admin = state.accounts.iter().any(|a| a.login == login && a.admin);
    if is_admin && admins <= 1 {
        Err(format!(
            "{login} is the last administrator; make another user an administrator before you {verb} this one."
        ))
    } else {
        Ok(())
    }
}

pub async fn delete(conn: &Connection, login: &str, uid: u32) -> Result<(), String> {
    guard_removal(&read_state()?, login)?;
    let cmd = remove_command(login);
    call(
        conn,
        PATH,
        I_MANAGER,
        "DeleteUser",
        &(i64::from(uid), false),
        &cmd,
    )
    .await?;
    Ok(())
}

pub async fn set_full_name(conn: &Connection, login: &str, full: &str) -> Result<(), String> {
    valid_full_name(full)?;
    let cmd = name_command(login, full);
    let path = find(conn, login, &cmd).await?;
    call(conn, &path, I_USER, "SetRealName", &(full,), &cmd).await?;
    Ok(())
}

pub async fn set_admin(conn: &Connection, login: &str, on: bool) -> Result<(), String> {
    if !on {
        guard_demotion(&read_state()?, login)?;
    }
    let cmd = admin_command(login, on);
    let path = find(conn, login, &cmd).await?;
    call(
        conn,
        &path,
        I_USER,
        "SetAccountType",
        &(i32::from(on),),
        &cmd,
    )
    .await?;
    Ok(())
}
