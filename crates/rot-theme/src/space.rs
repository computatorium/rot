//! Colour spaces and CSS colour syntax for [`Rgba`]: HSV, HSL, Oklab,
//! Oklch and CIE L*a*b* (D65), CSS parsing (hex 3/4/6/8, `rgb[a]()`,
//! `hsl[a]()`, `hsv()`, `oklab()`, `oklch()`, `lab()`, names) and CSS
//! formatting. One implementation for the toolkit's pickers, the Color
//! application and the theme's own contrast maths (the sRGB transfer
//! functions live here and `color.rs` uses them).
//!
//! Conversions go through linear sRGB in `f64` and round to 8 bits at the
//! end; colours outside the sRGB gamut are clamped per channel. Hue angles
//! are degrees in `0..360`; saturation, value, lightness and chroma-free
//! components are `0..1` unless noted.

use crate::color::{ColorError, Rgba};

/// sRGB transfer function, encoded `0..1` to linear light.
pub(crate) fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Inverse of [`srgb_to_linear`].
pub(crate) fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn quant(v: f64) -> u8 {
    if v.is_finite() {
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    } else {
        0
    }
}

fn unit(v: u8) -> f64 {
    f64::from(v) / 255.0
}

/// Hue, saturation, value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    /// Degrees, `0..360`.
    pub h: f64,
    pub s: f64,
    pub v: f64,
}

/// Hue, saturation, lightness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsl {
    pub h: f64,
    pub s: f64,
    pub l: f64,
}

/// Oklab (Ottosson): `l` 0..1, `a`/`b` about ±0.4.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

/// Oklch: Oklab in polar form. `h` in degrees, `c` about 0..0.4.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

/// CIE L*a*b* relative to the D65 white point: `l` 0..100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

/// Output syntax of [`Rgba::to_css`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CssFormat {
    /// `#rrggbb` / `#rrggbbaa`.
    Hex,
    /// `rgb(216 160 180)`.
    Rgb,
    /// `hsl(340 35% 74%)`.
    Hsl,
    /// `hsv(340 24% 85%)` (not CSS; read back by [`Rgba::parse_css`]).
    Hsv,
    /// `oklch(77.5% 0.0701 4.1)`.
    Oklch,
    /// `oklab(77.5% 0.07 0.005)`.
    Oklab,
    /// `lab(70.1 17.3 -2.3)` (D65 white point).
    Lab,
}

fn hue_of(r: f64, g: f64, b: f64, max: f64, d: f64) -> f64 {
    if d == 0.0 {
        return 0.0;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0).rem_euclid(360.0)
}

/// Channels (0..1) from hue and the chroma/offset pair of HSV/HSL.
fn from_hue(h: f64, c: f64, m: f64) -> Rgba {
    let h = if h.is_finite() {
        h.rem_euclid(360.0)
    } else {
        0.0
    } / 60.0;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Rgba::rgb(quant(r + m), quant(g + m), quant(b + m))
}

const D65: (f64, f64, f64) = (0.950_47, 1.0, 1.088_83);
const LAB_EPS: f64 = 216.0 / 24_389.0;
const LAB_KAPPA: f64 = 24_389.0 / 27.0;

impl Rgba {
    fn linear(&self) -> (f64, f64, f64) {
        (
            srgb_to_linear(unit(self.r)),
            srgb_to_linear(unit(self.g)),
            srgb_to_linear(unit(self.b)),
        )
    }

    fn from_linear(r: f64, g: f64, b: f64) -> Rgba {
        Rgba::rgb(
            quant(linear_to_srgb(r.clamp(0.0, 1.0))),
            quant(linear_to_srgb(g.clamp(0.0, 1.0))),
            quant(linear_to_srgb(b.clamp(0.0, 1.0))),
        )
    }

    /// The same colour with another alpha.
    pub const fn with_alpha(self, a: u8) -> Rgba {
        Rgba { a, ..self }
    }

    pub fn to_hsv(&self) -> Hsv {
        let (r, g, b) = (unit(self.r), unit(self.g), unit(self.b));
        let max = r.max(g).max(b);
        let d = max - r.min(g).min(b);
        Hsv {
            h: hue_of(r, g, b, max, d),
            s: if max == 0.0 { 0.0 } else { d / max },
            v: max,
        }
    }

    /// Opaque colour from HSV (inputs are clamped).
    pub fn from_hsv(c: Hsv) -> Rgba {
        let (s, v) = (c.s.clamp(0.0, 1.0), c.v.clamp(0.0, 1.0));
        from_hue(c.h, v * s, v - v * s)
    }

    pub fn to_hsl(&self) -> Hsl {
        let (r, g, b) = (unit(self.r), unit(self.g), unit(self.b));
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        let l = (max + min) / 2.0;
        let s = if d == 0.0 {
            0.0
        } else {
            d / (1.0 - (2.0 * l - 1.0).abs())
        };
        Hsl {
            h: hue_of(r, g, b, max, d),
            s,
            l,
        }
    }

    /// Opaque colour from HSL (inputs are clamped).
    pub fn from_hsl(c: Hsl) -> Rgba {
        let (s, l) = (c.s.clamp(0.0, 1.0), c.l.clamp(0.0, 1.0));
        let chroma = (1.0 - (2.0 * l - 1.0).abs()) * s;
        from_hue(c.h, chroma, l - chroma / 2.0)
    }

    pub fn to_oklab(&self) -> Oklab {
        let (r, g, b) = self.linear();
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        Oklab {
            l: 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            a: 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            b: 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        }
    }

    /// Opaque colour from Oklab; out-of-gamut values are clamped.
    pub fn from_oklab(c: Oklab) -> Rgba {
        let l = (c.l + 0.396_337_777_4 * c.a + 0.215_803_757_3 * c.b).powi(3);
        let m = (c.l - 0.105_561_345_8 * c.a - 0.063_854_172_8 * c.b).powi(3);
        let s = (c.l - 0.089_484_177_5 * c.a - 1.291_485_548_0 * c.b).powi(3);
        Rgba::from_linear(
            4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
            -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
            -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s,
        )
    }

    pub fn to_oklch(&self) -> Oklch {
        let o = self.to_oklab();
        let c = o.a.hypot(o.b);
        // Greys have no hue; keep it 0 instead of rounding noise.
        let h = if c < 1e-4 {
            0.0
        } else {
            o.b.atan2(o.a).to_degrees().rem_euclid(360.0)
        };
        Oklch { l: o.l, c, h }
    }

    pub fn from_oklch(c: Oklch) -> Rgba {
        let h = c.h.to_radians();
        Rgba::from_oklab(Oklab {
            l: c.l,
            a: c.c * h.cos(),
            b: c.c * h.sin(),
        })
    }

    pub fn to_lab(&self) -> Lab {
        let (r, g, b) = self.linear();
        let x = 0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b;
        let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
        let z = 0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b;
        let f = |t: f64| {
            if t > LAB_EPS {
                t.cbrt()
            } else {
                (LAB_KAPPA * t + 16.0) / 116.0
            }
        };
        let (fx, fy, fz) = (f(x / D65.0), f(y / D65.1), f(z / D65.2));
        Lab {
            l: 116.0 * fy - 16.0,
            a: 500.0 * (fx - fy),
            b: 200.0 * (fy - fz),
        }
    }

    /// Opaque colour from L*a*b* (D65); out-of-gamut values are clamped.
    pub fn from_lab(c: Lab) -> Rgba {
        let fy = (c.l + 16.0) / 116.0;
        let (fx, fz) = (fy + c.a / 500.0, fy - c.b / 200.0);
        let inv = |f: f64| {
            let f3 = f * f * f;
            if f3 > LAB_EPS {
                f3
            } else {
                (116.0 * f - 16.0) / LAB_KAPPA
            }
        };
        let y = if c.l > LAB_KAPPA * LAB_EPS {
            fy * fy * fy
        } else {
            c.l / LAB_KAPPA
        };
        let (x, z) = (inv(fx) * D65.0, inv(fz) * D65.2);
        Rgba::from_linear(
            3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z,
            -0.969_266_0 * x + 1.876_010_8 * y + 0.041_556_0 * z,
            0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z,
        )
    }

    /// Parse a CSS colour: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`,
    /// `rgb()`/`rgba()`, `hsl()`/`hsla()`, `hsv()`, `oklab()`, `oklch()`,
    /// `lab()` (comma or space separated, optional `/ alpha`, percentages,
    /// hue units `deg`, `rad`, `grad`, `turn`) and the CSS colour names
    /// ([`CSS_NAMES`], `transparent`). Case-insensitive.
    pub fn parse_css(s: &str) -> Result<Rgba, ColorError> {
        let err = || ColorError(s.to_owned());
        let t = s.trim().to_ascii_lowercase();
        if let Some(hex) = t.strip_prefix('#') {
            return parse_short_hex(hex).ok_or_else(err);
        }
        if let Some((name, rest)) = t.split_once('(') {
            let args = rest.strip_suffix(')').ok_or_else(err)?;
            return parse_function(name.trim(), args).ok_or_else(err);
        }
        if t == "transparent" {
            return Ok(Rgba::BLACK.with_alpha(0));
        }
        CSS_NAMES
            .iter()
            .find(|(n, _)| *n == t)
            .map(|(_, rgb)| Rgba::rgb(rgb[0], rgb[1], rgb[2]))
            .ok_or_else(err)
    }

    /// The colour in CSS syntax (alpha as `/ 0.5` when not opaque).
    pub fn to_css(&self, f: CssFormat) -> String {
        let alpha = if self.a == 255 {
            String::new()
        } else {
            format!(" / {}", trim_num(unit(self.a), 3))
        };
        match f {
            CssFormat::Hex => self.hex(),
            CssFormat::Rgb => format!("rgb({} {} {}{alpha})", self.r, self.g, self.b),
            CssFormat::Hsl => {
                let c = self.to_hsl();
                format!(
                    "hsl({} {}% {}%{alpha})",
                    trim_num(c.h, 1),
                    trim_num(c.s * 100.0, 1),
                    trim_num(c.l * 100.0, 1)
                )
            }
            CssFormat::Hsv => {
                let c = self.to_hsv();
                format!(
                    "hsv({} {}% {}%{alpha})",
                    trim_num(c.h, 1),
                    trim_num(c.s * 100.0, 1),
                    trim_num(c.v * 100.0, 1)
                )
            }
            CssFormat::Oklch => {
                let c = self.to_oklch();
                format!(
                    "oklch({}% {} {}{alpha})",
                    trim_num(c.l * 100.0, 1),
                    trim_num(c.c, 4),
                    trim_num(c.h, 1)
                )
            }
            CssFormat::Oklab => {
                let c = self.to_oklab();
                format!(
                    "oklab({}% {} {}{alpha})",
                    trim_num(c.l * 100.0, 1),
                    trim_num(c.a, 4),
                    trim_num(c.b, 4)
                )
            }
            CssFormat::Lab => {
                let c = self.to_lab();
                format!(
                    "lab({} {} {}{alpha})",
                    trim_num(c.l, 1),
                    trim_num(c.a, 1),
                    trim_num(c.b, 1)
                )
            }
        }
    }

    /// The CSS name of exactly this opaque colour (the first of
    /// [`CSS_NAMES`], so `aqua` rather than `cyan`).
    pub fn css_name(&self) -> Option<&'static str> {
        if self.a != 255 {
            return None;
        }
        CSS_NAMES
            .iter()
            .find(|(_, c)| *c == [self.r, self.g, self.b])
            .map(|(n, _)| *n)
    }

    /// The CSS named colour closest in Oklab (alpha ignored), with its
    /// value.
    pub fn nearest_css_name(&self) -> (&'static str, Rgba) {
        let me = self.to_oklab();
        let dist = |c: &[u8; 3]| {
            let o = Rgba::rgb(c[0], c[1], c[2]).to_oklab();
            (o.l - me.l).powi(2) + (o.a - me.a).powi(2) + (o.b - me.b).powi(2)
        };
        let (name, c) = CSS_NAMES
            .iter()
            .min_by(|x, y| dist(&x.1).total_cmp(&dist(&y.1)))
            .copied()
            .unwrap_or(("black", [0, 0, 0]));
        (name, Rgba::rgb(c[0], c[1], c[2]))
    }
}

/// `v` with at most `decimals` decimals, no trailing zeros, no `-0`.
fn trim_num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    };
    if s == "-0" { "0".to_owned() } else { s }
}

fn parse_short_hex(d: &str) -> Option<Rgba> {
    if !d.is_ascii() {
        return None;
    }
    match d.len() {
        6 | 8 => Rgba::parse(&format!("#{d}")).ok(),
        3 | 4 => {
            let n = |i: usize| u8::from_str_radix(&d[i..=i], 16).ok().map(|v| v * 17);
            Some(Rgba {
                r: n(0)?,
                g: n(1)?,
                b: n(2)?,
                a: if d.len() == 4 { n(3)? } else { 255 },
            })
        }
        _ => None,
    }
}

fn number(tok: &str) -> Option<f64> {
    tok.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A number with an optional `%`: percentages are `pct_full` at 100 %.
fn component(tok: &str, pct_full: f64) -> Option<f64> {
    if tok == "none" {
        return Some(0.0);
    }
    match tok.strip_suffix('%') {
        Some(n) => number(n).map(|v| v / 100.0 * pct_full),
        None => number(tok),
    }
}

/// A saturation/lightness/value: `50%` or `50` mean 0.5.
fn percent(tok: &str) -> Option<f64> {
    let v = component(tok.strip_suffix('%').unwrap_or(tok), 1.0)?;
    Some((v / 100.0).clamp(0.0, 1.0))
}

fn angle(tok: &str) -> Option<f64> {
    if tok == "none" {
        return Some(0.0);
    }
    const UNITS: [(&str, f64); 4] = [
        ("deg", 1.0),
        ("grad", 0.9),
        ("rad", 180.0 / std::f64::consts::PI),
        ("turn", 360.0),
    ];
    let (n, k) = UNITS
        .iter()
        .find_map(|(u, k)| tok.strip_suffix(u).map(|n| (n, *k)))
        .unwrap_or((tok, 1.0));
    number(n).map(|v| (v * k).rem_euclid(360.0))
}

fn parse_function(name: &str, args: &str) -> Option<Rgba> {
    let toks: Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .collect();
    if !(3..=4).contains(&toks.len()) {
        return None;
    }
    let alpha = match toks.get(3) {
        Some(t) => quant(component(t, 1.0)?),
        None => 255,
    };
    let c = match name {
        "rgb" | "rgba" => {
            let ch = |t: &str| component(t, 255.0).map(|v| v.round().clamp(0.0, 255.0) as u8);
            Rgba::rgb(ch(toks[0])?, ch(toks[1])?, ch(toks[2])?)
        }
        "hsl" | "hsla" => Rgba::from_hsl(Hsl {
            h: angle(toks[0])?,
            s: percent(toks[1])?,
            l: percent(toks[2])?,
        }),
        "hsv" | "hsva" => Rgba::from_hsv(Hsv {
            h: angle(toks[0])?,
            s: percent(toks[1])?,
            v: percent(toks[2])?,
        }),
        "oklab" => Rgba::from_oklab(Oklab {
            l: component(toks[0], 1.0)?.clamp(0.0, 1.0),
            a: component(toks[1], 0.4)?,
            b: component(toks[2], 0.4)?,
        }),
        "oklch" => Rgba::from_oklch(Oklch {
            l: component(toks[0], 1.0)?.clamp(0.0, 1.0),
            c: component(toks[1], 0.4)?.max(0.0),
            h: angle(toks[2])?,
        }),
        "lab" => Rgba::from_lab(Lab {
            l: component(toks[0], 100.0)?.clamp(0.0, 100.0),
            a: component(toks[1], 125.0)?,
            b: component(toks[2], 125.0)?,
        }),
        _ => return None,
    };
    Some(c.with_alpha(alpha))
}

/// The CSS colour names with their sRGB values, alphabetical (both
/// spellings of gray/grey and the other aliases included).
pub const CSS_NAMES: &[(&str, [u8; 3])] = &[
    ("aliceblue", [240, 248, 255]),
    ("antiquewhite", [250, 235, 215]),
    ("aqua", [0, 255, 255]),
    ("aquamarine", [127, 255, 212]),
    ("azure", [240, 255, 255]),
    ("beige", [245, 245, 220]),
    ("bisque", [255, 228, 196]),
    ("black", [0, 0, 0]),
    ("blanchedalmond", [255, 235, 205]),
    ("blue", [0, 0, 255]),
    ("blueviolet", [138, 43, 226]),
    ("brown", [165, 42, 42]),
    ("burlywood", [222, 184, 135]),
    ("cadetblue", [95, 158, 160]),
    ("chartreuse", [127, 255, 0]),
    ("chocolate", [210, 105, 30]),
    ("coral", [255, 127, 80]),
    ("cornflowerblue", [100, 149, 237]),
    ("cornsilk", [255, 248, 220]),
    ("crimson", [220, 20, 60]),
    ("cyan", [0, 255, 255]),
    ("darkblue", [0, 0, 139]),
    ("darkcyan", [0, 139, 139]),
    ("darkgoldenrod", [184, 134, 11]),
    ("darkgray", [169, 169, 169]),
    ("darkgreen", [0, 100, 0]),
    ("darkgrey", [169, 169, 169]),
    ("darkkhaki", [189, 183, 107]),
    ("darkmagenta", [139, 0, 139]),
    ("darkolivegreen", [85, 107, 47]),
    ("darkorange", [255, 140, 0]),
    ("darkorchid", [153, 50, 204]),
    ("darkred", [139, 0, 0]),
    ("darksalmon", [233, 150, 122]),
    ("darkseagreen", [143, 188, 143]),
    ("darkslateblue", [72, 61, 139]),
    ("darkslategray", [47, 79, 79]),
    ("darkslategrey", [47, 79, 79]),
    ("darkturquoise", [0, 206, 209]),
    ("darkviolet", [148, 0, 211]),
    ("deeppink", [255, 20, 147]),
    ("deepskyblue", [0, 191, 255]),
    ("dimgray", [105, 105, 105]),
    ("dimgrey", [105, 105, 105]),
    ("dodgerblue", [30, 144, 255]),
    ("firebrick", [178, 34, 34]),
    ("floralwhite", [255, 250, 240]),
    ("forestgreen", [34, 139, 34]),
    ("fuchsia", [255, 0, 255]),
    ("gainsboro", [220, 220, 220]),
    ("ghostwhite", [248, 248, 255]),
    ("gold", [255, 215, 0]),
    ("goldenrod", [218, 165, 32]),
    ("gray", [128, 128, 128]),
    ("green", [0, 128, 0]),
    ("greenyellow", [173, 255, 47]),
    ("grey", [128, 128, 128]),
    ("honeydew", [240, 255, 240]),
    ("hotpink", [255, 105, 180]),
    ("indianred", [205, 92, 92]),
    ("indigo", [75, 0, 130]),
    ("ivory", [255, 255, 240]),
    ("khaki", [240, 230, 140]),
    ("lavender", [230, 230, 250]),
    ("lavenderblush", [255, 240, 245]),
    ("lawngreen", [124, 252, 0]),
    ("lemonchiffon", [255, 250, 205]),
    ("lightblue", [173, 216, 230]),
    ("lightcoral", [240, 128, 128]),
    ("lightcyan", [224, 255, 255]),
    ("lightgoldenrodyellow", [250, 250, 210]),
    ("lightgray", [211, 211, 211]),
    ("lightgreen", [144, 238, 144]),
    ("lightgrey", [211, 211, 211]),
    ("lightpink", [255, 182, 193]),
    ("lightsalmon", [255, 160, 122]),
    ("lightseagreen", [32, 178, 170]),
    ("lightskyblue", [135, 206, 250]),
    ("lightslategray", [119, 136, 153]),
    ("lightslategrey", [119, 136, 153]),
    ("lightsteelblue", [176, 196, 222]),
    ("lightyellow", [255, 255, 224]),
    ("lime", [0, 255, 0]),
    ("limegreen", [50, 205, 50]),
    ("linen", [250, 240, 230]),
    ("magenta", [255, 0, 255]),
    ("maroon", [128, 0, 0]),
    ("mediumaquamarine", [102, 205, 170]),
    ("mediumblue", [0, 0, 205]),
    ("mediumorchid", [186, 85, 211]),
    ("mediumpurple", [147, 112, 219]),
    ("mediumseagreen", [60, 179, 113]),
    ("mediumslateblue", [123, 104, 238]),
    ("mediumspringgreen", [0, 250, 154]),
    ("mediumturquoise", [72, 209, 204]),
    ("mediumvioletred", [199, 21, 133]),
    ("midnightblue", [25, 25, 112]),
    ("mintcream", [245, 255, 250]),
    ("mistyrose", [255, 228, 225]),
    ("moccasin", [255, 228, 181]),
    ("navajowhite", [255, 222, 173]),
    ("navy", [0, 0, 128]),
    ("oldlace", [253, 245, 230]),
    ("olive", [128, 128, 0]),
    ("olivedrab", [107, 142, 35]),
    ("orange", [255, 165, 0]),
    ("orangered", [255, 69, 0]),
    ("orchid", [218, 112, 214]),
    ("palegoldenrod", [238, 232, 170]),
    ("palegreen", [152, 251, 152]),
    ("paleturquoise", [175, 238, 238]),
    ("palevioletred", [219, 112, 147]),
    ("papayawhip", [255, 239, 213]),
    ("peachpuff", [255, 218, 185]),
    ("peru", [205, 133, 63]),
    ("pink", [255, 192, 203]),
    ("plum", [221, 160, 221]),
    ("powderblue", [176, 224, 230]),
    ("purple", [128, 0, 128]),
    ("rebeccapurple", [102, 51, 153]),
    ("red", [255, 0, 0]),
    ("rosybrown", [188, 143, 143]),
    ("royalblue", [65, 105, 225]),
    ("saddlebrown", [139, 69, 19]),
    ("salmon", [250, 128, 114]),
    ("sandybrown", [244, 164, 96]),
    ("seagreen", [46, 139, 87]),
    ("seashell", [255, 245, 238]),
    ("sienna", [160, 82, 45]),
    ("silver", [192, 192, 192]),
    ("skyblue", [135, 206, 235]),
    ("slateblue", [106, 90, 205]),
    ("slategray", [112, 128, 144]),
    ("slategrey", [112, 128, 144]),
    ("snow", [255, 250, 250]),
    ("springgreen", [0, 255, 127]),
    ("steelblue", [70, 130, 180]),
    ("tan", [210, 180, 140]),
    ("teal", [0, 128, 128]),
    ("thistle", [216, 191, 216]),
    ("tomato", [255, 99, 71]),
    ("turquoise", [64, 224, 208]),
    ("violet", [238, 130, 238]),
    ("wheat", [245, 222, 179]),
    ("white", [255, 255, 255]),
    ("whitesmoke", [245, 245, 245]),
    ("yellow", [255, 255, 0]),
    ("yellowgreen", [154, 205, 50]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} vs {b}");
    }

    #[test]
    fn hsv_and_hsl_reference_values() {
        let c = Rgba::rgb(255, 0, 0).to_hsv();
        assert_eq!((c.h, c.s, c.v), (0.0, 1.0, 1.0));
        let c = Rgba::rgb(0, 128, 0).to_hsl();
        near(c.h, 120.0, 1e-9);
        near(c.s, 1.0, 1e-9);
        near(c.l, 128.0 / 255.0 / 2.0, 1e-9);
        let c = Rgba::parse("#d8a0b4").unwrap();
        let h = c.to_hsl();
        near(h.h, 338.6, 0.1);
        assert_eq!(Rgba::from_hsl(h), c);
        assert_eq!(
            Rgba::from_hsv(Hsv {
                h: 240.0,
                s: 1.0,
                v: 1.0
            }),
            Rgba::rgb(0, 0, 255)
        );
        assert_eq!(
            Rgba::from_hsl(Hsl {
                h: 60.0,
                s: 1.0,
                l: 0.5
            }),
            Rgba::rgb(255, 255, 0)
        );
        // Greys: no hue, no saturation.
        let g = Rgba::rgb(90, 90, 90);
        assert_eq!((g.to_hsv().h, g.to_hsv().s, g.to_hsl().s), (0.0, 0.0, 0.0));
        // Hue wraps and clamps.
        assert_eq!(
            Rgba::from_hsv(Hsv {
                h: -120.0,
                s: 2.0,
                v: 1.0
            }),
            Rgba::rgb(0, 0, 255)
        );
    }

    #[test]
    fn oklab_and_lab_reference_values() {
        // Ottosson's reference: sRGB red.
        let o = Rgba::rgb(255, 0, 0).to_oklch();
        near(o.l, 0.6280, 1e-3);
        near(o.c, 0.2577, 1e-3);
        near(o.h, 29.23, 0.05);
        let w = Rgba::WHITE.to_oklab();
        near(w.l, 1.0, 1e-4);
        near(w.a, 0.0, 1e-4);
        assert_eq!(Rgba::BLACK.to_oklab().l, 0.0);
        let lab = Rgba::rgb(255, 0, 0).to_lab();
        near(lab.l, 53.24, 0.05);
        near(lab.a, 80.09, 0.1);
        near(lab.b, 67.20, 0.1);
        let w = Rgba::WHITE.to_lab();
        near(w.l, 100.0, 1e-3);
        near(w.a, 0.0, 1e-2);
        near(w.b, 0.0, 1e-2);
        assert_eq!(Rgba::rgb(128, 128, 128).to_oklch().h, 0.0);
    }

    #[test]
    fn every_space_round_trips_a_grid_of_colours() {
        let steps = [0u8, 1, 17, 64, 100, 128, 191, 230, 254, 255];
        for &r in &steps {
            for &g in &steps {
                for &b in &steps {
                    let c = Rgba::rgb(r, g, b);
                    assert_eq!(Rgba::from_hsv(c.to_hsv()), c, "hsv {c}");
                    assert_eq!(Rgba::from_hsl(c.to_hsl()), c, "hsl {c}");
                    assert_eq!(Rgba::from_oklab(c.to_oklab()), c, "oklab {c}");
                    assert_eq!(Rgba::from_oklch(c.to_oklch()), c, "oklch {c}");
                    assert_eq!(Rgba::from_lab(c.to_lab()), c, "lab {c}");
                }
            }
        }
    }

    #[test]
    fn out_of_gamut_is_clamped() {
        let c = Rgba::from_oklch(Oklch {
            l: 0.7,
            c: 0.4,
            h: 150.0,
        });
        assert_eq!(c.a, 255);
        let c = Rgba::from_lab(Lab {
            l: 120.0,
            a: 0.0,
            b: 0.0,
        });
        assert_eq!(c, Rgba::WHITE);
        let c = Rgba::from_oklab(Oklab {
            l: f64::NAN,
            a: 0.0,
            b: 0.0,
        });
        assert_eq!(c.a, 255);
    }

    #[test]
    fn parses_css_forms() {
        let p = |s: &str| Rgba::parse_css(s).unwrap();
        assert_eq!(p("#f80"), Rgba::rgb(255, 136, 0));
        assert_eq!(
            p("#f808"),
            Rgba {
                r: 255,
                g: 136,
                b: 0,
                a: 136
            }
        );
        assert_eq!(p("#D8A0B4"), Rgba::rgb(0xd8, 0xa0, 0xb4));
        assert_eq!(p("#11223380").a, 0x80);
        assert_eq!(p("rgb(255, 128, 0)"), Rgba::rgb(255, 128, 0));
        assert_eq!(p("RGB(255 128 0)"), Rgba::rgb(255, 128, 0));
        assert_eq!(p("rgb(100% 0% 0%)"), Rgba::rgb(255, 0, 0));
        assert_eq!(
            p("rgba(255, 0, 0, 0.5)"),
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 128
            }
        );
        assert_eq!(p("rgb(0 0 255 / 50%)").a, 128);
        assert_eq!(p("hsl(120, 100%, 25%)"), Rgba::rgb(0, 128, 0));
        assert_eq!(p("hsl(0.5turn 100% 50%)"), Rgba::rgb(0, 255, 255));
        assert_eq!(p("hsla(240deg 100% 50% / 1)"), Rgba::rgb(0, 0, 255));
        assert_eq!(p("hsv(120 100% 100%)"), Rgba::rgb(0, 255, 0));
        assert_eq!(p("oklch(62.8% 0.2577 29.23)"), Rgba::rgb(255, 0, 0));
        assert_eq!(p("oklch(0.628 0.2577 29.23deg)"), Rgba::rgb(255, 0, 0));
        assert_eq!(p("lab(53.24 80.09 67.2)"), Rgba::rgb(255, 0, 0));
        assert_eq!(p("lab(100% 0 0)"), Rgba::WHITE);
        assert_eq!(p("oklab(100% 0 0)"), Rgba::WHITE);
        assert_eq!(p("  Rebeccapurple "), Rgba::rgb(102, 51, 153));
        assert_eq!(p("transparent").a, 0);
        assert_eq!(p("gray"), p("grey"));
    }

    #[test]
    fn rejects_bad_css() {
        for bad in [
            "",
            "#",
            "#12",
            "#12345",
            "#ggg",
            "rgb(1 2)",
            "rgb(1 2 3 4 5)",
            "rgb(1 2 3",
            "rgb(a b c)",
            "hsl(1 2% 3%) x",
            "nothing",
            "oklch(1 2)",
            "foo(1 2 3)",
            "#é12",
            "rgb(NaN 0 0)",
        ] {
            assert!(Rgba::parse_css(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn formats_css_and_parses_it_back() {
        let c = Rgba::parse("#d8a0b4").unwrap();
        assert_eq!(c.to_css(CssFormat::Hex), "#d8a0b4");
        assert_eq!(c.to_css(CssFormat::Rgb), "rgb(216 160 180)");
        let half = c.with_alpha(128);
        assert_eq!(half.to_css(CssFormat::Rgb), "rgb(216 160 180 / 0.502)");
        assert_eq!(
            Rgba::rgb(255, 0, 0).to_css(CssFormat::Hsl),
            "hsl(0 100% 50%)"
        );
        assert_eq!(
            Rgba::rgb(255, 0, 0).to_css(CssFormat::Hsv),
            "hsv(0 100% 100%)"
        );
        assert_eq!(
            Rgba::rgb(255, 0, 0).to_css(CssFormat::Oklch),
            "oklch(62.8% 0.2577 29.2)"
        );
        assert_eq!(Rgba::WHITE.to_css(CssFormat::Lab), "lab(100 0 0)");
        for f in [
            CssFormat::Hex,
            CssFormat::Rgb,
            CssFormat::Hsl,
            CssFormat::Hsv,
            CssFormat::Oklch,
            CssFormat::Oklab,
            CssFormat::Lab,
        ] {
            // Printed precision is lower than 8 bits for the polar and
            // Lab forms: they stay within a couple of steps.
            for src in [c, half, Rgba::rgb(10, 200, 99)] {
                let back = Rgba::parse_css(&src.to_css(f)).unwrap();
                let d = |a: u8, b: u8| a.abs_diff(b);
                assert!(
                    d(back.r, src.r) <= 2 && d(back.g, src.g) <= 2 && d(back.b, src.b) <= 2,
                    "{f:?} {src} -> {back}"
                );
                assert!(d(back.a, src.a) <= 1, "{f:?} alpha");
            }
        }
    }

    #[test]
    fn css_names() {
        assert_eq!(CSS_NAMES.len(), 148);
        assert!(CSS_NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(Rgba::rgb(0, 255, 255).css_name(), Some("aqua"));
        assert_eq!(Rgba::rgb(1, 2, 3).css_name(), None);
        assert_eq!(Rgba::rgb(255, 0, 0).with_alpha(9).css_name(), None);
        let (n, c) = Rgba::rgb(250, 5, 3).nearest_css_name();
        assert_eq!((n, c), ("red", Rgba::rgb(255, 0, 0)));
        for (name, rgb) in CSS_NAMES {
            assert_eq!(
                Rgba::parse_css(name).unwrap(),
                Rgba::rgb(rgb[0], rgb[1], rgb[2])
            );
        }
    }
}
