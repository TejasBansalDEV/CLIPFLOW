//! One error type for the whole engine. Every failure carries a sentence a person can read,
//! an optional next step, and how the job system should treat it.
use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Bad input from the user. Never retried.
    Invalid,
    /// Will keep failing until something is changed.
    Permanent,
    /// Temporary (network, rate limit, busy). Retried with increasing delays.
    Retry,
    /// Blocked on something outside the job (no AI provider, low memory). Not a failure.
    Wait,
    /// A publish request may or may not have gone through. Never retried automatically.
    Unknown,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct Error {
    pub kind: Kind,
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
    pub detail: Option<String>,
    /// For Retry / Wait: preferred delay before trying again.
    pub after_secs: Option<i64>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: Kind, code: &str, message: impl Into<String>) -> Self {
        Self { kind, code: code.into(), message: message.into(), hint: None, detail: None, after_secs: None }
    }
    pub fn invalid(message: impl Into<String>) -> Self { Self::new(Kind::Invalid, "invalid_input", message) }
    pub fn permanent(code: &str, message: impl Into<String>) -> Self { Self::new(Kind::Permanent, code, message) }
    pub fn retry(code: &str, message: impl Into<String>) -> Self { Self::new(Kind::Retry, code, message) }
    pub fn wait(code: &str, message: impl Into<String>, secs: i64) -> Self {
        let mut e = Self::new(Kind::Wait, code, message);
        e.after_secs = Some(secs);
        e
    }
    pub fn unknown(code: &str, message: impl Into<String>) -> Self { Self::new(Kind::Unknown, code, message) }
    pub fn cancelled() -> Self { Self::new(Kind::Cancelled, "cancelled", "Cancelled") }
    pub fn not_found(what: &str) -> Self { Self::new(Kind::Invalid, "not_found", format!("That {what} no longer exists.")) }
    pub fn hint(mut self, h: impl Into<String>) -> Self { self.hint = Some(h.into()); self }
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        let d: String = d.into();
        self.detail = Some(crate::secrets::redact(&d.chars().take(4000).collect::<String>()));
        self
    }
    pub fn after(mut self, secs: i64) -> Self { self.after_secs = Some(secs); self }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{}", self.message) }
}
impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::permanent("database", "Clipflow could not read or save its data.")
            .hint("Check that the disk is not full. If this keeps happening, restore a backup in Settings.")
            .detail(e.to_string())
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        let full = e.raw_os_error() == Some(28) || e.raw_os_error() == Some(112);
        if full {
            return Error::permanent("disk_full", "The disk is full.")
                .hint("Free some space or move the media folder in Settings, then retry.").detail(e.to_string());
        }
        Error::permanent("file", "A file could not be read or written.").detail(e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::permanent("bad_data", "Clipflow received data it could not understand.").detail(e.to_string())
    }
}
impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // reqwest errors can include the full URL, which may carry a token.
        let e = e.without_url();
        let msg = if e.is_timeout() { "The service took too long to answer." }
            else if e.is_connect() { "Could not reach the service. Check the internet connection." }
            else { "The connection was interrupted." };
        Error::retry("network", msg).detail(format!("{e:?}"))
    }
}
