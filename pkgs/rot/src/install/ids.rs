//! Identifiers are chosen before any write so the whole configuration is checked up front.

use std::fs::File;
use std::io::Read;

use anyhow::{Context, Result};

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .context("reading /dev/urandom")?;
    Ok(buf)
}

pub fn uuid_v4() -> Result<String> {
    let mut b: [u8; 16] = random_bytes()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        h[0..4].concat(),
        h[4..6].concat(),
        h[6..8].concat(),
        h[8..10].concat(),
        h[10..16].concat()
    ))
}

/// (`mkfs.vfat -i` value, UUID as blkid shows it), e.g. ("1A2B3C4D", "1A2B-3C4D").
pub fn fat_volume_id() -> Result<(String, String)> {
    let b: [u8; 4] = random_bytes()?;
    let hex: String = b.iter().map(|x| format!("{x:02X}")).collect();
    let uuid = format!("{}-{}", &hex[0..4], &hex[4..8]);
    Ok((hex, uuid))
}

pub fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.chars().all(|c| c.is_ascii_hexdigit()))
}
