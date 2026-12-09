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

/// Read a palette or scheme file, bounded by the configuration-file limit.
pub(crate) fn read_text(path: &std::path::Path) -> Result<String, ThemeError> {
    rot_sys::fsutil::read_capped(path, rot_sys::fsutil::READ_OPT_MAX).map_err(|e| ThemeError::Io {
        path: path.to_owned(),
        source: std::io::Error::other(e),
    })
}
