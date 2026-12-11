use rot_sys::cancel::CancelToken;
use rot_sys::http::HttpError;
pub use rot_sys::http::{IMAGE_MAX, JSON_MAX, Method, download, send};
use rot_sys::secret::Secret;

use crate::error::{PlexError, Result};

pub struct Request<'a>(rot_sys::http::Request<'a>);

impl<'a> Request<'a> {
    pub fn new(
        method: Method,
        url: &'a str,
        headers: &'a [(String, Secret)],
        cancel: &'a CancelToken,
    ) -> Request<'a> {
        Request(rot_sys::http::Request::new(method, url, headers, cancel).agent("rot-plex"))
    }

    pub fn within(self, timeout: std::time::Duration) -> Request<'a> {
        Request(self.0.within(timeout))
    }
}

impl From<HttpError> for PlexError {
    fn from(e: HttpError) -> PlexError {
        match e {
            HttpError::Tool(m) => PlexError::Tool(m),
            HttpError::Transport(m) => PlexError::Transport(m),
            HttpError::Unauthorized => PlexError::Unauthorized,
            HttpError::NotFound => PlexError::NotFound,
            HttpError::Status(c, w) => PlexError::Status(c, w),
            HttpError::Decode(m) => PlexError::Decode(m),
            HttpError::Disk(m) => PlexError::Disk(m),
            HttpError::Cancelled => PlexError::Cancelled,
        }
    }
}

pub fn json<T: serde::de::DeserializeOwned>(req: &Request<'_>, what: &'static str) -> Result<T> {
    let bytes = rot_sys::http::body(&req.0, what, JSON_MAX)?;
    serde_json::from_slice(&bytes).map_err(|e| PlexError::Decode(format!("{what}: {e}")))
}

pub fn send_request(req: &Request<'_>, what: &'static str) -> Result<()> {
    Ok(send(&req.0, what)?)
}

pub fn download_to(
    req: &Request<'_>,
    dest: &std::path::Path,
    max: u64,
    what: &'static str,
) -> Result<()> {
    Ok(download(&req.0, dest, max, what)?)
}
