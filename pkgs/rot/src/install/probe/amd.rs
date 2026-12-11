//! AMD GPUs of the first two GCN generations, which both the radeon and the amdgpu kernel drivers support.

pub const AMD_VENDOR: u16 = 0x1002;

/// (first ID, last ID, generation), from the PCI ID table of the kernel's amdgpu driver.
const LEGACY_GCN: &[(u16, u16, &str)] = &[
    (0x1304, 0x131d, "Sea Islands (Kaveri)"),
    (0x6600, 0x6631, "Southern Islands (Oland)"),
    (0x6640, 0x665f, "Sea Islands (Bonaire)"),
    (0x6660, 0x666f, "Southern Islands (Hainan)"),
    (0x6780, 0x679f, "Southern Islands (Tahiti)"),
    (0x67a0, 0x67be, "Sea Islands (Hawaii)"),
    (0x6800, 0x6819, "Southern Islands (Pitcairn)"),
    (0x6820, 0x683f, "Southern Islands (Cape Verde)"),
    (0x9830, 0x983f, "Sea Islands (Kabini)"),
    (0x9850, 0x985f, "Sea Islands (Mullins)"),
];

pub fn legacy_gcn(device_id: u16) -> Option<&'static str> {
    LEGACY_GCN
        .iter()
        .find(|(lo, hi, _)| (*lo..=*hi).contains(&device_id))
        .map(|(_, _, g)| *g)
}
