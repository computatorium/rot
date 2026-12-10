use std::path::PathBuf;

use rot_sys::secret::Secret;

macro_rules! choices {
    ($name:ident { $($variant:ident => ($id:literal, $label:literal)),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn id(self) -> &'static str {
                match self {
                    $($name::$variant => $id),+
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $($name::$variant => $label),+
                }
            }

            pub fn from_id(id: &str) -> Option<$name> {
                match id {
                    $($id => Some($name::$variant),)+
                    _ => None,
                }
            }

            pub fn index(self) -> usize {
                $name::ALL.iter().position(|c| *c == self).unwrap_or(0)
            }
        }
    };
}

choices!(Mode {
    Characters => ("characters", "Characters"),
    Passphrase => ("passphrase", "Passphrase"),
    Pattern => ("pattern", "Pattern"),
    Pin => ("pin", "PIN"),
    Pronounceable => ("pronounceable", "Typable"),
});

choices!(SymbolSet {
    Common => ("common", "Common (!@#$%^&*)"),
    Ascii => ("ascii", "All punctuation"),
    Safe => ("safe", "Safe (-_.~)"),
    None => ("none", "None"),
});

choices!(Repeats {
    Allow => ("allow", "Allow repeats"),
    NoAdjacent => ("no_adjacent", "No adjacent repeats"),
    Never => ("never", "Never repeat a character"),
});

choices!(WordCase {
    Lower => ("lower", "lower case"),
    Upper => ("upper", "UPPER CASE"),
    Title => ("title", "Title Case"),
    Random => ("random", "Random"),
});

choices!(SeparatorKind {
    Text => ("text", "Text"),
    Digit => ("digit", "Random digit"),
    Symbol => ("symbol", "Random symbol"),
    DigitOrSymbol => ("mixed", "Random digit or symbol"),
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Separator {
    Text(String),
    Digit,
    Symbol,
    DigitOrSymbol,
}

impl Separator {
    pub fn kind(&self) -> SeparatorKind {
        match self {
            Separator::Text(_) => SeparatorKind::Text,
            Separator::Digit => SeparatorKind::Digit,
            Separator::Symbol => SeparatorKind::Symbol,
            Separator::DigitOrSymbol => SeparatorKind::DigitOrSymbol,
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Separator::Text(t) => t,
            _ => "",
        }
    }

    pub fn from_parts(kind: SeparatorKind, text: &str) -> Separator {
        match kind {
            SeparatorKind::Text => Separator::Text(text.to_string()),
            SeparatorKind::Digit => Separator::Digit,
            SeparatorKind::Symbol => Separator::Symbol,
            SeparatorKind::DigitOrSymbol => Separator::DigitOrSymbol,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WordList {
    Builtin,
    File(PathBuf),
}

impl WordList {
    pub fn from_path(text: &str) -> WordList {
        if text.is_empty() {
            WordList::Builtin
        } else {
            WordList::File(PathBuf::from(text))
        }
    }

    pub fn path_text(&self) -> String {
        match self {
            WordList::Builtin => String::new(),
            WordList::File(p) => p.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub mode: Mode,
    pub length: u32,
    pub lower: u32,
    pub upper: u32,
    pub digits: u32,
    pub symbols: u32,
    pub use_lower: bool,
    pub use_upper: bool,
    pub use_digits: bool,
    pub use_symbols: bool,
    pub symbol_set: SymbolSet,
    pub custom: String,
    pub custom_min: u32,
    pub exclude_lookalike: bool,
    pub exclude: String,
    pub repeats: Repeats,
    pub words: u32,
    pub separator: Separator,
    pub case: WordCase,
    pub add_digits: u32,
    pub add_symbols: u32,
    pub word_list: WordList,
    pub pattern: String,
    pub permute: bool,
    pub avoid_trivial_pin: bool,
    pub groups: u32,
}

impl Default for Recipe {
    fn default() -> Recipe {
        Recipe {
            mode: Mode::Characters,
            length: 24,
            lower: 1,
            upper: 1,
            digits: 1,
            symbols: 1,
            use_lower: true,
            use_upper: true,
            use_digits: true,
            use_symbols: true,
            symbol_set: SymbolSet::Common,
            custom: String::new(),
            custom_min: 0,
            exclude_lookalike: false,
            exclude: String::new(),
            repeats: Repeats::Allow,
            words: 5,
            separator: Separator::Text("-".into()),
            case: WordCase::Title,
            add_digits: 0,
            add_symbols: 0,
            word_list: WordList::Builtin,
            pattern: "uullddss{8}".into(),
            permute: false,
            avoid_trivial_pin: true,
            groups: 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    pub default: bool,
    pub recipe: Recipe,
}

pub struct Generated {
    pub secret: Secret,
    pub bits: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rating {
    Weak,
    Fair,
    Strong,
    VeryStrong,
}

impl Rating {
    pub fn label(self) -> &'static str {
        match self {
            Rating::Weak => "Weak",
            Rating::Fair => "Fair",
            Rating::Strong => "Strong",
            Rating::VeryStrong => "Very strong",
        }
    }
}

const METER_BITS: f64 = 128.0;
const FAIR_BITS: f64 = 50.0;
const STRONG_BITS: f64 = 80.0;
const VERY_STRONG_BITS: f64 = 110.0;

pub fn rating(bits: f64) -> (f32, Rating) {
    let level = if bits >= VERY_STRONG_BITS {
        Rating::VeryStrong
    } else if bits >= STRONG_BITS {
        Rating::Strong
    } else if bits >= FAIR_BITS {
        Rating::Fair
    } else {
        Rating::Weak
    };
    ((bits / METER_BITS).clamp(0.0, 1.0) as f32, level)
}
