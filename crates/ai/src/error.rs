//! What can go wrong talking to an AI endpoint, in categories the UI explains differently.

use std::fmt;

/// A failed AI request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    /// The endpoint URL can't be used; the text says why.
    InvalidEndpoint(String),
    /// The endpoint could not be reached, or the connection broke.
    Network(String),
    /// The endpoint answered with an HTTP error other than an authentication or rate
    /// limit failure.
    Refused { status: u16, message: String },
    /// The endpoint is rate limiting requests. `retry_after` is the wait in seconds it
    /// asked for, if it named one.
    RateLimited {
        retry_after: Option<u64>,
        message: String,
    },
    /// The endpoint rejected the API key (401) or what the key may do (403).
    Auth { status: u16, message: String },
    /// The endpoint reported an error in the middle of a streamed reply.
    Failed(String),
    /// The reply could not be read as the format that was asked for.
    Malformed(String),
    /// The user cancelled the request.
    Cancelled,
}

impl fmt::Display for AiError {
    /// A one-line description for logs and error details. Never includes the API key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AiError::InvalidEndpoint(reason) => write!(f, "invalid endpoint: {reason}"),
            AiError::Network(reason) => write!(f, "network error: {reason}"),
            AiError::Refused { status, message } => write!(f, "HTTP {status}: {message}"),
            AiError::RateLimited { message, .. } => write!(f, "rate limited: {message}"),
            AiError::Auth { status, message } => write!(f, "HTTP {status}: {message}"),
            AiError::Failed(message) => write!(f, "the endpoint failed: {message}"),
            AiError::Malformed(reason) => write!(f, "malformed reply: {reason}"),
            AiError::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for AiError {}

/// A reply that can't be read, for `reason`.
pub(crate) fn malformed(reason: impl Into<String>) -> AiError {
    AiError::Malformed(reason.into())
}
