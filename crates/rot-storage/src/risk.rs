use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Risk {
    OtherBootLoaders {
        esp: String,
        systems: Vec<String>,
    },

    #[serde(rename = "bitlocker")]
    BitLocker {
        volumes: Vec<String>,
    },
}

fn list(v: &[String]) -> String {
    match v {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn quoted(v: &[String]) -> String {
    v.iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Risk {
    pub fn describe(&self) -> String {
        match self {
            Risk::OtherBootLoaders { esp, systems } => format!(
                "The EFI system partition {esp} starts {}. Erasing it deletes their boot loaders: a system that is installed on another disk no longer starts until its boot loader is repaired from that system's own installation medium.",
                list(systems)
            ),
            Risk::BitLocker { volumes } => format!(
                "{} {} encrypted with BitLocker. Rot's boot menu comes first at start-up and starts Windows itself, so Windows asks for the BitLocker recovery key at its next start. Have the 48-digit recovery key at hand (aka.ms/myrecoverykey, or the copy printed or saved when BitLocker was turned on) before you continue.",
                list(volumes),
                if volumes.len() == 1 { "is" } else { "are" }
            ),
        }
    }

    pub fn word(&self) -> &'static str {
        match self {
            Risk::OtherBootLoaders { .. } => "remove boot loaders",
            Risk::BitLocker { .. } => "I have the recovery key",
        }
    }

    pub fn toml(&self) -> String {
        match self {
            Risk::OtherBootLoaders { esp, systems } => format!(
                "{{ kind = \"other-boot-loaders\", esp = {esp:?}, systems = [{}] }}",
                quoted(systems)
            ),
            Risk::BitLocker { volumes } => format!(
                "{{ kind = \"bitlocker\", volumes = [{}] }}",
                quoted(volumes)
            ),
        }
    }
}

pub fn phrase(risks: &[Risk]) -> Option<String> {
    let mut words: Vec<&str> = risks.iter().map(Risk::word).collect();
    words.dedup();
    (!words.is_empty()).then(|| words.join(" and "))
}

pub fn unaccepted(risks: &[Risk]) -> String {
    let mut s = "This needs your explicit confirmation:".to_string();
    for r in risks {
        s.push_str(&format!("\n- {}", r.describe()));
    }
    s.push_str(&format!(
        "\nTo go ahead in an unattended installation, add this line under [storage] in the configuration: accept = [{}]",
        risks.iter().map(Risk::toml).collect::<Vec<_>>().join(", ")
    ));
    s
}

pub fn missing(found: Vec<Risk>, accepted: &[Risk]) -> Result<Vec<Risk>, Vec<Risk>> {
    let open: Vec<Risk> = found
        .iter()
        .filter(|r| !accepted.contains(r))
        .cloned()
        .collect();
    if open.is_empty() {
        Ok(found)
    } else {
        Err(open)
    }
}
