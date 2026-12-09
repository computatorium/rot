use rot_text::TextStyle;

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
    pub(crate) fn sync(&mut self, base: &TextStyle, make: impl Fn(&TextStyle, usize) -> TextStyle) {
        let key = base.key();
        if self.styles.is_none() || self.key != key {
            self.key = key;
            self.styles = Some(std::array::from_fn(|i| make(base, i)));
        }
    }

    pub(crate) fn get<'a>(&'a self, base: &'a TextStyle, i: usize) -> &'a TextStyle {
        self.styles.as_ref().and_then(|v| v.get(i)).unwrap_or(base)
    }
}
