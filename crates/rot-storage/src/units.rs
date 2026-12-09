//! Byte units and alignment helpers.

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * KIB;
pub const GIB: u64 = 1024 * MIB;

/// `512.1 GB / 476 GiB`: label size and binary size.
pub fn bytes_both(n: u64) -> String {
    format!(
        "{} / {}",
        rot_core::fmt::bytes_decimal(n),
        rot_core::fmt::bytes(n)
    )
}

pub fn align_up(x: u64, a: u64) -> u64 {
    x.div_ceil(a) * a
}

pub fn align_down(x: u64, a: u64) -> u64 {
    x / a * a
}

