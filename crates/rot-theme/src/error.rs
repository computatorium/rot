use std::path::PathBuf;

use crate::color::ColorError;
use crate::tokens::Mode;

/// Errors from loading palettes/schemes and resolving tokens.
#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("palette TOML: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("scheme JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Color(#[from] ColorError),
    #[error("palette {palette:?} has no {mode} variant")]
    MissingVariant { palette: String, mode: Mode },
    #[error("{0}")]
    Invalid(String),
}
