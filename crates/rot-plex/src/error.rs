use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlexError {
    #[error("curl is not available: {0}")]
    Tool(String),
    #[error("the request could not be made: {0}")]
    Transport(String),
    #[error("the server refused the sign-in; sign in again")]
    Unauthorized,
    #[error("the server has nothing at that address")]
    NotFound,
    #[error("the server answered {0} to {1}")]
    Status(u16, &'static str),
    #[error("the server sent an answer that is not understood: {0}")]
    Decode(String),
    #[error("the sign-in code expired")]
    PinExpired,
    #[error("no connection to {0} answered")]
    NoConnection(String),
    #[error("the secret store failed: {0}")]
    Secret(String),
    #[error("the file could not be written: {0}")]
    Disk(String),
    #[error("the transfer was cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, PlexError>;
