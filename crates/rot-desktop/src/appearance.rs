use anyhow::Result;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_theme::{Extra, Mode, NamedAccent, Tokens};

const SCHEMA: &str = "org.gnome.desktop.interface";

pub fn apply(tokens: &Tokens, extra: &Extra) -> Result<()> {
    let scheme = match tokens.mode {
        Mode::Dark => "prefer-dark",
        Mode::Light => "prefer-light",
    };
    let settings = [
        ("color-scheme", scheme.to_string()),
        ("gtk-theme", extra.gtk_theme.clone()),
        ("icon-theme", extra.icon_theme.clone()),
        ("cursor-theme", extra.cursor_theme.clone()),
        ("cursor-size", extra.cursor_size.to_string()),
        (
            "accent-color",
            NamedAccent::nearest_name(tokens.colors.accent).into(),
        ),
    ];
    let cancel = CancelToken::new();
    for (key, value) in settings {
        Cmd::tool("gsettings")?
            .args(["set", SCHEMA, key, &value])
            .run_checked(&cancel, &format!("gsettings set {key}"))?;
    }
    Ok(())
}
