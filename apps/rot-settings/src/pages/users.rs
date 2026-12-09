//! Users: the human accounts, the current user's name and password, and
//! adding, removing and promoting accounts. Changes go to AccountsService
//! (polkit asks for authorization); without it every control is replaced by
//! the exact command to run in a terminal. Passwords are changed by
//! `passwd` in a terminal window (see `backends::users`).

use crate::backends::users::{self, Account, UsersState};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "users";

fn line(id: &str, label: &str, text: impl Into<String>) -> Item {
    Item::new(id, label, Kind::Value(text.into()))
}

fn role(a: &Account) -> &'static str {
    if a.admin { "Administrator" } else { "Standard" }
}

fn account(a: &Account, current: bool, service: bool) -> Group {
    let id = |s: &str| format!("users.{}.{s}", a.login);
    let title = if a.full_name.is_empty() {
        a.login.clone()
    } else {
        format!("{} ({})", a.full_name, a.login)
    };
    let title = if current {
        format!("{title}, you")
    } else {
        title
    };
    let mut items = vec![line(
        &id("account"),
        "Account",
        format!("{}, user ID {}", role(a), a.uid),
    )];
    let kw = [
        "account",
        "user",
        "name",
        "password",
        "administrator",
        "sudo",
    ];
    if !service {
        let mut cmd = vec![];
        if current {
            cmd.push(("Full name", users::name_command(&a.login, &a.full_name)));
            cmd.push(("Password", "passwd".to_string()));
        } else {
            cmd.push(("Administrator", users::admin_command(&a.login, !a.admin)));
            cmd.push(("Remove", users::remove_command(&a.login)));
        }
        items.extend(
            cmd.into_iter()
                .map(|(l, c)| line(&id(l), l, format!("In a terminal: {c}")).keywords(kw)),
        );
        return Group::new(title, items);
    }
    if current {
        items.push(
            Item::new(
                id("name"),
                "Full name",
                Kind::Do {
                    button: "Change\u{2026}".into(),
                    op: Op::AskFullName {
                        user: a.login.clone(),
                    },
                    extra: None,
                    enabled: true,
                },
            )
            .keywords(kw),
        );
        items.push(
            Item::new(
                id("password"),
                "Password",
                Kind::Do {
                    button: "Change password\u{2026}".into(),
                    op: Op::UserPassword,
                    extra: None,
                    enabled: true,
                },
            )
            .describe(
                "Opens a terminal window that runs passwd: it asks for the current and the \
                 new password. Settings never sees them.",
            )
            .keywords(kw),
        );
    } else {
        items.push(
            Item::new(
                id("admin"),
                "Administrator",
                Kind::Flip {
                    on: a.admin,
                    op: Op::UserAdmin {
                        user: a.login.clone(),
                        on: a.admin,
                    },
                },
            )
            .describe("Administrators belong to the wheel group and can use sudo.")
            .keywords(kw),
        );
        items.push(
            Item::new(
                id("remove"),
                "Remove account",
                Kind::Do {
                    button: "Remove\u{2026}".into(),
                    op: Op::AskRemoveUser {
                        user: a.login.clone(),
                        uid: a.uid,
                    },
                    extra: None,
                    enabled: true,
                },
            )
            .describe("The home directory is kept.")
            .keywords(kw),
        );
    }
    Group::new(title, items)
}

pub fn page(state: &Feed<UsersState>, service: Option<bool>) -> Page {
    let mut groups = Vec::new();
    match state {
        Feed::Loading => groups.push(Group::new(
            "Accounts",
            vec![line(
                "users.loading",
                "Accounts",
                "Reading the user list\u{2026}",
            )],
        )),
        Feed::Down(e) => groups.push(Group::new(
            "Accounts",
            vec![line("users.down", "Accounts", e.clone())],
        )),
        Feed::Up(st) => {
            // Unknown counts as missing: commands are always correct.
            let service = service == Some(true);
            if !service {
                groups.push(Group::new(
                    "Changes",
                    vec![line(
                        "users.no-service",
                        "AccountsService",
                        "Not available (package accountsservice). Settings does not run \
                         privileged commands: run the commands shown here in a terminal.",
                    )],
                ));
            }
            for a in &st.accounts {
                groups.push(account(a, a.login == st.current, service));
            }
            if st.accounts.is_empty() {
                groups.push(Group::new(
                    "Accounts",
                    vec![line("users.none", "Accounts", "No user accounts found.")],
                ));
            }
            groups.push(Group::new(
                "Add",
                vec![
                    if service {
                        Item::new(
                            "users.add",
                            "New account",
                            Kind::Do {
                                button: "Add user\u{2026}".into(),
                                op: Op::AskAddUser,
                                extra: None,
                                enabled: true,
                            },
                        )
                        .describe(
                            "The new account is a standard account without a password; an \
                         administrator sets one with sudo passwd.",
                        )
                    } else {
                        line(
                            "users.add",
                            "New account",
                            format!(
                                "In a terminal: {}",
                                users::add_command("<name>", "<Full Name>")
                            ),
                        )
                    }
                    .keywords(["add", "create", "new", "user", "account"]),
                ],
            ));
        }
    }
    Page {
        id: ID,
        title: "Users",
        keywords: &["account", "password", "administrator", "sudo", "login name"],
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Feed<UsersState> {
        let a = |login: &str, uid, admin| Account {
            login: login.into(),
            uid,
            full_name: format!("{login} Example"),
            admin,
        };
        Feed::Up(UsersState {
            accounts: vec![a("alice", 1000, true), a("bob", 1001, false)],
            current: "alice".into(),
        })
    }

    fn find<'a>(p: &'a Page, id: &str) -> Option<&'a Item> {
        p.groups.iter().flat_map(|g| &g.items).find(|i| i.id == id)
    }

    #[test]
    fn the_current_user_changes_name_and_password_others_get_admin_and_remove() {
        let p = page(&state(), Some(true));
        assert!(p.groups[0].title.contains("you"));
        assert!(matches!(
            &find(&p, "users.alice.name").unwrap().kind,
            Kind::Do { op: Op::AskFullName { user }, .. } if user == "alice"
        ));
        assert!(matches!(
            &find(&p, "users.alice.password").unwrap().kind,
            Kind::Do {
                op: Op::UserPassword,
                ..
            }
        ));
        assert!(find(&p, "users.alice.admin").is_none(), "no self-demotion");
        assert!(matches!(
            &find(&p, "users.bob.admin").unwrap().kind,
            Kind::Flip { on: false, op: Op::UserAdmin { user, .. } } if user == "bob"
        ));
        assert!(matches!(
            &find(&p, "users.bob.remove").unwrap().kind,
            Kind::Do {
                op: Op::AskRemoveUser { uid: 1001, .. },
                ..
            }
        ));
        assert!(matches!(
            &find(&p, "users.add").unwrap().kind,
            Kind::Do {
                op: Op::AskAddUser,
                ..
            }
        ));
        assert!(matches!(&find(&p, "users.alice.account").unwrap().kind,
            Kind::Value(v) if v == "Administrator, user ID 1000"));
    }

    #[test]
    fn without_accountsservice_every_change_is_a_command() {
        for service in [Some(false), None] {
            let p = page(&state(), service);
            let text = |id: &str| match &find(&p, id).unwrap().kind {
                Kind::Value(v) => v.clone(),
                other => panic!("{id}: {other:?}"),
            };
            assert_eq!(
                text("users.bob.Administrator"),
                "In a terminal: sudo gpasswd -a bob wheel"
            );
            assert_eq!(text("users.bob.Remove"), "In a terminal: sudo userdel bob");
            assert!(text("users.alice.Full name").contains("chfn -f 'alice Example' alice"));
            assert!(text("users.add").contains("sudo useradd -m -c"));
            assert!(find(&p, "users.no-service").is_some());
            for g in &p.groups {
                for i in &g.items {
                    assert!(
                        matches!(i.kind, Kind::Value(_)),
                        "{}: nothing runs without the service",
                        i.id
                    );
                }
            }
        }
    }

    #[test]
    fn loading_and_errors_are_one_line() {
        let p = page(&Feed::Loading, None);
        assert!(find(&p, "users.loading").is_some());
        let p = page(&Feed::Down("getent: not found".into()), None);
        assert!(
            matches!(&find(&p, "users.down").unwrap().kind, Kind::Value(v) if v.contains("getent"))
        );
    }
}
