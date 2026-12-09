//! Tests against the shipped data in `themes/`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::fs;
use std::path::{Path, PathBuf};

use rot_theme::{
    AccentSetting, Density, Extra, Mode, Overrides, Palette, Rgba, Schemes, Tokens, render,
};

fn themes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

fn palette(id: &str) -> Palette {
    Palette::load(&themes_dir().join("palettes").join(format!("{id}.toml"))).unwrap()
}

fn schemes() -> Schemes {
    Schemes::load(&themes_dir().join("schemes.json")).unwrap()
}

fn resolve(id: &str, mode: Mode) -> Tokens {
    Tokens::resolve(&palette(id), mode, &Overrides::default()).unwrap()
}

#[test]
fn rot_palettes_load_with_both_variants() {
    let all = Palette::load_dir(&themes_dir().join("palettes")).unwrap();
    let ids: Vec<_> = all.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["rot", "rot-contrast"]);
    for p in &all {
        assert!(p.variants.dark.is_some() && p.variants.light.is_some());
        assert!(p.console.is_some());
    }
}

#[test]
fn palette_toml_round_trips() {
    let p = palette("rot");
    assert_eq!(Palette::from_toml(&p.to_toml().unwrap()).unwrap(), p);
}

#[test]
fn rot_palette_contrast() {
    for (id, text_min, muted_min, ind_min) in
        [("rot", 4.5, 4.5, 3.0), ("rot-contrast", 7.0, 7.0, 4.5)]
    {
        for mode in [Mode::Dark, Mode::Light] {
            let t = resolve(id, mode);
            let c = &t.colors;
            let bg = &c.background;
            let ctx = format!("{id}/{mode}");
            let ratio = |a: &Rgba, b: &Rgba| a.contrast(b);
            println!(
                "{ctx}: text {:.2} muted {:.2} unfocused {:.2} focused {:.2} accent_fg {:.2} \
                 selection {:.2} urgent {:.2} warning {:.2} success {:.2} info {:.2}",
                ratio(&c.text, bg),
                ratio(&c.muted, bg),
                ratio(&c.unfocused, bg),
                ratio(&c.focused, bg),
                ratio(&t.accent_fg, bg),
                ratio(&c.selection_text, &c.selection),
                ratio(&c.urgent_text, &c.urgent),
                ratio(&c.warning_text, &c.warning),
                ratio(&c.success_text, &c.success),
                ratio(&c.info_text, &c.info),
            );
            assert!(ratio(&c.text, bg) >= text_min, "{ctx} text");
            assert!(ratio(&c.text, &c.surface) >= text_min, "{ctx} text/surface");
            assert!(ratio(&c.muted, bg) >= muted_min, "{ctx} muted");
            assert!(ratio(&c.muted, &c.surface) >= 4.5, "{ctx} muted/surface");
            assert!(ratio(&c.unfocused, bg) >= ind_min, "{ctx} unfocused");
            assert!(ratio(&c.focused, bg) >= 3.0, "{ctx} focused");
            assert!(
                ratio(&c.focused, &c.surface) >= 3.0,
                "{ctx} focused/surface"
            );
            assert!(ratio(&t.accent_fg, bg) >= 4.5, "{ctx} accent_fg");
            assert!(ratio(&c.accent_text, &c.accent) >= 4.5, "{ctx} accent_text");
            // Selection is a monochrome inversion.
            assert_eq!(c.selection, c.text, "{ctx}");
            assert_eq!(c.selection_text, c.background, "{ctx}");
            assert!(
                ratio(&c.selection_text, &c.selection) >= 4.5,
                "{ctx} selection"
            );
            for (name, fg, state) in [
                ("urgent", &c.urgent_text, &c.urgent),
                ("warning", &c.warning_text, &c.warning),
                ("success", &c.success_text, &c.success),
                ("info", &c.info_text, &c.info),
            ] {
                assert!(ratio(fg, state) >= 4.5, "{ctx} {name} text");
                assert!(ratio(state, bg) >= 3.0, "{ctx} {name} vs background");
            }
            // State colours also serve as text (`Tone::Urgent` ...), on the
            // background and on the surface.
            for (name, state) in [
                ("urgent", &c.urgent),
                ("warning", &c.warning),
                ("success", &c.success),
                ("info", &c.info),
            ] {
                assert!(ratio(state, bg) >= text_min, "{ctx} {name} text/background");
                assert!(
                    ratio(state, &c.surface) >= text_min,
                    "{ctx} {name} text/surface"
                );
            }
            // The four states are distinct.
            let states = [c.urgent, c.warning, c.success, c.info];
            for (i, a) in states.iter().enumerate() {
                for b in &states[i + 1..] {
                    assert_ne!(a, b, "{ctx}");
                }
            }
            // Bevels read as raised/sunken against the surface.
            assert!(
                c.bevel_light.luminance() > c.bevel_dark.luminance(),
                "{ctx}"
            );
        }
    }
}

#[test]
fn rot_identity() {
    let dark = resolve("rot", Mode::Dark);
    assert_eq!(dark.colors.background.hex(), "#0b0b0c");
    assert_eq!(dark.colors.accent.hex(), "#d8a0b4");
    assert_eq!(dark.colors.focused, dark.colors.accent);
    let light = resolve("rot", Mode::Light);
    assert_eq!(light.colors.accent.hex(), "#a8506e");
    assert_eq!(dark.typography.ui_family, "Inter");
    assert_eq!(dark.typography.ui_size_px, 14.0);
    assert_eq!(dark.typography.mono_family, "IBM Plex Mono");
    assert!(!dark.typography.ligatures);
    assert_eq!(dark.motion.duration_ms, 90);
    assert_eq!(dark.density, Density::Normal);
    // Dark surfaces step up: sunken < background < surface < raised.
    let l = |c: &Rgba| c.luminance();
    assert!(l(&dark.colors.sunken) < l(&dark.colors.background));
    assert!(l(&dark.colors.background) < l(&dark.colors.surface));
    assert!(l(&dark.colors.surface) < l(&dark.colors.raised));
}

#[test]
fn all_schemes_derive_with_minimum_contrast() {
    let schemes = schemes();
    assert_eq!(schemes.len(), 386);
    assert!(schemes.get("0x96f").is_some());
    assert!(schemes.get("base16/0x96f").is_some());
    assert!(schemes.get("no-such-scheme").is_none());
    for s in schemes.list() {
        let p = Palette::from_base16(s).unwrap();
        let ctx = format!("{}/{}", s.kind.as_str(), s.id);
        // Auto resolution picks the scheme's only variant either way.
        for prefers_dark in [true, false] {
            let t = Tokens::resolve_auto(&p, prefers_dark, &Overrides::default()).unwrap();
            assert_eq!(t.mode, s.mode, "{ctx}");
            let c = &t.colors;
            let bg = &c.background;
            let r = |a: &Rgba, b: &Rgba| a.contrast(b);
            assert!(r(&c.text, bg) >= 4.5, "{ctx} text {}", r(&c.text, bg));
            assert!(r(&c.text, &c.surface) >= 4.5, "{ctx} text/surface");
            assert!(r(&c.muted, bg) >= 4.5, "{ctx} muted");
            assert!(r(&c.muted, &c.surface) >= 4.5, "{ctx} muted/surface");
            assert!(r(&c.unfocused, bg) >= 3.0, "{ctx} unfocused");
            assert!(r(&c.focused, bg) >= 3.0, "{ctx} focused");
            assert!(r(&t.accent_fg, bg) >= 4.5, "{ctx} accent_fg");
            assert!(r(&c.selection_text, &c.selection) >= 4.5, "{ctx} selection");
            assert!(r(&c.accent_text, &c.accent) >= 4.5, "{ctx} accent_text");
            for (n, fg, st) in [
                ("urgent", &c.urgent_text, &c.urgent),
                ("warning", &c.warning_text, &c.warning),
                ("success", &c.success_text, &c.success),
                ("info", &c.info_text, &c.info),
            ] {
                assert!(r(fg, st) >= 4.5, "{ctx} {n}");
            }
        }
        // Deterministic.
        assert_eq!(p, Palette::from_base16(s).unwrap(), "{ctx}");
    }
}

#[test]
fn base16_derivation_examples() {
    let schemes = schemes();
    let s = schemes.get("base16/0x96f").unwrap();
    let p = Palette::from_base16(s).unwrap();
    let r = p.variants.dark.as_ref().unwrap();
    assert_eq!(r.background.hex(), "#262427");
    assert_eq!(r.surface.hex(), "#3b393c");
    assert_eq!(r.urgent.hex(), "#ff7272");
    assert_eq!(r.ansi[1].hex(), "#ff7272");
    // Base16 schemes repeat the normal hues as bright colours.
    assert_eq!(r.ansi[9], r.urgent);
    // Base24 uses its bright slots.
    let b24 = schemes
        .list()
        .iter()
        .find(|s| s.has_base24())
        .expect("a base24 scheme");
    let p = Palette::from_base16(b24).unwrap();
    let r = p.variant(b24.mode).unwrap();
    assert_eq!(r.ansi[9], b24.color("base12").unwrap());
    assert_eq!(r.ansi[14], b24.color("base15").unwrap());
}

#[test]
fn override_precedence() {
    let p = palette("rot");
    let base = Tokens::resolve(&p, Mode::Dark, &Overrides::default()).unwrap();

    // Palette accent is the default; "palette" is the same as unset.
    let ov = Overrides {
        accent: Some(AccentSetting::Palette),
        ..Overrides::default()
    };
    assert_eq!(Tokens::resolve(&p, Mode::Dark, &ov).unwrap(), base);

    // An explicit accent beats the palette for accent and focused only.
    let ov: Overrides = toml::from_str(
        r##"
        accent = "#3366cc"
        font = "Cantarell"
        size = 16
        density = "comfortable"
        motion = false
        "##,
    )
    .unwrap();
    let t = Tokens::resolve(&p, Mode::Dark, &ov).unwrap();
    assert_eq!(t.colors.accent.hex(), "#3366cc");
    assert_eq!(t.colors.focused.hex(), "#3366cc");
    assert!(t.colors.accent_text.contrast(&t.colors.accent) >= 4.5);
    assert_eq!(t.colors.background, base.colors.background);
    assert_eq!(t.colors.text, base.colors.text);
    assert_eq!(t.typography.ui_family, "Cantarell");
    assert_eq!(t.typography.ui_size_px, 16.0);
    assert_eq!(t.typography.mono_size_px, 15.0);
    assert_eq!(t.typography.mono_family, "IBM Plex Mono");
    assert_eq!(t.density, Density::Comfortable);
    assert!(t.spacing.control_height > base.spacing.control_height);
    assert!(!t.motion.enabled);
    assert_eq!(t.motion.effective_duration_ms(), 0);
    assert!(!t.motion.animates());

    // Motion is configurable and bounded.
    let ov: Overrides =
        toml::from_str("motion_ms = 40\neasing = \"linear\"\nsweep_ms = 3000").unwrap();
    let m = Tokens::resolve(&p, Mode::Dark, &ov).unwrap().motion;
    assert_eq!((m.duration_ms, m.sweep_ms), (40, 3000));
    assert_eq!(m.easing, rot_theme::Easing::Linear);
    assert!(m.animates());
    for bad in ["motion_ms = 0", "motion_ms = 501", "sweep_ms = 10"] {
        let ov: Overrides = toml::from_str(bad).unwrap();
        assert!(Tokens::resolve(&p, Mode::Dark, &ov).is_err(), "{bad}");
    }
    for e in [
        rot_theme::Easing::Linear,
        rot_theme::Easing::EaseOut,
        rot_theme::Easing::EaseInOut,
    ] {
        assert_eq!((e.apply(0.0), e.apply(1.0)), (0.0, 1.0));
        assert!(e.apply(0.5) > 0.0 && e.apply(0.5) <= 0.75);
        assert_eq!(e.apply(f32::NAN), 0.0);
    }

    // Bad input is an error, not silently ignored.
    assert!(toml::from_str::<Overrides>("accent = \"red\"").is_err());
    assert!(toml::from_str::<Overrides>("colour = \"x\"").is_err());
    let ov: Overrides = toml::from_str("icon_theme = \"Papirus\"").unwrap();
    assert_eq!(ov.icon_theme.as_deref(), Some("Papirus"));
    assert_eq!(
        Extra::default()
            .with_both_modes(&p, &ov)
            .unwrap()
            .icon_theme,
        "Papirus"
    );
    for bad in ["\"../x\"", "\"a/b\"", "\"\"", "\"..\""] {
        assert!(toml::from_str::<Overrides>(&format!("icon_theme = {bad}")).is_err());
    }
    let ov = Overrides {
        size: Some(2.0),
        ..Overrides::default()
    };
    assert!(Tokens::resolve(&p, Mode::Dark, &ov).is_err());
}

#[test]
fn auto_mode_follows_preference() {
    let p = palette("rot");
    let ov: Overrides = toml::from_str("mode = \"auto\"").unwrap();
    assert_eq!(
        Tokens::resolve_auto(&p, true, &ov).unwrap().mode,
        Mode::Dark
    );
    assert_eq!(
        Tokens::resolve_auto(&p, false, &ov).unwrap().mode,
        Mode::Light
    );
    let ov: Overrides = toml::from_str("mode = \"light\"").unwrap();
    assert_eq!(
        Tokens::resolve_auto(&p, true, &ov).unwrap().mode,
        Mode::Light
    );
    let ov: Overrides = toml::from_str("mode = \"dark\"").unwrap();
    assert_eq!(
        Tokens::resolve_auto(&p, false, &ov).unwrap().mode,
        Mode::Dark
    );
    assert_eq!(
        Tokens::resolve_auto(&p, false, &Overrides::default())
            .unwrap()
            .mode,
        Mode::Light
    );
}

#[test]
fn missing_variant_is_an_error() {
    let schemes = schemes();
    let s = schemes
        .list()
        .iter()
        .find(|s| s.mode == Mode::Dark)
        .unwrap();
    let p = Palette::from_base16(s).unwrap();
    assert!(Tokens::resolve(&p, Mode::Light, &Overrides::default()).is_err());
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn every_template_renders_with_every_palette() {
    let mut files = Vec::new();
    walk(&themes_dir().join("templates"), &mut files);
    files.sort();
    let templates: Vec<_> = files
        .iter()
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.ends_with(".in")
        })
        .collect();
    assert!(templates.len() >= 20, "found {}", templates.len());

    let mut palettes = vec![palette("rot"), palette("rot-contrast")];
    let schemes = schemes();
    palettes.push(Palette::from_base16(schemes.list().first().unwrap()).unwrap());
    for p in &palettes {
        let extra = Extra::default()
            .with_both_modes(p, &Overrides::default())
            .unwrap();
        for mode in [Mode::Dark, Mode::Light] {
            let Ok(tokens) = Tokens::resolve(p, mode, &Overrides::default()) else {
                continue;
            };
            for path in &templates {
                let text = rot_sys::fsutil::read_capped(path, 1 << 20).unwrap();
                let out = render(&text, &tokens, &extra)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert!(!out.is_empty());
            }
        }
    }
}

#[test]
fn templates_no_longer_mention_nixos() {
    let mut files = Vec::new();
    walk(&themes_dir().join("templates"), &mut files);
    for path in files {
        let text = rot_sys::fsutil::read_capped(&path, 1 << 20).unwrap();
        for needle in ["nixos", ".nix", "nixpkgs"] {
            assert!(
                !text.to_lowercase().contains(needle),
                "{} mentions {needle}",
                path.display()
            );
        }
    }
}
