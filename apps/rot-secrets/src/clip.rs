use std::io;
use std::sync::Arc;

use rot_sys::secret::LockedBytes;
use rot_ui::{ClipData, TEXT_MIMES};
use zeroize::Zeroizing;

const MANAGER_HINT_MIME: &str = "x-kde-passwordManagerHint";

pub fn text(text: &str, secret: bool) -> io::Result<ClipData> {
    let held = Arc::new(LockedBytes::copy_of(text.as_bytes())?);
    let mut data = ClipData::new();
    for mime in TEXT_MIMES {
        let held = Arc::clone(&held);
        data = data.with(mime, move || Zeroizing::new(held.as_bytes().to_vec()));
    }
    Ok(if secret {
        data.with_bytes(MANAGER_HINT_MIME, &b"secret"[..])
    } else {
        data
    })
}
