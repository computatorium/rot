use anyhow::{Context, Result};
use rot_core::localed::{self, unset};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Active {
    pub console: String,
    pub xkb: String,
}

impl Active {
    fn of(st: &localed::Status) -> Active {
        Active {
            console: unset(&st.keymap).to_string(),
            xkb: match (unset(&st.layout), unset(&st.variant)) {
                (l, "") => l.to_string(),
                (l, v) => format!("{l} ({v})"),
            },
        }
    }

    pub fn read() -> Active {
        localed::status()
            .map(|st| Active::of(&st))
            .unwrap_or_default()
    }

    pub fn label(&self, chosen: &str, graphical: bool) -> String {
        let typing = if graphical && !self.xkb.is_empty() {
            self.xkb.as_str()
        } else if self.console.is_empty() {
            "us"
        } else {
            self.console.as_str()
        };
        if self.console == chosen || (self.console.is_empty() && chosen == "us") {
            format!(
                "Keyboard layout while typing: {typing}. The new system asks for its passphrase at start-up with the same layout ({chosen})."
            )
        } else {
            format!(
                "Keyboard layout while typing: {typing}, but the new system uses {chosen} at start-up. Go back to Language and keyboard and choose it again, or use only characters that are on the same keys in both layouts."
            )
        }
    }
}

pub fn apply(keymap: &str, graphical: bool) -> Result<Active> {
    Cmd::tool("localectl")?
        .args(["set-keymap", "--", keymap])
        .run_checked(&CancelToken::new(), "setting the keyboard layout")?;
    let st = localed::status().map_err(anyhow::Error::msg)?;
    let active = Active::of(&st);
    let layout = unset(&st.layout);
    if !graphical || layout.is_empty() {
        return Ok(active);
    }
    let schema = rot_core::schema::find("wm")
        .context("the window manager's settings schema is not installed")?;
    let mut pair = toml::Table::new();
    pair.insert("layout".into(), toml::Value::String(layout.to_string()));
    pair.insert(
        "variant".into(),
        toml::Value::String(unset(&st.variant).to_string()),
    );
    rot_core::config::set_key(
        &rot_core::config::user_file("wm")?,
        "input.keyboard.layouts",
        toml::Value::Array(vec![toml::Value::Table(pair)]),
        schema.version(),
        &rot_core::config::parses_as_toml,
    )?;
    let _ = Cmd::tool("pkill")?
        .args(["--signal", "HUP", "--exact", "rot-wm"])
        .capture(&CancelToken::new());
    Ok(active)
}
