use anyhow::Result;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_theme::{Extra, Mode, Rgba, Tokens};

const SCHEMA: &str = "org.gnome.desktop.interface";

const ACCENTS: [(&str, Rgba); 9] = [
    ("blue", Rgba::rgb(0x35, 0x84, 0xe4)),
    ("teal", Rgba::rgb(0x21, 0x90, 0xa4)),
    ("green", Rgba::rgb(0x3a, 0x94, 0x4a)),
    ("yellow", Rgba::rgb(0xc8, 0x88, 0x00)),
    ("orange", Rgba::rgb(0xed, 0x5b, 0x00)),
    ("red", Rgba::rgb(0xe6, 0x2d, 0x42)),
    ("pink", Rgba::rgb(0xd5, 0x61, 0x99)),
    ("purple", Rgba::rgb(0x91, 0x41, 0xac)),
    ("slate", Rgba::rgb(0x6f, 0x83, 0x96)),
];

fn distance(a: Rgba, b: Rgba) -> i32 {
    let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
    d(a.r, b.r) + d(a.g, b.g) + d(a.b, b.b)
}

fn accent_name(accent: Rgba) -> &'static str {
    ACCENTS
        .iter()
        .min_by_key(|(_, c)| distance(accent, *c))
        .map_or("blue", |(name, _)| name)
}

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
        ("accent-color", accent_name(tokens.colors.accent).into()),
    ];
    let cancel = CancelToken::new();
    for (key, value) in settings {
        Cmd::tool("gsettings")?
            .args(["set", SCHEMA, key, &value])
            .run_checked(&cancel, &format!("gsettings set {key}"))?;
    }
    Ok(())
}
