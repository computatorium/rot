use std::sync::Arc;

use rot_ui::{ClipData, TEXT_MIMES};
use zeroize::Zeroizing;

const MANAGER_HINT_MIME: &str = "x-kde-passwordManagerHint";

pub fn secret(text: &str) -> ClipData {
    let held: Arc<Zeroizing<String>> = Arc::new(Zeroizing::new(text.to_string()));
    let mut data = ClipData::new();
    for mime in TEXT_MIMES {
        let held = held.clone();
        data = data.with(mime, move || Zeroizing::new(held.as_bytes().to_vec()));
    }
    data.with_bytes(MANAGER_HINT_MIME, b"secret".to_vec())
}
