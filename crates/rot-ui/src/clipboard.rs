//! Clipboard and primary selection payloads: one source offers several MIME
//! types, each produced lazily (only when a reader asks, on a worker
//! thread), and a reader picks the best type the offer has.

use std::sync::Arc;

/// Text types offered and accepted for plain text, best first.
pub const TEXT_MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

pub(crate) type Producer = Arc<dyn Fn() -> Vec<u8> + Send + Sync>;

/// What a copy puts on the clipboard (or primary selection): MIME types in
/// order of preference, each with a producer called when a reader asks.
#[derive(Clone, Default)]
pub struct ClipData {
    formats: Vec<(String, Producer)>,
}

impl ClipData {
    pub fn new() -> ClipData {
        ClipData::default()
    }

    /// Plain text in every common text type (the convenience for text).
    pub fn text(text: impl Into<String>) -> ClipData {
        let text: Arc<str> = Arc::from(text.into());
        let mut d = ClipData::new();
        for m in TEXT_MIMES {
            let t = text.clone();
            d = d.with(m, move || t.as_bytes().to_vec());
        }
        d
    }

    /// Offer `mime`, produced by `f` when a reader asks for it.
    pub fn with(mut self, mime: &str, f: impl Fn() -> Vec<u8> + Send + Sync + 'static) -> ClipData {
        self.formats.push((mime.to_string(), Arc::new(f)));
        self
    }

    /// Offer `mime` with these bytes.
    pub fn with_bytes(self, mime: &str, bytes: impl Into<Arc<[u8]>>) -> ClipData {
        let b: Arc<[u8]> = bytes.into();
        self.with(mime, move || b.to_vec())
    }

    pub fn mimes(&self) -> impl Iterator<Item = &str> {
        self.formats.iter().map(|(m, _)| m.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.formats.is_empty()
    }

    /// The bytes of `mime`, if offered.
    pub fn produce(&self, mime: &str) -> Option<Vec<u8>> {
        self.producer(mime).map(|f| f())
    }

    /// The producer of `mime`, to run elsewhere (a worker thread).
    pub(crate) fn producer(&self, mime: &str) -> Option<Producer> {
        self.formats
            .iter()
            .find(|(m, _)| m == mime)
            .map(|(_, f)| f.clone())
    }
}

impl std::fmt::Debug for ClipData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.mimes()).finish()
    }
}

/// Equal when the same types produce the same bytes.
impl PartialEq for ClipData {
    fn eq(&self, o: &ClipData) -> bool {
        self.formats.len() == o.formats.len()
            && self
                .formats
                .iter()
                .zip(&o.formats)
                .all(|((a, fa), (b, fb))| a == b && fa() == fb())
    }
}
impl Eq for ClipData {}

impl From<String> for ClipData {
    fn from(s: String) -> ClipData {
        ClipData::text(s)
    }
}
impl From<&str> for ClipData {
    fn from(s: &str) -> ClipData {
        ClipData::text(s)
    }
}

/// The first of `wanted` (in the reader's order of preference) that the
/// offer has.
pub fn pick_mime<'a>(wanted: &'a [String], offered: &[String]) -> Option<&'a str> {
    wanted
        .iter()
        .find(|w| offered.iter().any(|o| o == *w))
        .map(String::as_str)
}

/// [`TEXT_MIMES`] as owned strings.
pub fn text_mimes() -> Vec<String> {
    TEXT_MIMES.iter().map(|m| (*m).to_string()).collect()
}

