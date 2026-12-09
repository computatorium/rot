use std::path::Path;

use rot_theme::Rgba;

#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    pub color: Rgba,
    pub name: String,
}

impl Swatch {
    pub fn new(color: Rgba) -> Swatch {
        Swatch {
            color,
            name: String::new(),
        }
    }

    pub fn label(&self) -> String {
        if self.name.is_empty() {
            self.color.hex()
        } else {
            self.name.clone()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    pub name: String,
    pub swatches: Vec<Swatch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gpl,
    Css,
    Json,
    List,
}

impl Kind {
    pub fn of(path: &Path) -> Kind {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("gpl") => Kind::Gpl,
            Some("css") => Kind::Css,
            Some("json") => Kind::Json,
            _ => Kind::List,
        }
    }
}

pub fn parse(kind: Kind, name: &str, text: &str) -> Result<Palette, String> {
    match kind {
        Kind::Gpl => parse_gpl(text),
        _ => parse_list(name, text),
    }
}

pub fn write(kind: Kind, p: &Palette) -> String {
    match kind {
        Kind::Gpl => write_gpl(p),
        Kind::Css => write_css(p),
        Kind::Json => write_json(p),
        Kind::List => write_list(p),
    }
}

pub fn parse_gpl(text: &str) -> Result<Palette, String> {
    let mut lines = text.lines().enumerate();
    match lines.next() {
        Some((_, first)) if first.trim() == "GIMP Palette" => {}
        _ => return Err("line 1: not a GIMP palette".into()),
    }
    let mut p = Palette::default();
    for (i, raw) in lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix("Name:") {
            p.name = name.trim().to_owned();
            continue;
        }
        if line.starts_with("Columns:") {
            continue;
        }
        let mut words = line.split_whitespace();
        let mut channel = || words.next().and_then(|w| w.parse::<u8>().ok());
        let (Some(r), Some(g), Some(b)) = (channel(), channel(), channel()) else {
            return Err(format!("line {}: expected three colour values", i + 1));
        };
        let name = words.collect::<Vec<_>>().join(" ");
        p.swatches.push(Swatch {
            color: Rgba::rgb(r, g, b),
            name,
        });
    }
    Ok(p)
}

pub fn write_gpl(p: &Palette) -> String {
    let mut out = format!("GIMP Palette\nName: {}\nColumns: 0\n#\n", p.name);
    for s in &p.swatches {
        out.push_str(&format!(
            "{:>3} {:>3} {:>3}\t{}\n",
            s.color.r,
            s.color.g,
            s.color.b,
            if s.name.is_empty() {
                s.color.hex()
            } else {
                s.name.clone()
            }
        ));
    }
    out
}

pub fn parse_list(name: &str, text: &str) -> Result<Palette, String> {
    let mut p = Palette {
        name: name.to_owned(),
        swatches: Vec::new(),
    };
    for (i, raw) in text.lines().enumerate() {
        let mut line = raw.trim();
        if let Some((_, value)) = line.split_once(':') {
            line = value;
        }
        let line = line
            .trim_matches(|c: char| matches!(c, '[' | ']' | '"' | ',' | ';') || c.is_whitespace());
        if line.is_empty() || line.starts_with("//") || line.contains(['{', '}']) {
            continue;
        }
        match Rgba::parse_css(line) {
            Ok(color) => p.swatches.push(Swatch::new(color)),
            Err(_) => return Err(format!("line {}: {line:?} is not a colour", i + 1)),
        }
    }
    Ok(p)
}

pub fn write_list(p: &Palette) -> String {
    p.swatches
        .iter()
        .map(|s| format!("{}\n", s.color.hex()))
        .collect()
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

pub fn write_css(p: &Palette) -> String {
    let mut out = String::from(":root {\n");
    for (i, s) in p.swatches.iter().enumerate() {
        let name = slug(&s.name);
        let name = if name.is_empty() {
            format!("color-{}", i + 1)
        } else {
            name
        };
        out.push_str(&format!("  --{name}: {};\n", s.color.hex()));
    }
    out.push_str("}\n");
    out
}

pub fn write_json(p: &Palette) -> String {
    let mut out = String::from("[\n");
    for (i, s) in p.swatches.iter().enumerate() {
        let comma = if i + 1 < p.swatches.len() { "," } else { "" };
        out.push_str(&format!("  \"{}\"{comma}\n", s.color.hex()));
    }
    out.push_str("]\n");
    out
}
