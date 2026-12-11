use super::{App, Overlay, PickKind, Picker};
use crate::install::hardware::SCALES;
use crate::install::input::TextInput;
use crate::install::lists::Entry;
use crate::install::palettes::{self, PALETTE_ACCENT};
use crate::install::settings;
use crate::install::ui::theme::Tone;

impl App {
    pub(super) fn open_picker(&mut self, kind: PickKind) {
        let l = &self.choices.locale;
        let (title, entries, current, free, note): (&str, Vec<Entry>, String, bool, String) =
            match kind {
                PickKind::Locale => (
                    "Language and formats",
                    self.lists.locales.clone(),
                    l.locale.clone(),
                    true,
                    if self.lists.locales_complete {
                        String::new()
                    } else {
                        "The full list is not available here; you can type any locale name such as nl_NL.UTF-8.".into()
                    },
                ),
                PickKind::Keymap => (
                    "Console keyboard",
                    self.lists.keymaps.clone(),
                    l.console_keymap.clone(),
                    true,
                    String::new(),
                ),
                PickKind::XkbLayout => (
                    "Keyboard layout",
                    self.lists.xkb_layouts.clone(),
                    l.xkb_layout.clone(),
                    true,
                    String::new(),
                ),
                PickKind::XkbVariant => (
                    "Layout variant",
                    self.lists.variants_for(&l.xkb_layout),
                    l.xkb_variant.clone(),
                    true,
                    String::new(),
                ),
                PickKind::Timezone => (
                    "Time zone",
                    self.lists.timezones.clone(),
                    l.timezone.clone(),
                    false,
                    String::new(),
                ),
                PickKind::Machine => {
                    let platform = self.probe.platform.map(|p| p.id()).unwrap_or("");
                    let mut v = vec![Entry::new(
                        String::new(),
                        "No machine profile: standard drivers only",
                    )];
                    v.extend(
                        self.catalog
                            .machines
                            .iter()
                            .filter(|m| m.platform == platform)
                            .map(|m| Entry::new(m.id.clone(), m.name.clone())),
                    );
                    let cur = self
                        .choices
                        .hardware
                        .machine
                        .clone()
                        .unwrap_or_else(|| self.rec.machine.value.clone())
                        .unwrap_or_default();
                    ("Machine profile", v, cur, false, String::new())
                }
                PickKind::Scale => {
                    let mut v = vec![
                        Entry::new(
                            "auto",
                            match &self.rec.display.value {
                                Some((_, s)) => format!("Recommended ({s})"),
                                None => "Recommended (not set)".into(),
                            },
                        ),
                        Entry::new("none", "Do not set a scale"),
                    ];
                    v.extend(
                        SCALES.iter().map(|s| {
                            Entry::new(format!("{s}"), format!("{}%", (s * 100.0).round()))
                        }),
                    );
                    let cur = match self.choices.hardware.display_scale {
                        None => "auto".to_string(),
                        Some(None) => "none".to_string(),
                        Some(Some(s)) => format!("{s}"),
                    };
                    ("Built-in display scale", v, cur, false, String::new())
                }
                PickKind::Palette => {
                    let Some(pals) = &self.palettes else {
                        return;
                    };
                    let mode = self.choices.selection.effective_mode();
                    let v = pals
                        .palettes
                        .iter()
                        .map(|p| {
                            let mut e =
                                Entry::new(p.id.clone(), format!("{}  ({})", p.name, p.kind()));
                            e.swatch = p.variant(mode).colors.to_vec();
                            e
                        })
                        .collect();
                    let cur = self
                        .choices
                        .selection
                        .palette
                        .clone()
                        .unwrap_or_else(|| pals.default_palette.clone());
                    (
                        "Palette",
                        v,
                        cur,
                        false,
                        format!(
                            "{} palettes. Type to filter by name, family or dark/light.",
                            pals.palettes.len()
                        ),
                    )
                }
                PickKind::Accent => {
                    let Some(pals) = &self.palettes else {
                        return;
                    };
                    let variant = self.current_variant();
                    let mut v = Vec::new();
                    if let Some(var) = variant {
                        let mut e = Entry::new(PALETTE_ACCENT, "The palette's own accent");
                        e.swatch = vec![var.accent];
                        v.push(e);
                    }
                    v.extend(pals.accents.iter().map(|a| {
                        let mut e = Entry::new(a.id.clone(), a.name.clone());
                        e.swatch = vec![a.color];
                        e
                    }));
                    let cur = self
                        .choices
                        .selection
                        .accent
                        .clone()
                        .unwrap_or_else(|| pals.default_accent.clone());
                    (
                        "Accent colour",
                        v,
                        cur,
                        true,
                        "Or type any colour as #rrggbb.".into(),
                    )
                }
            };
        let sel = entries.iter().position(|e| e.value == current).unwrap_or(0);
        self.overlay = Some(Overlay::Picker(Picker {
            kind,
            title: title.into(),
            entries,
            filter: TextInput::default(),
            sel,
            scroll: sel.saturating_sub(3),
            free,
            note,
        }));
    }

    pub(super) fn apply_pick(&mut self, kind: PickKind, value: String) -> Result<(), String> {
        let l = &mut self.choices.locale;
        match kind {
            PickKind::Locale => {
                if !settings::valid_locale_name(&value) || !self.lists.locale_known(&value) {
                    return Err(format!("\"{value}\" is not a locale this system knows."));
                }
                l.locale = value;
            }
            PickKind::Keymap => {
                if !settings::valid_keymap_name(&value) {
                    return Err(format!("\"{value}\" is not a valid keymap name."));
                }
                l.console_keymap = value;
                l.console_keymap_explicit = true;
            }
            PickKind::XkbLayout => {
                if value.is_empty()
                    || !settings::valid_xkb_name(&value)
                    || !self.lists.xkb_known(&value)
                {
                    return Err(format!("\"{value}\" is not a known keyboard layout."));
                }
                if l.xkb_layout != value {
                    l.xkb_variant.clear();
                }
                if !l.console_keymap_explicit && self.lists.keymap_known(&value) {
                    l.console_keymap = value.clone();
                }
                l.xkb_layout = value;
            }
            PickKind::XkbVariant => {
                if !settings::valid_xkb_name(&value) {
                    return Err(format!("\"{value}\" is not a valid variant name."));
                }
                l.xkb_variant = value;
            }
            PickKind::Timezone => {
                if !self.lists.timezone_known(&value) {
                    return Err(format!("\"{value}\" is not a known time zone."));
                }
                l.timezone = value;
            }
            PickKind::Machine => {
                let m = if value.is_empty() { None } else { Some(value) };
                self.choices.hardware.machine = (m != self.rec.machine.value).then_some(m);
            }
            PickKind::Palette => {
                let pals = self.palettes.as_ref().ok_or("No palettes are available.")?;
                let p = pals
                    .palette(&value)
                    .ok_or_else(|| format!("\"{value}\" is not a known palette."))?;
                let sel = &mut self.choices.selection;
                if let Some(m) = p.only_mode()
                    && sel.effective_mode() != m
                {
                    sel.mode = Some(m);
                    self.status = Some((
                        format!(
                            "{} is a {} palette; the mode is now {}.",
                            p.name,
                            m.id(),
                            m.id()
                        ),
                        Tone::Dim,
                    ));
                }
                sel.palette = (value != pals.default_palette).then_some(value);
            }
            PickKind::Accent => {
                let pals = self.palettes.as_ref().ok_or("No palettes are available.")?;
                let value = value.trim().to_lowercase();
                if value != PALETTE_ACCENT
                    && pals.accent(&value).is_none()
                    && palettes::parse_hex(&value).is_none()
                {
                    return Err(format!(
                        "\"{value}\" is not an accent name or a #rrggbb colour."
                    ));
                }
                self.choices.selection.accent = (value != pals.default_accent).then_some(value);
            }
            PickKind::Scale => {
                self.choices.hardware.display_scale = match value.as_str() {
                    "auto" => None,
                    "none" => Some(None),
                    v => Some(Some(
                        v.parse::<f64>()
                            .map_err(|_| format!("\"{v}\" is not a scale"))?,
                    )),
                };
            }
        }
        Ok(())
    }
}
