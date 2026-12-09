use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

const BINARY_SCAN: usize = 8192;
const DETECT_BYTES: usize = 1 << 19;

pub const LABELS: &[&str] = &[
    "UTF-8",
    "UTF-8 with BOM",
    "UTF-16LE",
    "UTF-16BE",
    "windows-1252",
    "ISO-8859-2",
    "ISO-8859-5",
    "ISO-8859-7",
    "ISO-8859-15",
    "windows-1250",
    "windows-1251",
    "windows-1253",
    "windows-1254",
    "windows-1256",
    "KOI8-R",
    "KOI8-U",
    "IBM866",
    "macintosh",
    "GBK",
    "gb18030",
    "Big5",
    "EUC-JP",
    "Shift_JIS",
    "ISO-2022-JP",
    "EUC-KR",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Charset {
    pub encoding: &'static Encoding,
    pub bom: bool,
}

impl Charset {
    pub const UTF8: Charset = Charset {
        encoding: UTF_8,
        bom: false,
    };

    pub fn label(&self) -> String {
        if self.encoding == UTF_8 && self.bom {
            "UTF-8 with BOM".to_string()
        } else {
            self.encoding.name().to_string()
        }
    }

    pub fn parse(label: &str) -> Option<Charset> {
        if label.eq_ignore_ascii_case("UTF-8 with BOM") || label.eq_ignore_ascii_case("utf-8-bom") {
            return Some(Charset {
                encoding: UTF_8,
                bom: true,
            });
        }
        Encoding::for_label(label.as_bytes()).map(|encoding| Charset {
            encoding,
            bom: false,
        })
    }
}

pub struct Decoded {
    pub text: String,
    pub charset: Charset,
    pub lossy: bool,
    pub binary: bool,
}

fn detect(bytes: &[u8]) -> &'static Encoding {
    let n = bytes.len().min(DETECT_BYTES);
    let mut d = chardetng::EncodingDetector::new();
    d.feed(bytes.get(..n).unwrap_or(&[]), n == bytes.len());
    d.guess(None, true)
}

pub fn decode(bytes: Vec<u8>, forced: Option<Charset>) -> Decoded {
    let head = bytes.get(..BINARY_SCAN.min(bytes.len())).unwrap_or(&[]);
    let has_nul = head.contains(&0);
    let bom = Encoding::for_bom(&bytes);
    let (encoding, skip, bom_found) = match (forced, bom) {
        (Some(f), Some((b, n))) if b == f.encoding => (f.encoding, n, true),
        (Some(f), _) => (f.encoding, 0, false),
        (None, Some((b, n))) => (b, n, true),
        (None, None) => (UTF_8, 0, false),
    };
    let auto = forced.is_none() && !bom_found;
    let binary = has_nul && encoding != UTF_16LE && encoding != UTF_16BE;
    if encoding == UTF_8 && skip == 0 {
        match String::from_utf8(bytes) {
            Ok(text) => {
                return Decoded {
                    text,
                    charset: Charset::UTF8,
                    lossy: false,
                    binary,
                };
            }
            Err(e) => {
                let bytes = e.into_bytes();
                let enc = if auto { detect(&bytes) } else { UTF_8 };
                let (text, bad) = enc.decode_without_bom_handling(&bytes);
                return Decoded {
                    text: text.into_owned(),
                    charset: Charset {
                        encoding: enc,
                        bom: false,
                    },
                    lossy: bad,
                    binary,
                };
            }
        }
    }
    let body = bytes.get(skip..).unwrap_or(&[]);
    let (text, bad) = encoding.decode_without_bom_handling(body);
    Decoded {
        text: text.into_owned(),
        charset: Charset {
            encoding,
            bom: bom_found && skip > 0,
        },
        lossy: bad,
        binary,
    }
}

pub fn encode(text: &str, charset: Charset) -> (Vec<u8>, bool) {
    let enc = charset.encoding;
    if enc == UTF_16LE || enc == UTF_16BE {
        let le = enc == UTF_16LE;
        let mut out = Vec::with_capacity(text.len() * 2 + 2);
        if charset.bom {
            out.extend(if le { [0xFF, 0xFE] } else { [0xFE, 0xFF] });
        }
        for u in text.encode_utf16() {
            out.extend(if le { u.to_le_bytes() } else { u.to_be_bytes() });
        }
        return (out, false);
    }
    let (bytes, _, bad) = enc.encode(text);
    let mut out = Vec::with_capacity(bytes.len() + 3);
    if enc == UTF_8 && charset.bom {
        out.extend([0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(&bytes);
    (out, bad)
}
