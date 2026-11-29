//! The AI endpoint URL: validated, normalized, and joined with API paths.

use std::net::IpAddr;

use reqwest::Url;

use crate::AiError;

/// The path a user may paste by mistake after the API base.
const CHAT_PATH: &str = "/chat/completions";

/// A validated base URL of an OpenAI-compatible API, such as `https://api.openai.com/v1`.
/// It is also the name the API key and the user's consent are stored under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    base: String,
}

impl Endpoint {
    /// Parses and normalizes `text`. HTTPS is required, except for a server on this
    /// computer, which may use plain HTTP. A trailing slash or `/chat/completions` is
    /// dropped, and credentials, queries, and fragments are refused.
    pub fn parse(text: &str) -> Result<Endpoint, AiError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(invalid("Enter the endpoint URL."));
        }
        let Ok(url) = Url::parse(text) else {
            return Err(invalid("The endpoint is not a valid URL."));
        };
        match url.scheme() {
            "https" => {}
            "http" if is_loopback(&url) => {}
            "http" => {
                let reason = "Use https:// for an endpoint on another computer.";
                return Err(invalid(reason));
            }
            _ => return Err(invalid("The endpoint must start with https://.")),
        }
        if !url.username().is_empty() || url.password().is_some() {
            let reason = "Enter the API key in the key field, not in the URL.";
            return Err(invalid(reason));
        }
        if url.query().is_some() || url.fragment().is_some() {
            let reason = "The endpoint URL can't have a query or a fragment.";
            return Err(invalid(reason));
        }
        let mut base = url.as_str().trim_end_matches('/');
        if let Some(stripped) = base.strip_suffix(CHAT_PATH) {
            base = stripped;
        }
        Ok(Endpoint {
            base: base.to_owned(),
        })
    }

    /// The normalized base URL.
    pub fn as_str(&self) -> &str {
        &self.base
    }

    /// The URL of the API path `path`, such as `chat/completions`.
    pub fn join(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }
}

/// An endpoint error with a reason the user can act on.
fn invalid(reason: &str) -> AiError {
    AiError::InvalidEndpoint(reason.to_owned())
}

/// Whether `url` names this computer, by `localhost` or a loopback address.
fn is_loopback(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The normalized form of `text`, which must parse.
    fn base(text: &str) -> String {
        Endpoint::parse(text).unwrap().as_str().to_owned()
    }

    /// The reason `text` is refused.
    fn refusal(text: &str) -> String {
        match Endpoint::parse(text) {
            Err(AiError::InvalidEndpoint(reason)) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn endpoints_are_normalized() {
        assert_eq!(
            base(" https://API.example.com/v1/ "),
            "https://api.example.com/v1"
        );
        assert_eq!(
            base("https://api.example.com/v1/chat/completions"),
            "https://api.example.com/v1"
        );
        assert_eq!(base("https://api.example.com"), "https://api.example.com");
        let endpoint = Endpoint::parse("http://localhost:11434/v1").unwrap();
        let url = endpoint.join("models");
        assert_eq!(url, "http://localhost:11434/v1/models");
    }

    #[test]
    fn plain_http_is_allowed_only_on_this_computer() {
        assert_eq!(base("http://127.0.0.1:1234"), "http://127.0.0.1:1234");
        assert_eq!(base("http://[::1]:8080/v1"), "http://[::1]:8080/v1");
        assert_eq!(
            refusal("http://192.168.1.20:11434/v1"),
            "Use https:// for an endpoint on another computer."
        );
        assert_eq!(
            refusal("ftp://example.com"),
            "The endpoint must start with https://."
        );
    }

    #[test]
    fn credentials_queries_and_garbage_are_refused() {
        assert_eq!(refusal("  "), "Enter the endpoint URL.");
        assert_eq!(refusal("not a url"), "The endpoint is not a valid URL.");
        assert_eq!(
            refusal("https://user:secret@example.com/v1"),
            "Enter the API key in the key field, not in the URL."
        );
        assert_eq!(
            refusal("https://example.com/v1?key=1"),
            "The endpoint URL can't have a query or a fragment."
        );
    }
}
