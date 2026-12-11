//! NVIDIA driver eligibility by PCI device ID. NVIDIA assigns each GPU chip a block of
//! device IDs (GM10x, GP10x, TU10x, GA10x, AD10x, GB20x, ...); an ID outside these blocks
//! gets no driver offer.

pub const NVIDIA_VENDOR: u16 = 0x10de;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Maxwell, Pascal, Volta: closed kernel module only.
    Legacy(&'static str),
    /// Turing, Ampere, Ada, Hopper: open kernel modules recommended, closed module available.
    OpenCapable(&'static str),
    /// Blackwell and newer: open kernel modules only.
    OpenOnly(&'static str),
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Legacy(n) | Family::OpenCapable(n) | Family::OpenOnly(n) => n,
        }
    }
    pub fn allows_open(self) -> bool {
        !matches!(self, Family::Legacy(_))
    }
    pub fn allows_proprietary(self) -> bool {
        !matches!(self, Family::OpenOnly(_))
    }
}

/// (first ID, last ID, family).
const RANGES: &[(u16, u16, Family)] = &[
    (0x1340, 0x13ff, Family::Legacy("Maxwell")),
    (0x1400, 0x143f, Family::Legacy("Maxwell")),
    (0x17c0, 0x17ff, Family::Legacy("Maxwell")),
    (0x15f0, 0x15ff, Family::Legacy("Pascal")),
    (0x1b00, 0x1d7f, Family::Legacy("Pascal")),
    (0x1d80, 0x1dff, Family::Legacy("Volta")),
    (0x1e00, 0x1fff, Family::OpenCapable("Turing")),
    (0x2180, 0x21ff, Family::OpenCapable("Turing")),
    (0x2080, 0x20ff, Family::OpenCapable("Ampere")),
    (0x2200, 0x22ff, Family::OpenCapable("Ampere")),
    (0x2300, 0x233f, Family::OpenCapable("Hopper")),
    (0x2400, 0x25ff, Family::OpenCapable("Ampere")),
    (0x2680, 0x28ff, Family::OpenCapable("Ada Lovelace")),
    (0x2900, 0x2fff, Family::OpenOnly("Blackwell")),
];

pub fn family(device_id: u16) -> Option<Family> {
    RANGES
        .iter()
        .find(|(lo, hi, _)| (*lo..=*hi).contains(&device_id))
        .map(|(_, _, f)| *f)
}

#[cfg(test)]
mod tests {
    use super::{Family, family};

    #[test]
    fn generations() {
        assert_eq!(family(0x1c82), Some(Family::Legacy("Pascal")));
        assert_eq!(family(0x1f08), Some(Family::OpenCapable("Turing")));
        assert_eq!(family(0x2684), Some(Family::OpenCapable("Ada Lovelace")));
        assert_eq!(family(0x2b85), Some(Family::OpenOnly("Blackwell")));
        assert_eq!(family(0x1180), None);
    }
}
