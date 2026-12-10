use data_encoding::BASE64;
use rot_core::locale::CivilDate;

const EPOCH_OFFSET: i64 = 62_135_596_800;

pub(crate) fn encode(unix: i64) -> String {
    BASE64.encode(&unix.saturating_add(EPOCH_OFFSET).to_le_bytes())
}

pub(crate) fn iso(unix: i64) -> String {
    let day = CivilDate::of_unix(unix, 0);
    let secs = unix.rem_euclid(86_400);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        day.year(),
        day.month(),
        day.day(),
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

pub(crate) fn decode(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.contains(['-', ':']) {
        return rot_core::fmt::parse_rfc3339(text);
    }
    let bytes = BASE64.decode(text.as_bytes()).ok()?;
    let secs = i64::from_le_bytes(bytes.try_into().ok()?);
    Some(secs.saturating_sub(EPOCH_OFFSET))
}
