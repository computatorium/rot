use data_encoding::{BASE64, HEXLOWER_PERMISSIVE, HEXUPPER};
use zeroize::Zeroizing;

use crate::crypto::{ct_eq, sha256, sha256_secret};
use crate::error::{Error, Result, random};
use crate::limits::{KEY_FILE_MAX_BYTES, admit};
use crate::xml::dom::{self, Node};

pub fn derive(bytes: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    admit(bytes, KEY_FILE_MAX_BYTES, "the key file")?;
    if let Some(key) = from_xml(bytes)? {
        return Ok(key);
    }
    if let Ok(raw) = <[u8; 32]>::try_from(bytes) {
        return Ok(Zeroizing::new(raw));
    }
    if bytes.len() == 64
        && let Ok(decoded) = HEXLOWER_PERMISSIVE.decode(bytes)
        && let Ok(raw) = <[u8; 32]>::try_from(decoded.as_slice())
    {
        return Ok(Zeroizing::new(raw));
    }
    Ok(sha256_secret(&[bytes]))
}

fn from_xml(bytes: &[u8]) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if body.trim_ascii_start().first() != Some(&b'<') {
        return Ok(None);
    }
    let Ok(root) = dom::parse(body) else {
        return Ok(None);
    };
    if root.name != "KeyFile" {
        return Ok(None);
    }
    let version = root
        .first("Meta")
        .and_then(|m| m.child_text("Version"))
        .unwrap_or_default();
    let Some(data) = root.first("Key").and_then(|k| k.first("Data")) else {
        return Ok(None);
    };
    if version.trim().starts_with("2") {
        v2(data).map(Some)
    } else {
        Ok(v1(data))
    }
}

fn v1(data: &Node) -> Option<Zeroizing<[u8; 32]>> {
    let decoded = Zeroizing::new(BASE64.decode(data.text().trim().as_bytes()).ok()?);
    <[u8; 32]>::try_from(decoded.as_slice())
        .ok()
        .map(Zeroizing::new)
}

fn v2(data: &Node) -> Result<Zeroizing<[u8; 32]>> {
    let text = data.text();
    let mut hex = Zeroizing::new(String::with_capacity(text.len()));
    hex.extend(text.split_whitespace());
    let decoded = Zeroizing::new(
        HEXLOWER_PERMISSIVE
            .decode(hex.as_bytes())
            .map_err(|_| Error::Corrupt("key file data"))?,
    );
    let raw = <[u8; 32]>::try_from(decoded.as_slice())
        .map_err(|_| Error::Corrupt("key file data length"))?;
    if let Some(expected) = data.attr("Hash") {
        let want = HEXLOWER_PERMISSIVE
            .decode(expected.trim().as_bytes())
            .map_err(|_| Error::Corrupt("key file hash"))?;
        let have = sha256(&[&raw]);
        if !ct_eq(&want, have.get(..4).unwrap_or_default()) {
            return Err(Error::Corrupt("key file hash mismatch"));
        }
    }
    Ok(Zeroizing::new(raw))
}

pub fn generate_v2() -> Result<Zeroizing<Vec<u8>>> {
    let raw = Zeroizing::new(random::<32>()?);
    let hash = sha256(&[raw.as_slice()]);
    let hex = Zeroizing::new(HEXUPPER.encode(raw.as_slice()));
    let mut groups = hex
        .as_bytes()
        .chunks(8)
        .map(|c| String::from_utf8_lossy(c).into_owned());
    let mut lines = Vec::new();
    while let Some(first) = groups.next() {
        let mut line = first;
        for g in groups.by_ref().take(3) {
            line.push(' ');
            line.push_str(&g);
        }
        lines.push(line);
    }
    let mut out = Zeroizing::new(String::new());
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<KeyFile>\n\t<Meta>\n\t\t<Version>2.0</Version>\n\t</Meta>\n\t<Key>\n");
    out.push_str(&format!(
        "\t\t<Data Hash=\"{}\">\n",
        HEXUPPER.encode(hash.get(..4).unwrap_or_default())
    ));
    for line in &lines {
        out.push_str("\t\t\t");
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("\t\t</Data>\n\t</Key>\n</KeyFile>\n");
    Ok(Zeroizing::new(out.as_bytes().to_vec()))
}
