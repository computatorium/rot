pub mod charset;
pub mod passphrase;
pub mod pattern;
pub mod pin;
pub mod preset;
pub mod pronounce;
pub mod random;
pub mod recipe;
pub mod words;

use rot_sys::secret::Secret;

pub use preset::{PresetRow, default_index, presets_from_config, presets_to_value};
pub use recipe::{
    Generated, Mode, Preset, Rating, Recipe, Repeats, Separator, SeparatorKind, SymbolSet,
    WordCase, WordList, rating,
};

pub fn generate(r: &Recipe) -> Result<Generated, String> {
    let text = match r.mode {
        Mode::Characters => charset::generate(r)?,
        Mode::Passphrase => passphrase::generate(r)?,
        Mode::Pattern => pattern::generate(r)?,
        Mode::Pin => pin::generate(r)?,
        Mode::Pronounceable => pronounce::generate(r)?,
    };
    Ok(Generated {
        secret: Secret::new(text.to_string()),
        bits: entropy(r)?,
    })
}

pub fn entropy(r: &Recipe) -> Result<f64, String> {
    match r.mode {
        Mode::Characters => charset::entropy(r),
        Mode::Passphrase => passphrase::entropy(r),
        Mode::Pattern => pattern::entropy(r),
        Mode::Pin => pin::entropy(r),
        Mode::Pronounceable => pronounce::entropy(r),
    }
}
