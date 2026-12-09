//! Byte units and alignment helpers.

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * KIB;
pub const GIB: u64 = 1024 * MIB;

/// Binary units with one decimal, e.g. `476.9 GiB`.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS.get(u).copied().unwrap_or_default())
    }
}

/// Decimal units with one decimal, e.g. `512.1 GB`, as printed on labels.
pub fn decimal_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "kB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS.get(u).copied().unwrap_or_default())
    }
}

/// `512.1 GB / 476.9 GiB`.
pub fn human_bytes_both(bytes: u64) -> String {
    format!("{} / {}", decimal_bytes(bytes), human_bytes(bytes))
}

pub fn align_up(x: u64, a: u64) -> u64 {
    x.div_ceil(a) * a
}

pub fn align_down(x: u64, a: u64) -> u64 {
    x / a * a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(GIB + 512 * MIB), "1.5 GiB");
        assert_eq!(decimal_bytes(512_110_190_592), "512.1 GB");
        assert_eq!(align_up(1, 2048), 2048);
        assert_eq!(align_down(4095, 2048), 2048);
    }
}
