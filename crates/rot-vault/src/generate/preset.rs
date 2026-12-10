use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::recipe::{
    Mode, Preset, Recipe, Repeats, Separator, SeparatorKind, SymbolSet, WordCase, WordList,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetRow {
    pub name: String,
    pub default: bool,
    pub mode: String,
    pub length: u32,
    pub use_lower: bool,
    pub use_upper: bool,
    pub use_digits: bool,
    pub use_symbols: bool,
    pub lower_min: u32,
    pub upper_min: u32,
    pub digits_min: u32,
    pub symbols_min: u32,
    pub symbol_set: String,
    pub custom: String,
    pub custom_min: u32,
    pub exclude_lookalike: bool,
    pub exclude: String,
    pub repeats: String,
    pub words: u32,
    pub separator_kind: String,
    pub separator: String,
    pub case: String,
    pub add_digits: u32,
    pub add_symbols: u32,
    pub word_list: String,
    pub pattern: String,
    pub permute: bool,
    pub avoid_trivial_pin: bool,
    pub groups: u32,
}

impl From<&PresetRow> for Preset {
    fn from(row: &PresetRow) -> Preset {
        let base = Recipe::default();
        let kind = SeparatorKind::from_id(&row.separator_kind).unwrap_or(SeparatorKind::Text);
        Preset {
            name: row.name.clone(),
            default: row.default,
            recipe: Recipe {
                mode: Mode::from_id(&row.mode).unwrap_or(base.mode),
                length: row.length,
                lower: row.lower_min,
                upper: row.upper_min,
                digits: row.digits_min,
                symbols: row.symbols_min,
                use_lower: row.use_lower,
                use_upper: row.use_upper,
                use_digits: row.use_digits,
                use_symbols: row.use_symbols,
                symbol_set: SymbolSet::from_id(&row.symbol_set).unwrap_or(base.symbol_set),
                custom: row.custom.clone(),
                custom_min: row.custom_min,
                exclude_lookalike: row.exclude_lookalike,
                exclude: row.exclude.clone(),
                repeats: Repeats::from_id(&row.repeats).unwrap_or(base.repeats),
                words: row.words,
                separator: Separator::from_parts(kind, &row.separator),
                case: WordCase::from_id(&row.case).unwrap_or(base.case),
                add_digits: row.add_digits,
                add_symbols: row.add_symbols,
                word_list: if row.word_list.is_empty() {
                    WordList::Builtin
                } else {
                    WordList::File(PathBuf::from(&row.word_list))
                },
                pattern: row.pattern.clone(),
                permute: row.permute,
                avoid_trivial_pin: row.avoid_trivial_pin,
                groups: row.groups,
            },
        }
    }
}

impl From<&Preset> for PresetRow {
    fn from(p: &Preset) -> PresetRow {
        let r = &p.recipe;
        PresetRow {
            name: p.name.clone(),
            default: p.default,
            mode: r.mode.id().into(),
            length: r.length,
            use_lower: r.use_lower,
            use_upper: r.use_upper,
            use_digits: r.use_digits,
            use_symbols: r.use_symbols,
            lower_min: r.lower,
            upper_min: r.upper,
            digits_min: r.digits,
            symbols_min: r.symbols,
            symbol_set: r.symbol_set.id().into(),
            custom: r.custom.clone(),
            custom_min: r.custom_min,
            exclude_lookalike: r.exclude_lookalike,
            exclude: r.exclude.clone(),
            repeats: r.repeats.id().into(),
            words: r.words,
            separator_kind: r.separator.kind().id().into(),
            separator: r.separator.text().into(),
            case: r.case.id().into(),
            add_digits: r.add_digits,
            add_symbols: r.add_symbols,
            word_list: r.word_list.path_text(),
            pattern: r.pattern.clone(),
            permute: r.permute,
            avoid_trivial_pin: r.avoid_trivial_pin,
            groups: r.groups,
        }
    }
}

pub fn presets_from_config(rows: &[PresetRow]) -> Vec<Preset> {
    rows.iter().map(Preset::from).collect()
}

pub fn presets_to_value(presets: &[Preset]) -> Result<toml::Value, String> {
    let rows: Vec<PresetRow> = presets.iter().map(PresetRow::from).collect();
    toml::Value::try_from(rows).map_err(|e| format!("Cannot store the presets: {e}"))
}

pub fn default_index(presets: &[Preset]) -> usize {
    presets.iter().position(|p| p.default).unwrap_or(0)
}
