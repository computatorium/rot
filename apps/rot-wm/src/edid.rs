//! Monitor identity from EDID (base block only): manufacturer PNP id,
//! monitor name and serial descriptors. Pure; used to name outputs in
//! `wl_output`/wlr-output-management ("Dell Inc. U2720Q" instead of the
//! connector) without a C dependency.

/// Make, model and serial as far as the EDID tells them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub make: String,
    pub model: String,
    pub serial: String,
}

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];

/// Parse the 128-byte base block; `None` if it is not an EDID.
pub fn parse(edid: &[u8]) -> Option<Identity> {
    let b: &[u8; 128] = edid.first_chunk()?;
    if b[..8] != HEADER {
        return None;
    }
    let id = u16::from_be_bytes([b[8], b[9]]);
    let letter = |shift: u16| {
        let v = ((id >> shift) & 0x1f) as u8;
        (1..=26).contains(&v).then(|| char::from(b'A' + v - 1))
    };
    let pnp: String = [letter(10), letter(5), letter(0)]
        .into_iter()
        .collect::<Option<String>>()
        .unwrap_or_default();
    let mut out = Identity {
        make: vendor_name(&pnp).map_or(pnp, str::to_string),
        ..Identity::default()
    };
    // Four 18-byte descriptors; display descriptors start with 0 0 0 tag.
    for d in b[54..126].as_chunks::<18>().0 {
        if d[..3] != [0, 0, 0] {
            continue;
        }
        let text = || {
            let raw = &d[5..18];
            let line = raw.split(|&c| c == b'\n').next().unwrap_or_default();
            String::from_utf8_lossy(line).trim().to_string()
        };
        match d[3] {
            0xfc => out.model = text(),
            0xff => out.serial = text(),
            _ => {}
        }
    }
    if out.serial.is_empty() {
        let s = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
        if s != 0 {
            out.serial = s.to_string();
        }
    }
    Some(out)
}

/// Full names of common display vendors (others keep their PNP id).
fn vendor_name(pnp: &str) -> Option<&'static str> {
    Some(match pnp {
        "ACR" => "Acer",
        "AOC" => "AOC",
        "APP" => "Apple",
        "AUO" => "AU Optronics",
        "BNQ" => "BenQ",
        "BOE" => "BOE",
        "CMN" => "Chimei Innolux",
        "DEL" => "Dell Inc.",
        "ENC" => "Eizo",
        "GSM" => "LG Electronics",
        "HWP" => "HP",
        "IVM" => "Iiyama",
        "LEN" => "Lenovo",
        "LGD" => "LG Display",
        "MSI" => "MSI",
        "NEC" => "NEC",
        "PHL" => "Philips",
        "RHT" => "Red Hat",
        "SAM" => "Samsung",
        "SDC" => "Samsung Display",
        "SHP" => "Sharp",
        "SNY" => "Sony",
        "VSC" => "ViewSonic",
        _ => return None,
    })
}

