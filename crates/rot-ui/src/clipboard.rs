use std::sync::Arc;

use zeroize::Zeroizing;

pub const TEXT_MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

pub(crate) type Producer = Arc<dyn Fn() -> Zeroizing<Vec<u8>> + Send + Sync>;

#[derive(Clone, Default)]
pub struct ClipData {
    formats: Vec<(String, Producer)>,
}

impl ClipData {
    pub fn new() -> ClipData {
        ClipData::default()
    }

    pub fn text(text: impl Into<String>) -> ClipData {
        let text: Arc<str> = Arc::from(text.into());
        let mut d = ClipData::new();
        for m in TEXT_MIMES {
            let t = text.clone();
            d = d.with(m, move || Zeroizing::new(encode_text(m, &t)));
        }
        d
    }

    pub fn with(
        mut self,
        mime: &str,
        f: impl Fn() -> Zeroizing<Vec<u8>> + Send + Sync + 'static,
    ) -> ClipData {
        self.formats.push((mime.to_string(), Arc::new(f)));
        self
    }

    pub fn with_bytes(self, mime: &str, bytes: impl Into<Arc<[u8]>>) -> ClipData {
        let b: Arc<[u8]> = bytes.into();
        self.with(mime, move || Zeroizing::new(b.to_vec()))
    }

    pub fn mimes(&self) -> impl Iterator<Item = &str> {
        self.formats.iter().map(|(m, _)| m.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.formats.is_empty()
    }

    pub fn read_text(&self) -> Option<String> {
        TEXT_MIMES
            .iter()
            .find_map(|m| self.produce(m).map(|b| decode_text(m, &b)))
    }

    pub fn produce(&self, mime: &str) -> Option<Zeroizing<Vec<u8>>> {
        self.producer(mime).map(|f| f())
    }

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

fn latin1(mime: &str) -> bool {
    matches!(mime, "STRING" | "TEXT")
}

pub fn encode_text(mime: &str, text: &str) -> Vec<u8> {
    if latin1(mime) {
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect()
    } else {
        text.as_bytes().to_vec()
    }
}

pub fn decode_text(mime: &str, data: &[u8]) -> String {
    if latin1(mime) {
        data.iter().map(|&b| char::from(b)).collect()
    } else {
        String::from_utf8_lossy(data).into_owned()
    }
}

pub fn pick_mime<'a>(wanted: &'a [String], offered: &[String]) -> Option<&'a str> {
    wanted
        .iter()
        .find(|w| offered.iter().any(|o| o == *w))
        .map(String::as_str)
}

pub fn text_mimes() -> Vec<String> {
    TEXT_MIMES.iter().map(|m| (*m).to_string()).collect()
}
