#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a KeePass database")]
    BadSignature,
    #[error("unsupported KDBX version {0}.{1}")]
    UnsupportedVersion(u16, u16),
    #[error("Wrong password or key file")]
    WrongKey,
    #[error("corrupt database: {0}")]
    Corrupt(&'static str),
    #[error("{0} is larger than the limit Rot accepts")]
    TooLarge(&'static str),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("the vault file changed on disk")]
    ChangedOnDisk,
    #[error("the vault file changed on disk and needs a different key")]
    KeyChangedOnDisk,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("xml: {0}")]
    Xml(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn random_fill(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| Error::Io(std::io::Error::other(e.to_string())))
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    random_fill(&mut out)?;
    Ok(out)
}
