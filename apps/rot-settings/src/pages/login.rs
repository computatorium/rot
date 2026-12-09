//! Login: the greetd + tuigreet configuration the installer wrote
//! (`/etc/greetd/config.toml`). Changes are validated and installed with
//! `pkexec install` (see `backends::login`). Automatic login is not
//! offered on purpose.

use crate::backends::login::{CONFIG, Flag, LoginState};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "login";

fn flip(id: &str, label: &str, flag: Flag, on: bool, why: &str) -> Item {
    Item::new(
        id,
        label,
        Kind::Flip {
            on,
            op: Op::LoginFlag { flag, on },
        },
    )
    .describe(why)
    .keywords(["greeter", "tuigreet", "greetd", "login"])
}

pub fn page(state: &Feed<LoginState>) -> Page {
    let groups = match state {
        Feed::Loading => vec![Group::new(
            "Login screen",
            vec![Item::new(
                "login.loading",
                "Login screen",
                Kind::Value(format!("Reading {CONFIG}\u{2026}")),
            )],
        )],
        Feed::Down(e) => vec![Group::new(
            "Login screen",
            vec![Item::new(
                "login.down",
                "Login screen",
                Kind::Value(e.clone()),
            )],
        )],
        Feed::Up(st) => {
            let g = &st.greeter;
            let current = g.cmd.clone().unwrap_or_default();
            let mut options: Vec<String> = Vec::new();
            let mut ops: Vec<Op> = Vec::new();
            let mut selected = None;
            if !current.is_empty() && !st.sessions.iter().any(|s| s.command == current) {
                options.push(format!("Custom: {current}"));
                ops.push(Op::LoginSession {
                    command: current.clone(),
                });
                selected = Some(0);
            }
            for s in &st.sessions {
                if s.command == current {
                    selected = Some(options.len());
                }
                options.push(if s.x11 {
                    format!("{} (X11)", s.name)
                } else {
                    s.name.clone()
                });
                ops.push(Op::LoginSession {
                    command: s.command.clone(),
                });
            }
            let session = if options.is_empty() {
                Item::new(
                    "login.session",
                    "Default session",
                    Kind::Value("No sessions are installed.".into()),
                )
            } else {
                Item::new(
                    "login.session",
                    "Default session",
                    Kind::Pick {
                        options,
                        selected,
                        radio: false,
                        ops,
                    },
                )
            }
            .describe(
                "Started when nobody picks another one at the login screen. Automatic login \
                 is not offered: anyone at the machine would get your session without a \
                 password.",
            )
            .keywords(["session", "desktop", "wayland", "x11", "default"]);
            let mut login = vec![session];
            if st.autologin {
                login.push(
                    Item::new(
                        "login.autologin",
                        "Automatic login",
                        Kind::Value(format!(
                            "The file sets [initial_session]; Settings leaves it as it is. \
                             Remove it in {CONFIG} to ask for a password."
                        )),
                    )
                    .keywords(["autologin", "password"]),
                );
            }
            vec![
                Group::new("Session", login),
                Group::new(
                    "Login screen",
                    vec![
                        flip(
                            "login.time",
                            "Show the time",
                            Flag::Time,
                            g.time,
                            "The date and time at the top of the login screen.",
                        ),
                        flip(
                            "login.remember",
                            "Remember the last user",
                            Flag::Remember,
                            g.remember,
                            "Fills in the user name of the last login.",
                        ),
                        flip(
                            "login.remember-session",
                            "Remember each user's session",
                            Flag::RememberSession,
                            g.remember_session,
                            "Starts the session a user chose last time.",
                        ),
                        flip(
                            "login.asterisks",
                            "Show asterisks while typing the password",
                            Flag::Asterisks,
                            g.asterisks,
                            "Without them the field stays empty while typing.",
                        ),
                    ],
                ),
                Group::new(
                    "Saving",
                    vec![Item::new(
                        "login.how",
                        "Configuration",
                        Kind::Value(format!(
                            "{CONFIG} is written as administrator after a password prompt \
                             (polkit). Changes apply at the next login screen."
                        )),
                    )],
                ),
            ]
        }
    };
    Page {
        id: ID,
        title: "Login",
        keywords: &[
            "greetd",
            "tuigreet",
            "session",
            "greeter",
            "display manager",
        ],
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::login::{Greeter, Session};

    fn state(cmd: &str, autologin: bool) -> Feed<LoginState> {
        Feed::Up(LoginState {
            greeter: Greeter::parse(&format!("tuigreet --time --cmd '{cmd}'")).unwrap(),
            sessions: vec![
                Session {
                    name: "Sway".into(),
                    command: "sway".into(),
                    x11: false,
                },
                Session {
                    name: "i3".into(),
                    command: "startx /usr/bin/env i3".into(),
                    x11: true,
                },
            ],
            autologin,
        })
    }

    fn item<'a>(p: &'a Page, id: &str) -> &'a Item {
        p.groups
            .iter()
            .flat_map(|g| &g.items)
            .find(|i| i.id == id)
            .unwrap()
    }

    #[test]
    fn the_default_session_and_switches_show_the_file() {
        let p = page(&state("sway", false));
        match &item(&p, "login.session").kind {
            Kind::Pick {
                options,
                selected,
                ops,
                ..
            } => {
                assert_eq!(options, &["Sway", "i3 (X11)"]);
                assert_eq!(*selected, Some(0));
                assert_eq!(
                    ops[1],
                    Op::LoginSession {
                        command: "startx /usr/bin/env i3".into()
                    }
                );
            }
            k => panic!("{k:?}"),
        }
        assert!(matches!(
            &item(&p, "login.time").kind,
            Kind::Flip {
                on: true,
                op: Op::LoginFlag {
                    flag: Flag::Time,
                    ..
                }
            }
        ));
        assert!(matches!(
            &item(&p, "login.remember").kind,
            Kind::Flip { on: false, .. }
        ));
        assert!(
            item(&p, "login.session")
                .description
                .contains("Automatic login is not offered")
        );
        assert!(
            p.groups
                .iter()
                .flat_map(|g| &g.items)
                .all(|i| i.id != "login.autologin")
        );
    }

    #[test]
    fn a_custom_command_is_listed_and_selected_and_autologin_is_only_reported() {
        let p = page(&state("sway --unsupported-gpu", true));
        match &item(&p, "login.session").kind {
            Kind::Pick {
                options, selected, ..
            } => {
                assert_eq!(options[0], "Custom: sway --unsupported-gpu");
                assert_eq!(*selected, Some(0));
            }
            k => panic!("{k:?}"),
        }
        assert!(
            matches!(&item(&p, "login.autologin").kind, Kind::Value(v) if v.contains("[initial_session]"))
        );
    }

    #[test]
    fn missing_greetd_is_one_line() {
        let p = page(&Feed::Down("/etc/greetd/config.toml does not exist".into()));
        assert!(
            matches!(&item(&p, "login.down").kind, Kind::Value(v) if v.contains("does not exist"))
        );
    }
}
