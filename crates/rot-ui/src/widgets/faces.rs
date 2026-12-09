//! Variants of a base text style, kept by the widget that needs them.
//!
//! A cell that is bold or uses tabular numerals, a label centred in its
//! box: each is the theme's style with one field changed. Building that on
//! every paint would clone the family list per cell, so a widget keeps the
//! variants and rebuilds them only when the base style (its
//! [`TextStyle::key`]) changes, which is what a theme or font change does.

use rot_text::TextStyle;

/// `N` variants of a base style, valid for one base.
pub(crate) struct Faces<const N: usize> {
    key: u64,
    styles: Option<[TextStyle; N]>,
}

impl<const N: usize> Default for Faces<N> {
    fn default() -> Faces<N> {
        Faces {
            key: 0,
            styles: None,
        }
    }
}

impl<const N: usize> Faces<N> {
    /// Make the variants for `base` unless they already are: `make(base, i)`
    /// builds variant `i`. Costs one hash of `base` when nothing changed.
    pub(crate) fn sync(&mut self, base: &TextStyle, make: impl Fn(&TextStyle, usize) -> TextStyle) {
        let key = base.key();
        if self.styles.is_none() || self.key != key {
            self.key = key;
            self.styles = Some(std::array::from_fn(|i| make(base, i)));
        }
    }

    /// Variant `i`, or `base` when not synced or out of range.
    pub(crate) fn get<'a>(&'a self, base: &'a TextStyle, i: usize) -> &'a TextStyle {
        self.styles.as_ref().and_then(|v| v.get(i)).unwrap_or(base)
    }
}
