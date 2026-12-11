use std::cell::RefCell;
use std::rc::Rc;

use rot_ui::{
    Align, ButtonRole, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, DialogWidth,
    Id, Label, Layout, Space, Tone, Ui,
};

use crate::connect::Scheme;
use crate::ops::{Conflict, Resolution, Side};
use rot_core::fmt;
use rot_core::schema::{Source, Ty};

pub const CANCEL: u32 = 0;
pub const OK: u32 = 1;

pub const REPLACE: u32 = 11;
pub const REPLACE_ALL: u32 = 12;
pub const SKIP: u32 = 13;
pub const SKIP_ALL: u32 = 14;
pub const KEEP_BOTH: u32 = 15;

pub fn answer(button: Option<u32>) -> (Resolution, bool) {
    match button {
        Some(REPLACE) => (Resolution::Replace, false),
        Some(REPLACE_ALL) => (Resolution::Replace, true),
        Some(SKIP) => (Resolution::Skip, false),
        Some(SKIP_ALL) => (Resolution::Skip, true),
        Some(KEEP_BOTH) => (Resolution::KeepBoth, false),
        _ => (Resolution::Cancel, true),
    }
}

fn describe(s: &Side) -> String {
    if s.is_dir {
        format!(
            "{} (folder), modified {}",
            s.path.display(),
            fmt::datetime(s.mtime)
        )
    } else {
        format!(
            "{} ({}), modified {}",
            s.path.display(),
            fmt::bytes(s.size),
            fmt::datetime(s.mtime)
        )
    }
}

pub fn conflict(c: &Conflict) -> DialogSpec {
    let name = c
        .existing
        .path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let place = c
        .existing
        .path
        .parent()
        .map_or_else(String::new, |p| p.display().to_string());
    let text = [
        format!("\"{name}\" already exists in {place}."),
        format!("Existing: {}", describe(&c.existing)),
        format!("Incoming: {}", describe(&c.incoming)),
        "Replace deletes the existing item; Keep both gives the new one another name.".to_string(),
    ]
    .join("\n");
    DialogSpec::new("Name conflict", DialogBody::Text(text))
        .width(DialogWidth::Wide)
        .button(DialogButton::new(
            CANCEL,
            "Cancel operation",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(REPLACE, "Replace", ButtonRole::Secondary).destructive())
        .button(DialogButton::new(REPLACE_ALL, "Replace all", ButtonRole::Secondary).destructive())
        .button(DialogButton::new(SKIP, "Skip", ButtonRole::Secondary))
        .button(DialogButton::new(
            SKIP_ALL,
            "Skip all",
            ButtonRole::Secondary,
        ))
        .button(DialogButton::new(
            KEEP_BOTH,
            "Keep both",
            ButtonRole::Primary,
        ))
}

pub const NAME: &str = "name";

pub fn ask_name(
    title: &str,
    prompt: String,
    initial: &str,
    select: std::ops::Range<usize>,
    action: &str,
) -> DialogSpec {
    DialogSpec::new(title, DialogBody::Text(prompt))
        .text_field_selected(NAME, "Name", initial, select)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, action, ButtonRole::Primary))
}

pub const FIND: &str = "find";
pub const REPLACE_WITH: &str = "replace";
pub const START: &str = "start";
pub const LOWER: &str = "lower";
pub const UPPER: &str = "upper";
pub const EXT: &str = "ext";
pub const PATTERN: &str = "pattern";
pub const RECURSIVE: &str = "recursive";
pub const QUERY: &str = "query";
pub const OWNER: &str = "owner";
pub const GROUP: &str = "group";
pub const CHOWN: u32 = 21;
pub const CONTENT: &str = "content";
pub const SCHEME: &str = "scheme";
pub const HOST: &str = "host";
pub const PORT: &str = "port";
pub const PATH: &str = "path";
pub const USER: &str = "user";
pub const PASSWORD: &str = "password";
pub const REMEMBER: &str = "remember";
const MAX_PORT: f64 = 65535.0;

pub fn connect() -> DialogSpec {
    let schemes = Scheme::ALL
        .iter()
        .map(|s| (s.id().to_string(), s.title().to_string()))
        .collect();
    DialogSpec::new(
        "Connect to server",
        DialogBody::Text(
            "Leave the port at 0 for the usual one. For SMB the path starts with the share. Leave the password empty to use the saved one or a key.".into(),
        ),
    )
    .width(DialogWidth::Wide)
    .pick_field(SCHEME, "Type", Ty::Choice(schemes), Scheme::Sftp.id())
    .text_field(HOST, "Server", "")
    .number_field(PORT, "Port", 0.0..=MAX_PORT, 0.0)
    .text_field(PATH, "Path", "")
    .text_field(USER, "User name", "")
    .password_field(PASSWORD, "Password")
    .check_field(REMEMBER, "Remember this server and password", true)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Connect", ButtonRole::Primary))
}

pub fn unlock(label: &str) -> DialogSpec {
    DialogSpec::new(
        "Unlock drive",
        DialogBody::Text(format!("Enter the passphrase of {label}.")),
    )
    .password_field(PASSWORD, "Passphrase")
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Unlock", ButtonRole::Primary))
}

pub fn pattern() -> DialogSpec {
    DialogSpec::new(
        "Select by pattern",
        DialogBody::Text(
            "Select the items whose names match. Use * for any text and ? for one character."
                .into(),
        ),
    )
    .text_field_selected(PATTERN, "Pattern", "*", 0..1)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Select", ButtonRole::Primary))
}

const ACCESS: [(&str, &str, u32); 9] = [
    ("owner_read", "Owner can read", 0o400),
    ("owner_write", "Owner can write", 0o200),
    ("owner_run", "Owner can run or open", 0o100),
    ("group_read", "Group can read", 0o040),
    ("group_write", "Group can write", 0o020),
    ("group_run", "Group can run or open", 0o010),
    ("other_read", "Everyone else can read", 0o004),
    ("other_write", "Everyone else can write", 0o002),
    ("other_run", "Everyone else can run or open", 0o001),
];

pub fn permissions(mode: u32) -> DialogSpec {
    let mut spec = DialogSpec::new(
        "Permissions",
        DialogBody::Text("Choose who may read, write and run the selection.".into()),
    );
    for (key, label, bit) in ACCESS {
        spec = spec.check_field(key, label, mode & bit != 0);
    }
    spec.check_field(RECURSIVE, "Apply to everything inside folders", false)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Change", ButtonRole::Primary))
}

pub fn mode_of(r: &DialogResult) -> u32 {
    ACCESS
        .iter()
        .filter(|(key, _, _)| r.bool(key).unwrap_or(false))
        .fold(0, |mode, (_, _, bit)| mode | bit)
}

pub fn chown(owner: &str, group: &str) -> DialogSpec {
    DialogSpec::new(
        "Change owner",
        DialogBody::Text(
            "Changing the owner needs administrator rights, so you will be asked to authenticate."
                .into(),
        ),
    )
    .pick_field(
        OWNER,
        "Owner",
        Ty::Pick {
            source: Source::User,
            named: Some((String::new(), "Keep the owner".into())),
        },
        owner,
    )
    .pick_field(
        GROUP,
        "Group",
        Ty::Pick {
            source: Source::Group,
            named: Some((String::new(), "Keep the group".into())),
        },
        group,
    )
    .check_field(RECURSIVE, "Apply to everything inside folders", false)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Change", ButtonRole::Primary))
}

pub fn search(root: &str) -> DialogSpec {
    DialogSpec::new(
        "Search subfolders",
        DialogBody::Text(format!("Search {root} and every folder inside it.")),
    )
    .text_field(QUERY, "Search for", "")
    .check_field(CONTENT, "Search inside files", false)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Search", ButtonRole::Primary))
}

pub fn notice(title: &str, lines: &[String]) -> DialogSpec {
    DialogSpec::new(title, DialogBody::Text(lines.join("\n"))).button(DialogButton::new(
        OK,
        "Close",
        ButtonRole::Primary,
    ))
}

pub type Values = Rc<RefCell<Vec<Id<Label>>>>;

pub fn properties(
    title: &str,
    rows: Vec<(String, String)>,
    values: &Values,
    can_chown: bool,
) -> DialogSpec {
    let values = values.clone();
    let spec = DialogSpec::new(
        title,
        DialogBody::Custom(Box::new(move |ui, body| {
            let narrow = ui.theme().metrics.dialog_narrow;
            let grid = ui.add(
                body,
                rot_ui::Container::new(),
                Layout::grid(2).gap(Space::Sm).align(Align::Start),
            );
            for (k, v) in rows {
                ui.add(grid, Label::new(k).tone(Tone::Muted), Layout::default());
                let l = ui.add(
                    grid,
                    Label::new(v).wrap(true),
                    Layout::default().max_w(narrow),
                );
                values.borrow_mut().push(l);
            }
        })),
    );
    let spec = if can_chown {
        spec.button(DialogButton::new(
            CHOWN,
            "Change owner…",
            ButtonRole::Secondary,
        ))
    } else {
        spec
    };
    spec.button(DialogButton::new(OK, "Close", ButtonRole::Primary))
}

pub fn update_properties(ui: &mut Ui, id: DialogId, values: &Values, rows: Vec<(String, String)>) {
    let values = values.clone();
    ui.update_dialog(id, move |dui| {
        for (l, (_, v)) in values.borrow().iter().zip(rows) {
            dui.update(*l, |l| l.set_text(v));
        }
    });
}
