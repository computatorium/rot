//! Colour type with WCAG helpers.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A non-premultiplied sRGB colour with 8 bits per channel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// A colour string that is not `#rrggbb` or `#rrggbbaa` (or, for
/// [`Rgba::parse_css`], a CSS colour).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid colour {0:?}: expected #rrggbb, #rrggbbaa or a CSS colour")]
pub struct ColorError(pub String);

impl Rgba {
    pub const BLACK: Rgba = Rgba::rgb(0, 0, 0);
    pub const WHITE: Rgba = Rgba::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Rgba { r, g, b, a: 255 }
    }

    /// Parse `#rrggbb` or `#rrggbbaa` (case-insensitive, `#` required).
    pub fn parse(s: &str) -> Result<Self, ColorError> {
        let err = || ColorError(s.to_owned());
        let digits = s.strip_prefix('#').ok_or_else(err)?;
        if !digits.is_ascii() || !(digits.len() == 6 || digits.len() == 8) {
            return Err(err());
        }
        let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| err());
        Ok(Rgba {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if digits.len() == 8 { byte(6)? } else { 255 },
        })
    }

    /// `#rrggbb`, or `#rrggbbaa` when not opaque.
    pub fn hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    /// Like [`Rgba::hex`] without the leading `#`.
    pub fn hex_bare(&self) -> String {
        self.hex()[1..].to_owned()
    }

    /// One 8-bit channel from a value on the 0 to 255 scale: rounded to the
    /// nearest integer, clamped, and 0 when not finite. The only place
    /// colour channels are rounded.
    #[expect(clippy::disallowed_methods, reason = "8-bit colour quantization")]
    pub fn quantize(v: f64) -> u8 {
        if v.is_finite() {
            v.round().clamp(0.0, 255.0) as u8
        } else {
            0
        }
    }

    /// WCAG 2 relative luminance (alpha ignored), 0.0 to 1.0.
    pub fn luminance(&self) -> f64 {
        let lin = |v: u8| crate::space::srgb_to_linear(f64::from(v) / 255.0);
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG 2 contrast ratio, 1.0 to 21.0 (alpha ignored).
    pub fn contrast(&self, other: &Rgba) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Linear interpolation in sRGB: `t = 0` is `self`, `t = 1` is `other`.
    pub fn mix(&self, other: &Rgba, t: f64) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| Rgba::quantize(f64::from(a) + (f64::from(b) - f64::from(a)) * t);
        Rgba {
            r: m(self.r, other.r),
            g: m(self.g, other.g),
            b: m(self.b, other.b),
            a: m(self.a, other.a),
        }
    }

    /// Black or white, whichever contrasts more with `self`.
    pub fn extreme_against(&self) -> Rgba {
        if Rgba::WHITE.contrast(self) >= Rgba::BLACK.contrast(self) {
            Rgba::WHITE
        } else {
            Rgba::BLACK
        }
    }

    /// Move `self` toward black or white (whichever contrasts more with `bg`)
    /// in 1/64 steps until the contrast with `bg` is at least `min`. Returns
    /// `self` unchanged when it already passes. A `min` up to 4.5 is always
    /// reachable.
    pub fn ensure_contrast(&self, bg: &Rgba, min: f64) -> Rgba {
        if self.contrast(bg) >= min {
            return *self;
        }
        let extreme = bg.extreme_against();
        (1..=64)
            .map(|i| self.mix(&extreme, f64::from(i) / 64.0))
            .find(|c| c.contrast(bg) >= min)
            .unwrap_or(extreme)
    }

    /// The first of `preferred` with at least `min` contrast on `bg`, else
    /// black or white, whichever is higher (always at least 4.58:1).
    pub fn text_on(bg: &Rgba, preferred: &[Rgba], min: f64) -> Rgba {
        preferred
            .iter()
            .find(|c| c.contrast(bg) >= min)
            .copied()
            .unwrap_or_else(|| bg.extreme_against())
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl FromStr for Rgba {
    type Err = ColorError;
    fn from_str(s: &str) -> Result<Self, ColorError> {
        Rgba::parse(s)
    }
}

impl Serialize for Rgba {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgba::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        let c = Rgba::parse("#D8a0B4").unwrap();
        assert_eq!(c, Rgba::rgb(0xd8, 0xa0, 0xb4));
        assert_eq!(c.hex(), "#d8a0b4");
        assert_eq!(c.hex_bare(), "d8a0b4");
        let t = Rgba::parse("#11223380").unwrap();
        assert_eq!(t.a, 0x80);
        assert_eq!(t.hex(), "#11223380");
        for bad in [
            "", "#", "fff", "#fff", "#12345g", "#1234567", "112233", "#é12345",
        ] {
            assert!(Rgba::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn wcag_reference_values() {
        assert!((Rgba::BLACK.contrast(&Rgba::WHITE) - 21.0).abs() < 1e-9);
        assert!((Rgba::WHITE.contrast(&Rgba::WHITE) - 1.0).abs() < 1e-9);
        // #777777 on white is the classic 4.48:1.
        let c = Rgba::parse("#777777").unwrap().contrast(&Rgba::WHITE);
        assert!((c - 4.48).abs() < 0.01, "{c}");
        assert_eq!(Rgba::BLACK.luminance(), 0.0);
        assert!((Rgba::WHITE.luminance() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn mix_endpoints_and_middle() {
        assert_eq!(Rgba::BLACK.mix(&Rgba::WHITE, 0.0), Rgba::BLACK);
        assert_eq!(Rgba::BLACK.mix(&Rgba::WHITE, 1.0), Rgba::WHITE);
        assert_eq!(Rgba::BLACK.mix(&Rgba::WHITE, 0.5), Rgba::rgb(128, 128, 128));
        assert_eq!(Rgba::BLACK.mix(&Rgba::WHITE, 7.0), Rgba::WHITE);
    }

    #[test]
    fn ensure_contrast_corrects() {
        let bg = Rgba::parse("#202020").unwrap();
        let fg = Rgba::parse("#303030").unwrap();
        let fixed = fg.ensure_contrast(&bg, 4.5);
        assert!(fixed.contrast(&bg) >= 4.5);
        assert_eq!(fixed.ensure_contrast(&bg, 4.5), fixed);
        let light = Rgba::parse("#f0f0f0").unwrap();
        let fixed = Rgba::parse("#e0e0e0").unwrap().ensure_contrast(&light, 4.5);
        assert!(fixed.contrast(&light) >= 4.5);
    }
}
