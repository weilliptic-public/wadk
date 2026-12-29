//! Error types specific to this crate. Most fallible APIs return
//! [`anyhow::Error`]; these are the errors callers may want to match on.

use thiserror::Error;

/// A string could not be parsed as an [`AppletId`](crate::wallet::applet::AppletId).
#[derive(Debug, Error)]
#[error("invalid applet id: {}", self.msg)]
pub struct InvalidAppletIdError {
    msg: String,
}

impl InvalidAppletIdError {
    pub(crate) fn new(msg: String) -> Self {
        Self { msg }
    }
}

/// A streaming response failed part-way through, e.g. the connection dropped.
/// Yielded by [`ByteStream`](crate::wallet::streaming::ByteStream).
#[derive(Debug, Error)]
#[error("streaming response failed: {0}")]
pub struct StreamError(#[source] pub(crate) reqwest::Error);
