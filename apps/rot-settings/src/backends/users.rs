//! Users: the human accounts from `getent passwd` (UID 1000 to 59999) and
//! the members of `wheel` ("Administrator"), changed through AccountsService
//! (`org.freedesktop.Accounts`) on the D-Bus worker. AccountsService asks
//! polkit itself, so Settings never runs a privileged command; without it
//! the page shows the exact `useradd`/`userdel`/`gpasswd`/`chfn` command.
//!
//! Passwords: AccountsService `SetPassword` needs a crypt(3) hash and
//! administrator rights, and `passwd` through a pty is fragile (PAM
//! prompts, locale, echo handling). The robust choice is to open
//! `passwd` in the Default-applications terminal (`<terminal> -e passwd`)
//! for the current user: PAM asks for the current and the
//! new password in a terminal, and Settings never sees a secret.

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, shell_quote};
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::OwnedObjectPath;

use crate::live::{Op, Update};

pub const ACCOUNTS: &str = "org.freedesktop.Accounts";
const PATH: &str = "/org/freedesktop/Accounts";
const I_MANAGER: &str = "org.freedesktop.Accounts";
const I_USER: &str = "org.freedesktop.Accounts.User";

/// First and last (exclusive) UID of human accounts (`UID_MIN`/`UID_MAX`
/// of login.defs; 65534 is `nobody`).
const UID_MIN: u32 = 1000;
const UID_MAX: u32 = 60000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    pub uid: u32,
    pub full_name: String,
    /// Member of `wheel`.
    pub admin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsersState {
    /// The current user first, then by UID.
    pub accounts: Vec<Account>,
    pub current: String,
}

/// `wheel:x:998:alice,bob` → (gid, members).
pub fn parse_wheel(group: &str) -> (Option<u32>, Vec<String>) {
    let Some(line) = group.lines().find(|l| !l.trim().is_empty()) else {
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

/// Human accounts of `getent passwd` output; `wheel` is `getent group wheel`.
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

fn getent(args: &[&str]) -> Result<(bool, String), String> {
    let cmd = Cmd::tool("getent")
        .map_err(|e| format!("getent: {e:#}"))?
        .args(args);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("getent {}: {e:#}", args.join(" ")))?;
    Ok((f.success(), f.stdout_str()))
}

/// The user running Settings.
pub fn current_user() -> String {
    ["USER", "LOGNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

/// Blocks (two short processes); runs on a worker thread.
pub fn read_state() -> Result<UsersState, String> {
    let (ok, passwd) = getent(&["passwd"])?;
    if !ok {
        return Err("getent passwd failed".into());
    }
    // A missing group is not an error: nobody is an administrator.
    let wheel = getent(&["group", "wheel"])
        .map(|(_, s)| s)
        .unwrap_or_default();
    let current = current_user();
    let mut accounts = parse_passwd(&passwd, &wheel);
    accounts.sort_by_key(|a| (a.login != current, a.uid));
    Ok(UsersState { accounts, current })
}

// -- what to type when AccountsService is not there ------------------------

/// A login name `useradd` accepts and AccountsService creates.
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

/// A full name that fits the GECOS field.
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

/// Keeps the home directory.
pub fn remove_command(login: &str) -> String {
    format!("sudo userdel {}", shell_quote(login))
}

pub fn admin_command(login: &str, on: bool) -> String {
    let flag = if on { "-a" } else { "-d" };
    format!("sudo gpasswd {flag} {} wheel", shell_quote(login))
}

fn command_of(op: &Op) -> String {
    match op {
        Op::UserFullName { user, full } => name_command(user, full),
        Op::UserAdd { user, full } => add_command(user, full),
        Op::UserRemove { user, .. } => remove_command(user),
        Op::UserAdmin { user, on } => admin_command(user, *on),
        _ => String::new(),
    }
}

// -- AccountsService --------------------------------------------------------

/// True when the error says nobody serves `org.freedesktop.Accounts`.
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
                format!("AccountsService: {e}")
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

pub async fn act(conn: &Connection, op: &Op) -> Result<(), String> {
    let cmd = command_of(op);
    match op {
        Op::UserAdd { user, full } => {
            valid_login(user)?;
            valid_full_name(full)?;
            // 0 = standard account; the administrator switch is one step later.
            let body = (user.as_str(), full.as_str(), 0i32);
            call(conn, PATH, I_MANAGER, "CreateUser", &body, &cmd).await?;
        }
        Op::UserRemove { uid, .. } => {
            // The home directory stays (removeFiles = false).
            let body = (i64::from(*uid), false);
            call(conn, PATH, I_MANAGER, "DeleteUser", &body, &cmd).await?;
        }
        Op::UserFullName { user, full } => {
            valid_full_name(full)?;
            let path = find(conn, user, &cmd).await?;
            call(conn, &path, I_USER, "SetRealName", &(full.as_str(),), &cmd).await?;
        }
        Op::UserAdmin { user, on } => {
            let path = find(conn, user, &cmd).await?;
            let body = (i32::from(*on),);
            call(conn, &path, I_USER, "SetAccountType", &body, &cmd).await?;
        }
        _ => {}
    }
    Ok(())
}

/// Reports whether AccountsService is running or can be started.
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

/// The Users page's feed: one answer per connection.
pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    waker.send_latest("accounts", Update::Accounts(present(conn).await?));
    Ok(())
}

/// Open `passwd` in the terminal of Default applications (see the module
/// comment).
pub fn change_password() -> Result<(), String> {
    use rot_desktop::launch;
    let argv = launch::in_terminal(&launch::terminal(), &["passwd".to_string()]);
    launch::launch(&argv, None).map_err(|e| format!("{e:#}. Run this in a terminal: passwd"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\n\
        nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin\n\
        greeter:x:970:970:Greeter:/var/lib/greeter:/usr/bin/nologin\n\
        bob:x:1001:1001:Bob B.,,,:/home/bob:/bin/zsh\n\
        alice:x:1000:998:Alice Example,Room 1,,:/home/alice:/bin/bash\n\
        carol:x:1002:1002::/home/carol:/bin/bash\n\
        broken line\n";

    #[test]
    fn passwd_lists_human_accounts_with_wheel_membership() {
        let a = parse_passwd(PASSWD, "wheel:x:998:bob\n");
        let names: Vec<_> = a
            .iter()
            .map(|a| (a.login.as_str(), a.uid, a.admin))
            .collect();
        // alice has wheel as primary group, bob is a listed member.
        assert_eq!(
            names,
            [
                ("alice", 1000, true),
                ("bob", 1001, true),
                ("carol", 1002, false)
            ]
        );
        assert_eq!(a[0].full_name, "Alice Example");
        assert_eq!(a[1].full_name, "Bob B.");
        assert_eq!(a[2].full_name, "");
        let a = parse_passwd(PASSWD, "");
        assert!(a.iter().all(|a| !a.admin), "no wheel group: no admin");
    }

    #[test]
    fn wheel_line_parsing() {
        assert_eq!(
            parse_wheel("wheel:x:10:a,b,\n"),
            (Some(10), vec!["a".into(), "b".into()])
        );
        assert_eq!(parse_wheel("wheel:x:10:\n"), (Some(10), vec![]));
        assert_eq!(parse_wheel(""), (None, vec![]));
    }

    #[test]
    fn names_are_validated_and_commands_are_exact() {
        assert!(valid_login("alice_1").is_ok());
        for bad in ["", "Alice", "1abc", "-x", "a b", "a:b", &"a".repeat(33)] {
            assert!(valid_login(bad).is_err(), "{bad:?}");
        }
        assert!(valid_full_name("Alice O'Neil").is_ok());
        assert!(valid_full_name("a:b").is_err());
        assert!(valid_full_name("a,b").is_err());
        assert_eq!(
            name_command("alice", "Alice O'Neil"),
            r"chfn -f 'Alice O'\''Neil' alice"
        );
        assert_eq!(
            add_command("bob", "Bob B"),
            "sudo useradd -m -c 'Bob B' bob && sudo passwd bob"
        );
        assert_eq!(remove_command("bob"), "sudo userdel bob");
        assert_eq!(admin_command("bob", true), "sudo gpasswd -a bob wheel");
        assert_eq!(admin_command("bob", false), "sudo gpasswd -d bob wheel");
    }

    type Calls = Arc<Mutex<Vec<String>>>;

    struct FakeManager(Calls);

    #[zbus::interface(name = "org.freedesktop.Accounts")]
    impl FakeManager {
        fn find_user_by_name(&self, name: String) -> zbus::fdo::Result<OwnedObjectPath> {
            self.0.lock().unwrap().push(format!("find {name}"));
            if name == "ghost" {
                return Err(zbus::fdo::Error::Failed("no such user".into()));
            }
            Ok(
                OwnedObjectPath::try_from(format!("/org/freedesktop/Accounts/User_{name}"))
                    .unwrap(),
            )
        }
        fn create_user(&self, name: String, full: String, kind: i32) -> OwnedObjectPath {
            self.0
                .lock()
                .unwrap()
                .push(format!("create {name} {full} {kind}"));
            OwnedObjectPath::try_from("/org/freedesktop/Accounts/User2000").unwrap()
        }
        fn delete_user(&self, id: i64, remove_files: bool) {
            self.0
                .lock()
                .unwrap()
                .push(format!("delete {id} {remove_files}"));
        }
    }

    struct FakeUser(Calls);

    #[zbus::interface(name = "org.freedesktop.Accounts.User")]
    impl FakeUser {
        fn set_real_name(&self, name: String) {
            self.0.lock().unwrap().push(format!("name {name}"));
        }
        fn set_account_type(&self, kind: i32) {
            self.0.lock().unwrap().push(format!("type {kind}"));
        }
    }

    fn private_bus() -> Option<(std::process::Child, String)> {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let mut d = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut addr = String::new();
        BufReader::new(d.stdout.take()?).read_line(&mut addr).ok()?;
        Some((d, addr.trim().to_string()))
    }

    async fn connect(addr: &str, calls: Option<Calls>) -> Connection {
        let mut b = zbus::connection::Builder::address(addr)
            .unwrap()
            .internal_executor(false);
        if let Some(c) = calls {
            b = b
                .serve_at(PATH, FakeManager(c.clone()))
                .unwrap()
                .serve_at("/org/freedesktop/Accounts/User_alice", FakeUser(c))
                .unwrap()
                .name(ACCOUNTS)
                .unwrap();
        }
        b.build().await.unwrap()
    }

    /// The operations against a fake AccountsService on a private bus
    /// (never the real system bus).
    #[test]
    fn operations_map_to_accounts_service_calls() {
        let Some((mut daemon, addr)) = private_bus() else {
            return;
        };
        let calls: Calls = Arc::default();
        let r = async_io::block_on(async {
            let svc = connect(&addr, Some(calls.clone())).await;
            let me = connect(&addr, None).await;
            let scenario = async {
                let u = |s: &str| s.to_string();
                assert!(present(&me).await?);
                let ops = [
                    Op::UserAdd {
                        user: u("bob"),
                        full: u("Bob B"),
                    },
                    Op::UserFullName {
                        user: u("alice"),
                        full: u("Alice A"),
                    },
                    Op::UserAdmin {
                        user: u("alice"),
                        on: true,
                    },
                    Op::UserAdmin {
                        user: u("alice"),
                        on: false,
                    },
                    Op::UserRemove {
                        user: u("bob"),
                        uid: 1001,
                    },
                ];
                for op in &ops {
                    act(&me, op).await?;
                }
                let e = act(
                    &me,
                    &Op::UserAdmin {
                        user: u("ghost"),
                        on: true,
                    },
                )
                .await
                .unwrap_err();
                assert!(e.contains("no such user"), "{e}");
                // Invalid input never reaches the bus.
                let bad = Op::UserAdd {
                    user: u("Bad Name"),
                    full: u(""),
                };
                assert!(act(&me, &bad).await.is_err());
                Ok::<(), String>(())
            };
            futures_lite::future::or(
                scenario,
                futures_lite::future::or(
                    rot_desktop::abus::drive(&svc),
                    rot_desktop::abus::drive(&me),
                ),
            )
            .await
        });
        let _ = daemon.kill();
        let _ = daemon.wait();
        r.unwrap();
        let got = calls.lock().unwrap().clone();
        assert_eq!(
            got,
            [
                "create bob Bob B 0",
                "find alice",
                "name Alice A",
                "find alice",
                "type 1",
                "find alice",
                "type 0",
                "delete 1001 false",
                "find ghost",
            ]
        );
    }

    /// On a bus without AccountsService the error names the package and the
    /// exact command, and availability is false.
    #[test]
    fn a_missing_service_gives_the_command() {
        let Some((mut daemon, addr)) = private_bus() else {
            return;
        };
        let r = async_io::block_on(async {
            let me = connect(&addr, None).await;
            let op = Op::UserAdmin {
                user: "alice".into(),
                on: true,
            };
            let scenario = async {
                let there = present(&me).await?;
                Ok::<_, String>((there, act(&me, &op).await))
            };
            let driver = async {
                rot_desktop::abus::drive(&me).await?;
                Err("driver ended".to_string())
            };
            futures_lite::future::or(scenario, driver).await
        });
        let _ = daemon.kill();
        let _ = daemon.wait();
        let (there, res) = r.unwrap();
        assert!(!there);
        let e = res.unwrap_err();
        assert!(
            e.contains("accountsservice") && e.contains("sudo gpasswd -a alice wheel"),
            "{e}"
        );
        let nf = zbus::Error::FDO(Box::new(zbus::fdo::Error::ServiceUnknown("x".into())));
        assert!(service_missing(&nf));
        assert!(!service_missing(&zbus::Error::Failure("x".into())));
    }
}
