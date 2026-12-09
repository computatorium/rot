use rot_theme::{CssFormat, Rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Hex,
    Rgb,
    Hsl,
    Hsv,
    Oklch,
    Lab,
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub uppercase: bool,
    pub alpha: bool,
}

impl Format {
    pub const ALL: [Format; 6] = [
        Format::Hex,
        Format::Rgb,
        Format::Hsl,
        Format::Hsv,
        Format::Oklch,
        Format::Lab,
    ];

    pub fn parse(s: &str) -> Format {
        Format::ALL
            .into_iter()
            .find(|f| f.key() == s)
            .unwrap_or(Format::Hex)
    }

    pub fn key(self) -> &'static str {
        match self {
            Format::Hex => "hex",
            Format::Rgb => "rgb",
            Format::Hsl => "hsl",
            Format::Hsv => "hsv",
            Format::Oklch => "oklch",
            Format::Lab => "lab",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Hex => "Hex",
            Format::Rgb => "RGB",
            Format::Hsl => "HSL",
            Format::Hsv => "HSV",
            Format::Oklch => "OKLCH",
            Format::Lab => "Lab",
        }
    }

    fn css(self) -> CssFormat {
        match self {
            Format::Hex => CssFormat::Hex,
            Format::Rgb => CssFormat::Rgb,
            Format::Hsl => CssFormat::Hsl,
            Format::Hsv => CssFormat::Hsv,
            Format::Oklch => CssFormat::Oklch,
            Format::Lab => CssFormat::Lab,
        }
    }
}

pub fn render(c: Rgba, f: Format, style: Style) -> String {
    let c = if style.alpha { c } else { c.with_alpha(255) };
    let s = c.to_css(f.css());
    if f == Format::Hex && style.uppercase {
        s.to_uppercase()
    } else {
        s
    }
}

pub fn cmyk(c: Rgba) -> String {
    let (r, g, b) = (
        f64::from(c.r) / 255.0,
        f64::from(c.g) / 255.0,
        f64::from(c.b) / 255.0,
    );
    let k = 1.0 - r.max(g).max(b);
    let part = |v: f64| {
        if k >= 1.0 {
            0.0
        } else {
            (1.0 - v - k) / (1.0 - k) * 100.0
        }
    };
    format!(
        "cmyk({:.0}% {:.0}% {:.0}% {:.0}%)",
        part(r),
        part(g),
        part(b),
        k * 100.0
    )
}

pub fn nearest_name(c: Rgba) -> String {
    let (name, near) = c.nearest_css_name();
    let (a, b) = (c.to_oklab(), near.to_oklab());
    let delta = ((a.l - b.l).powi(2) + (a.a - b.a).powi(2) + (a.b - b.b).powi(2)).sqrt();
    format!("{name} ({}, \u{394}E {:.3})", near.hex(), delta)
}
