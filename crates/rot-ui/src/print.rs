use crate::dialog::{ButtonRole, DialogBody, DialogButton, DialogResult, DialogSpec};

pub const PRINT_CANCEL: u32 = 0;
pub const PRINT_OK: u32 = 1;

const KEY_PAGES: &str = "pages";
const KEY_COPIES: &str = "copies";
const MAX_COPIES: f64 = 99.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintJob {
    pub pages: String,
    pub copies: u32,
}

impl PrintJob {
    pub fn from_result(result: &DialogResult) -> PrintJob {
        PrintJob {
            pages: result
                .text(KEY_PAGES)
                .unwrap_or_default()
                .trim()
                .to_string(),
            copies: result
                .number(KEY_COPIES)
                .map_or(1, |n| n.clamp(1.0, MAX_COPIES) as u32),
        }
    }
}

pub fn print_dialog(with_pages: bool) -> DialogSpec {
    let hint = if with_pages {
        "Leave the pages empty to print everything, or enter 1-3,5."
    } else {
        "The document is sent to the default printer."
    };
    let mut spec = DialogSpec::new("Print", DialogBody::Text(hint.into()));
    if with_pages {
        spec = spec.text_field(KEY_PAGES, "Pages", "");
    }
    spec.number_field(KEY_COPIES, "Copies", 1.0..=MAX_COPIES, 1.0)
        .button(DialogButton::new(
            PRINT_CANCEL,
            "Cancel",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(PRINT_OK, "Print", ButtonRole::Primary))
}
