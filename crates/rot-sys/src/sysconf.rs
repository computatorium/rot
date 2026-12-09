//! System configuration values.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

/// Clock ticks per second (`_SC_CLK_TCK`), the unit of `/proc/<pid>/stat`
/// times.
pub fn clock_ticks() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let n = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(n).ok().filter(|n| *n > 0).unwrap_or(100)
}

/// The memory page size in bytes.
pub fn page_size() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(n).ok().filter(|n| *n > 0).unwrap_or(4096)
}

#[cfg(test)]
mod tests {
    #[test]
    fn values_are_positive() {
        assert!(super::clock_ticks() > 0);
        assert!(super::page_size().is_power_of_two());
    }
}
