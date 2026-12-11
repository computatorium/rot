use rot_sys::process::run_tool;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub system_locale: Vec<String>,
    pub keymap: String,
    pub layout: String,
    pub model: String,
    pub variant: String,
    pub options: String,
}

impl Status {
    pub fn language(&self) -> String {
        self.system_locale
            .iter()
            .find_map(|a| a.strip_prefix("LANG="))
            .unwrap_or_default()
            .to_string()
    }
}

fn is_assignment(text: &str) -> bool {
    text.split_once('=').is_some_and(|(k, _)| {
        !k.is_empty() && k.chars().all(|c| c.is_ascii_uppercase() || c == '_')
    })
}

pub fn parse_status(text: &str) -> Status {
    let mut st = Status::default();
    let mut in_locale = false;
    for l in text.lines() {
        let l = l.trim();
        if let Some(v) = l.strip_prefix("System Locale:") {
            in_locale = true;
            let v = v.trim();
            if is_assignment(v) {
                st.system_locale.push(v.to_string());
            }
            continue;
        }
        if in_locale && is_assignment(l) {
            st.system_locale.push(l.to_string());
            continue;
        }
        in_locale = false;
        if let Some(v) = l.strip_prefix("VC Keymap:") {
            st.keymap = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("X11 Layout:") {
            st.layout = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("X11 Model:") {
            st.model = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("X11 Variant:") {
            st.variant = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("X11 Options:") {
            st.options = v.trim().to_string();
        }
    }
    st
}

pub fn status() -> Result<Status, String> {
    run_tool("localectl", &["status"]).map(|t| parse_status(&t))
}

pub fn unset(value: &str) -> &str {
    if matches!(value, "n/a" | "(unset)") {
        ""
    } else {
        value
    }
}
