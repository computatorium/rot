use rot_theme::{Oklch, Rgba};

use crate::palette::Swatch;

const STEPS: usize = 10;

const HARMONIES: [(&str, &[f64]); 4] = [
    ("Complementary", &[180.0]),
    ("Analogous", &[-30.0, 30.0]),
    ("Triadic", &[120.0, 240.0]),
    ("Tetradic", &[90.0, 180.0, 270.0]),
];

fn with_hue(c: Rgba, turn: f64) -> Rgba {
    let o = c.to_oklch();
    Rgba::from_oklch(Oklch {
        h: (o.h + turn).rem_euclid(360.0),
        ..o
    })
    .with_alpha(c.a)
}

fn with_lightness(c: Rgba, l: f64) -> Rgba {
    let o = c.to_oklch();
    Rgba::from_oklch(Oklch { l, ..o }).with_alpha(c.a)
}

pub fn derived(c: Rgba) -> Vec<Swatch> {
    let mut out = Vec::new();
    for i in 1..=STEPS {
        let l = i as f64 / (STEPS + 1) as f64;
        out.push(Swatch {
            color: with_lightness(c, l),
            name: format!("Lightness {i}/{STEPS}"),
        });
    }
    for (name, turns) in HARMONIES {
        for t in turns {
            out.push(Swatch {
                color: with_hue(c, *t),
                name: format!("{name} {t:+}\u{b0}"),
            });
        }
    }
    out
}
