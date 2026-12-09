//! `@name@` template substitution.

use std::collections::BTreeMap;

use crate::tokens::{Tokens, whole};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    #[error("unknown placeholder @{name}@ on line {line}")]
    UnknownPlaceholder { name: String, line: usize },
}

/// Values that are not design tokens: toolkit theme names and free-form
/// extra variables (which also override any token variable of the same name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extra {
    pub icon_theme: String,
    pub gtk_theme: String,
    pub cursor_theme: String,
    pub cursor_size: u16,
    pub vars: BTreeMap<String, String>,
}

impl Default for Extra {
    fn default() -> Self {
        Extra {
            icon_theme: "Adwaita".into(),
            gtk_theme: "Adwaita".into(),
            cursor_theme: "Adwaita".into(),
            cursor_size: 24,
            vars: BTreeMap::new(),
        }
    }
}

impl Extra {
    /// Add every variable of both modes with a `dark`/`light` prefix
    /// (`@darkHexBackground@`, `@lightText@`) for applications that switch
    /// mode at runtime. A palette with one variant fills both from it.
    pub fn with_both_modes(
        mut self,
        palette: &crate::Palette,
        overrides: &crate::Overrides,
    ) -> Result<Extra, crate::ThemeError> {
        use crate::Mode;
        if let Some(i) = &overrides.icon_theme {
            self.icon_theme = i.clone();
        }
        for mode in [Mode::Dark, Mode::Light] {
            let m = if palette.variant(mode).is_some() {
                mode
            } else {
                mode.opposite()
            };
            let t = Tokens::resolve(palette, m, overrides)?;
            for (k, v) in t.variables(&Extra::default()) {
                self.vars
                    .insert(format!("{}{}", mode.as_str(), capitalize(&k)), v);
            }
        }
        Ok(self)
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
        .unwrap_or_default()
}

impl Tokens {
    /// All template variables: every colour role as `name` (`#rrggbb`) and
    /// `hexName` (no `#`), `ansi0`..`ansi15`, `console0`..`console15`,
    /// typography (`font`, `monoFont`, `fontSize`/`monoFontSize` in points,
    /// `fontSizePx`/`monoFontSizePx`, `ligatures`), `mode`, `palette`,
    /// `paletteName`, `theme` (`<palette>-<mode>`), `density`, `spacing*`,
    /// `motionMs`, and the [`Extra`] fields.
    pub fn variables(&self, extra: &Extra) -> BTreeMap<String, String> {
        let mut v = BTreeMap::new();
        let mut color = |name: &str, c: crate::color::Rgba| {
            v.insert(name.to_owned(), c.hex());
            v.insert(format!("hex{}", capitalize(name)), c.hex_bare());
        };
        for (name, c) in self.colors.named() {
            color(name, c);
        }
        color("accentFg", self.accent_fg);
        for (i, c) in self.colors.ansi.iter().enumerate() {
            color(&format!("ansi{i}"), *c);
        }
        for (i, c) in self.console.iter().enumerate() {
            color(&format!("console{i}"), *c);
        }

        let t = &self.typography;
        let pt = |px: f32| format!("{}", whole(px * 0.75) as i64);
        let px = |px: f32| format!("{}", whole(px) as i64);
        let s = &self.spacing;
        let mut text = |k: &str, val: String| {
            v.insert(k.to_owned(), val);
        };
        text("font", t.ui_family.clone());
        text("monoFont", t.mono_family.clone());
        text("fontSize", pt(t.ui_size_px));
        text("monoFontSize", pt(t.mono_size_px));
        text("fontSizePx", px(t.ui_size_px));
        text("monoFontSizePx", px(t.mono_size_px));
        text("ligatures", t.ligatures.to_string());
        text("mode", self.mode.to_string());
        text("palette", self.palette_id.clone());
        text("paletteName", self.palette_name.clone());
        text("theme", format!("{}-{}", self.palette_id, self.mode));
        text(
            "density",
            format!("{:?}", self.density).to_ascii_lowercase(),
        );
        text("spacingUnit", s.unit.to_string());
        text("spacingXs", s.xs.to_string());
        text("spacingSm", s.sm.to_string());
        text("spacingMd", s.md.to_string());
        text("spacingLg", s.lg.to_string());
        text("spacingXl", s.xl.to_string());
        text("spacingXxl", s.xxl.to_string());
        text("controlHeight", s.control_height.to_string());
        text("radius", s.radius.to_string());
        text("motionMs", self.motion.effective_duration_ms().to_string());
        text("iconTheme", extra.icon_theme.clone());
        text("gtkTheme", extra.gtk_theme.clone());
        text("cursorTheme", extra.cursor_theme.clone());
        text("cursorSize", extra.cursor_size.to_string());
        for (k, val) in &extra.vars {
            v.insert(k.clone(), val.clone());
        }
        v
    }
}

/// Substitute `@name@` placeholders in `template`.
///
/// Only `@[A-Za-z][A-Za-z0-9]*@` is a placeholder; every other `@` (emails,
/// `@media`, `@theme "default"`) is copied verbatim. A placeholder with no
/// value is an error naming it, so a typo in a template cannot silently
/// produce a broken config.
pub fn render(template: &str, tokens: &Tokens, extra: &Extra) -> Result<String, RenderError> {
    let vars = tokens.variables(extra);
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 64);
    let mut line = 1usize;
    let mut i = 0usize;
    let mut copied = 0usize;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'\n' => line += 1,
            b'@' => {
                // Placeholder names are ASCII, so the slice is on char boundaries.
                if let Some(len) = bytes.get(i + 1..).and_then(placeholder_len)
                    && let Some(name) = template.get(i + 1..i + 1 + len)
                {
                    let val = vars
                        .get(name)
                        .ok_or_else(|| RenderError::UnknownPlaceholder {
                            name: name.to_owned(),
                            line,
                        })?;
                    out.push_str(template.get(copied..i).unwrap_or_default());
                    out.push_str(val);
                    i += len + 2;
                    copied = i;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(template.get(copied..).unwrap_or_default());
    Ok(out)
}

/// Length of `[A-Za-z][A-Za-z0-9]*` at the start of `rest` if followed by `@`.
fn placeholder_len(rest: &[u8]) -> Option<usize> {
    if !rest.first()?.is_ascii_alphabetic() {
        return None;
    }
    let n = rest
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    (rest.get(n) == Some(&b'@')).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Palette;
    use crate::tokens::{Mode, Overrides};

    fn tokens() -> Tokens {
        let p = Palette::from_toml(include_str!("../../../themes/palettes/rot.toml")).unwrap();
        Tokens::resolve(&p, Mode::Dark, &Overrides::default()).unwrap()
    }

    #[test]
    fn substitutes_and_leaves_other_at_signs() {
        let t = tokens();
        let e = Extra::default();
        let out = render(
            "bg=@background@ hex=@hexAccent@ me@example.com @media (x) @theme \"d\" a@b",
            &t,
            &e,
        )
        .unwrap();
        assert_eq!(
            out,
            "bg=#0b0b0c hex=d8a0b4 me@example.com @media (x) @theme \"d\" a@b"
        );
    }

    #[test]
    fn unknown_placeholder_is_named_with_line() {
        let err = render("a\nb @nope@", &tokens(), &Extra::default()).unwrap_err();
        assert_eq!(
            err,
            RenderError::UnknownPlaceholder {
                name: "nope".into(),
                line: 2
            }
        );
        assert!(err.to_string().contains("@nope@"));
    }

    #[test]
    fn adjacent_and_edge_placeholders() {
        let t = tokens();
        let out = render("@mode@@palette@@", &t, &Extra::default()).unwrap();
        assert_eq!(out, "darkrot@");
        assert_eq!(render("@", &t, &Extra::default()).unwrap(), "@");
        assert_eq!(render("@@", &t, &Extra::default()).unwrap(), "@@");
        assert_eq!(render("@1a@", &t, &Extra::default()).unwrap(), "@1a@");
    }

    #[test]
    fn font_size_is_points() {
        let t = tokens();
        assert_eq!(
            render("@fontSize@/@fontSizePx@", &t, &Extra::default()).unwrap(),
            "11/14"
        );
    }

    #[test]
    fn extra_vars_override() {
        let mut e = Extra::default();
        e.vars.insert("iconTheme".into(), "Papirus".into());
        e.vars.insert("custom".into(), "x".into());
        assert_eq!(
            render("@iconTheme@@custom@", &tokens(), &e).unwrap(),
            "Papirusx"
        );
    }
}
