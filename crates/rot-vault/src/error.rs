#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error(transparent)]
    Kdbx(#[from] rot_kdbx::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("no such entry")]
    NoEntry,
    #[error("no such folder: {0}")]
    NoGroup(String),
    #[error("{0}")]
    Invalid(String),
    #[error("a vault already exists at {0}")]
    Exists(String),
    #[error("{0}")]
    Network(String),
}

pub type Result<T> = std::result::Result<T, VaultError>;
