use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::common::tools;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub value: String,
    pub detail: String,
    /// Colours drawn before the detail (palettes and accents).
    pub swatch: Vec<(u8, u8, u8)>,
}

impl Entry {
    pub fn new(value: impl Into<String>, detail: impl Into<String>) -> Self {
        Entry {
            value: value.into(),
            detail: detail.into(),
            swatch: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Lists {
    pub locales: Vec<Entry>,
    /// Whether `locales` is the complete glibc list that free entry is validated against.
    pub locales_complete: bool,
    pub keymaps: Vec<Entry>,
    pub xkb_layouts: Vec<Entry>,
    pub xkb_variants: Vec<(String, Entry)>,
    pub xkb_complete: bool,
    pub timezones: Vec<Entry>,
}

const COMMON_LOCALES: &[(&str, &str)] = &[
    ("en_US.UTF-8", "English (United States)"),
    ("en_GB.UTF-8", "English (United Kingdom)"),
    ("en_AU.UTF-8", "English (Australia)"),
    ("en_CA.UTF-8", "English (Canada)"),
    ("en_IE.UTF-8", "English (Ireland)"),
    ("en_IN.UTF-8", "English (India)"),
    ("en_NZ.UTF-8", "English (New Zealand)"),
    ("C.UTF-8", "Neutral, UTF-8"),
    ("de_DE.UTF-8", "Deutsch (Deutschland)"),
    ("de_AT.UTF-8", "Deutsch (Österreich)"),
    ("de_CH.UTF-8", "Deutsch (Schweiz)"),
    ("fr_FR.UTF-8", "Français (France)"),
    ("fr_CA.UTF-8", "Français (Canada)"),
    ("fr_BE.UTF-8", "Français (Belgique)"),
    ("es_ES.UTF-8", "Español (España)"),
    ("es_MX.UTF-8", "Español (México)"),
    ("es_AR.UTF-8", "Español (Argentina)"),
    ("it_IT.UTF-8", "Italiano"),
    ("pt_PT.UTF-8", "Português (Portugal)"),
    ("pt_BR.UTF-8", "Português (Brasil)"),
    ("nl_NL.UTF-8", "Nederlands"),
    ("nl_BE.UTF-8", "Nederlands (België)"),
    ("sv_SE.UTF-8", "Svenska"),
    ("nb_NO.UTF-8", "Norsk bokmål"),
    ("da_DK.UTF-8", "Dansk"),
    ("fi_FI.UTF-8", "Suomi"),
    ("is_IS.UTF-8", "Íslenska"),
    ("pl_PL.UTF-8", "Polski"),
    ("cs_CZ.UTF-8", "Čeština"),
    ("sk_SK.UTF-8", "Slovenčina"),
    ("hu_HU.UTF-8", "Magyar"),
    ("ro_RO.UTF-8", "Română"),
    ("bg_BG.UTF-8", "Български"),
    ("el_GR.UTF-8", "Ελληνικά"),
    ("ru_RU.UTF-8", "Русский"),
    ("uk_UA.UTF-8", "Українська"),
    ("tr_TR.UTF-8", "Türkçe"),
    ("he_IL.UTF-8", "עברית"),
    ("ar_EG.UTF-8", "العربية (مصر)"),
    ("fa_IR.UTF-8", "فارسی"),
    ("hi_IN.UTF-8", "हिन्दी"),
    ("th_TH.UTF-8", "ไทย"),
    ("vi_VN.UTF-8", "Tiếng Việt"),
    ("id_ID.UTF-8", "Bahasa Indonesia"),
    ("ja_JP.UTF-8", "日本語"),
    ("ko_KR.UTF-8", "한국어"),
    ("zh_CN.UTF-8", "中文（中国）"),
    ("zh_TW.UTF-8", "中文（台灣）"),
    ("zh_HK.UTF-8", "中文（香港）"),
];

const COMMON_XKB: &[(&str, &str)] = &[
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("latam", "Spanish (Latin American)"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("br", "Portuguese (Brazil)"),
    ("ch", "German (Switzerland)"),
    ("at", "German (Austria)"),
    ("be", "Belgian"),
    ("nl", "Dutch"),
    ("se", "Swedish"),
    ("no", "Norwegian"),
    ("dk", "Danish"),
    ("fi", "Finnish"),
    ("is", "Icelandic"),
    ("pl", "Polish"),
    ("cz", "Czech"),
    ("sk", "Slovak"),
    ("hu", "Hungarian"),
    ("ro", "Romanian"),
    ("bg", "Bulgarian"),
    ("gr", "Greek"),
    ("ru", "Russian"),
    ("ua", "Ukrainian"),
    ("tr", "Turkish"),
    ("il", "Hebrew"),
    ("ara", "Arabic"),
    ("ir", "Persian"),
    ("in", "Indian"),
    ("th", "Thai"),
    ("vn", "Vietnamese"),
    ("jp", "Japanese"),
    ("kr", "Korean"),
    ("cn", "Chinese"),
    ("ca", "French (Canada)"),
];

const COMMON_KEYMAPS: &[&str] = &[
    "us",
    "uk",
    "de",
    "de-latin1",
    "fr",
    "fr-latin1",
    "es",
    "it",
    "pt-latin1",
    "br-abnt2",
    "sg",
    "fr_CH",
    "be-latin1",
    "nl",
    "sv-latin1",
    "no",
    "dk",
    "fi",
    "is-latin1",
    "pl",
    "cz",
    "sk-qwerty",
    "hu",
    "ro",
    "bg_bds-utf8",
    "gr",
    "ru",
    "ua",
    "trq",
    "il",
    "jp106",
    "dvorak",
    "colemak",
];

fn data_dirs(rel: &str) -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/run/current-system/sw/share").join(rel),
        PathBuf::from("/usr/share").join(rel),
    ];
    // Packaged tools sit in <prefix>/bin; their data in <prefix>/share.
    for tool in ["loadkeys", "setfont", "localedef"] {
        if let Some(p) = tools::find(tool)
            && let Some(prefix) = p.parent().and_then(Path::parent)
        {
            v.push(prefix.join("share").join(rel));
        }
    }
    v
}

impl Lists {
    pub fn load() -> Lists {
        let mut lists = Lists::default();
        lists.load_locales();
        lists.load_keymaps();
        lists.load_xkb();
        lists.load_timezones();
        lists
    }

    fn load_locales(&mut self) {
        let common: std::collections::BTreeMap<&str, &str> =
            COMMON_LOCALES.iter().copied().collect();
        for dir in data_dirs("i18n") {
            let Ok(text) = fs::read_to_string(dir.join("SUPPORTED")) else {
                continue;
            };
            let mut set = BTreeSet::new();
            for line in text.lines() {
                // "en_US.UTF-8/UTF-8 \"
                let name = line.split('/').next().unwrap_or("").trim();
                if !name.is_empty() && name.contains("UTF-8") {
                    set.insert(name.to_string());
                }
            }
            if !set.is_empty() {
                let mut v: Vec<Entry> = COMMON_LOCALES
                    .iter()
                    .filter(|(l, _)| set.contains(*l))
                    .map(|(l, d)| Entry::new(*l, *d))
                    .collect();
                v.extend(
                    set.iter()
                        .filter(|l| !common.contains_key(l.as_str()))
                        .map(|l| Entry::new(l.clone(), "")),
                );
                self.locales = v;
                self.locales_complete = true;
                return;
            }
        }
        self.locales = COMMON_LOCALES
            .iter()
            .map(|(l, d)| Entry::new(*l, *d))
            .collect();
    }

    fn load_keymaps(&mut self) {
        let mut set = BTreeSet::new();
        let mut dirs = vec![PathBuf::from("/etc/kbd/keymaps")];
        dirs.extend(data_dirs("keymaps"));
        for dir in dirs {
            collect_keymaps(&dir, &mut set, 0);
        }
        if set.is_empty() {
            set.extend(COMMON_KEYMAPS.iter().map(|s| s.to_string()));
        }
        let mut v: Vec<Entry> = COMMON_KEYMAPS
            .iter()
            .filter(|k| set.contains(**k))
            .map(|k| Entry::new(*k, "common"))
            .collect();
        v.extend(
            set.iter()
                .filter(|k| !COMMON_KEYMAPS.contains(&k.as_str()))
                .map(|k| Entry::new(k.clone(), "")),
        );
        self.keymaps = v;
    }

    fn load_xkb(&mut self) {
        let mut candidates = vec![
            PathBuf::from("/etc/X11/xkb/rules/evdev.lst"),
            PathBuf::from("/run/current-system/sw/share/X11/xkb/rules/evdev.lst"),
            PathBuf::from("/usr/share/X11/xkb/rules/evdev.lst"),
        ];
        if let Some(p) = std::env::var_os("XKB_CONFIG_ROOT") {
            candidates.insert(0, PathBuf::from(p).join("rules/evdev.lst"));
        }
        for path in candidates {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let mut section = "";
            let mut layouts = Vec::new();
            let mut variants = Vec::new();
            for line in text.lines() {
                if let Some(s) = line.strip_prefix("! ") {
                    section = match s.trim() {
                        "layout" => "layout",
                        "variant" => "variant",
                        _ => "",
                    };
                    continue;
                }
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let (name, desc) = match t.split_once(char::is_whitespace) {
                    Some((n, d)) => (n.trim(), d.trim()),
                    None => (t, ""),
                };
                match section {
                    "layout" => layouts.push(Entry::new(name, desc)),
                    "variant" => {
                        // "intl            us: English (US, intl., with dead keys)"
                        if let Some((layout, d)) = desc.split_once(':') {
                            variants.push((layout.trim().to_string(), Entry::new(name, d.trim())));
                        }
                    }
                    _ => {}
                }
            }
            if !layouts.is_empty() {
                self.xkb_layouts = layouts;
                self.xkb_variants = variants;
                self.xkb_complete = true;
                return;
            }
        }
        self.xkb_layouts = COMMON_XKB.iter().map(|(n, d)| Entry::new(*n, *d)).collect();
    }

    fn load_timezones(&mut self) {
        let root = Path::new("/etc/zoneinfo");
        let mut zones: Vec<Entry> = Vec::new();
        for tab in ["zone1970.tab", "zone.tab"] {
            let Ok(text) = fs::read_to_string(root.join(tab)) else {
                continue;
            };
            for line in text.lines() {
                if line.starts_with('#') {
                    continue;
                }
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 3 {
                    let tz = cols[2].trim();
                    let detail = cols.get(3).map(|s| s.trim()).unwrap_or("");
                    if crate::install::settings::valid_timezone_name(tz) {
                        zones.push(Entry::new(tz, detail));
                    }
                }
            }
            if !zones.is_empty() {
                break;
            }
        }
        if zones.is_empty() {
            let mut set = BTreeSet::new();
            collect_zones(root, root, &mut set, 0);
            zones = set.into_iter().map(|z| Entry::new(z, "")).collect();
        }
        zones.sort_by(|a, b| a.value.cmp(&b.value));
        zones.dedup_by(|a, b| a.value == b.value);
        zones.insert(0, Entry::new("UTC", "Coordinated Universal Time"));
        self.timezones = zones;
    }

    pub fn variants_for(&self, layout: &str) -> Vec<Entry> {
        let mut v = vec![Entry::new("", "Default variant")];
        v.extend(
            self.xkb_variants
                .iter()
                .filter(|(l, _)| l == layout)
                .map(|(_, e)| e.clone()),
        );
        v
    }

    pub fn locale_known(&self, l: &str) -> bool {
        !self.locales_complete || self.locales.iter().any(|e| e.value == l)
    }

    pub fn keymap_known(&self, k: &str) -> bool {
        self.keymaps.iter().any(|e| e.value == k)
    }

    pub fn xkb_known(&self, k: &str) -> bool {
        !self.xkb_complete || self.xkb_layouts.iter().any(|e| e.value == k)
    }

    pub fn timezone_known(&self, tz: &str) -> bool {
        tz == "UTC"
            || (crate::install::settings::valid_timezone_name(tz)
                && Path::new("/etc/zoneinfo").join(tz).is_file())
    }
}

fn collect_keymaps(dir: &Path, set: &mut BTreeSet<String>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if name != "include" {
                collect_keymaps(&p, set, depth + 1);
            }
            continue;
        }
        for suffix in [".map.gz", ".map.bz2", ".map.xz", ".map.zst", ".map"] {
            if let Some(stem) = name.strip_suffix(suffix) {
                if crate::install::settings::valid_keymap_name(stem) {
                    set.insert(stem.to_string());
                }
                break;
            }
        }
    }
}

fn collect_zones(root: &Path, dir: &Path, set: &mut BTreeSet<String>, depth: usize) {
    if depth > 3 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || ["posix", "right", "Etc", "SystemV"].contains(&name.as_str()) {
            continue;
        }
        if p.is_dir() {
            collect_zones(root, &p, set, depth + 1);
        } else if name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && let Ok(rel) = p.strip_prefix(root)
        {
            let rel = rel.to_string_lossy().into_owned();
            if rel.contains('/') && crate::install::settings::valid_timezone_name(&rel) {
                set.insert(rel);
            }
        }
    }
}
