use crate::backends::login::LoginState;
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use rot_core::greeter::{CONFIG, Flag, Kind as Greeters};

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
            let which = Item::new(
                "login.greeter",
                "Login screen",
                Kind::Pick {
                    options: Greeters::ALL
                        .iter()
                        .map(|k| k.label().to_string())
                        .collect(),
                    selected: Greeters::ALL.iter().position(|k| *k == g.kind),
                    radio: false,
                    ops: Greeters::ALL
                        .iter()
                        .map(|kind| Op::LoginKind { kind: *kind })
                        .collect(),
                },
            )
            .describe(
                "The Rot greeter is themed like the desktop. tuigreet is the plain text \
                 fallback if the graphical one cannot start.",
            )
            .keywords(["greeter", "tuigreet", "graphical", "text"]);
            let mut screen = vec![which];
            if g.kind == Greeters::Tuigreet {
                screen.extend([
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
                ]);
            }
            vec![
                Group::new("Session", login),
                Group::new("Login screen", screen),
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
