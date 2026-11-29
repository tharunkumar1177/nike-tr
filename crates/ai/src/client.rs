//! An OpenAI-compatible chat client: the model list, whole replies, and streamed replies.
//! Every request can be cancelled, and the API key never appears in an error.

use std::error::Error as _;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderMap, RETRY_AFTER};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::error::malformed;
use crate::sse::EventStream;
use crate::{AiError, Endpoint};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Local models can take minutes before their first token.
const READ_TIMEOUT: Duration = Duration::from_secs(180);
/// The largest reply read; a chat reply is far smaller.
pub const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;
/// How much of an error body is kept for the user, in characters.
const MAX_ERROR_CHARS: usize = 500;
/// Low, so a review of the same design reads the same way twice.
const TEMPERATURE: f64 = 0.2;
const DONE: &str = "[DONE]";

/// Who wrote a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    /// An earlier reply of the model, sent back so it can correct it.
    Assistant,
}

impl Role {
    /// The role name the API expects.
    fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// One message of a chat request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

impl Message {
    /// Instructions for the model.
    pub fn system(content: impl Into<String>) -> Message {
        Message {
            role: Role::System,
            content: content.into(),
        }
    }

    /// The user's request, with the design data it is about.
    pub fn user(content: impl Into<String>) -> Message {
        Message {
            role: Role::User,
            content: content.into(),
        }
    }

    /// A reply the model gave earlier in the conversation.
    pub fn assistant(content: impl Into<String>) -> Message {
        Message {
            role: Role::Assistant,
            content: content.into(),
        }
    }
}

/// One chat completion request.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    /// Sent as `response_format` when set, to ask for JSON of a given shape.
    pub response_format: Option<Value>,
}

impl ChatRequest {
    /// The JSON body of the request.
    fn body(&self, stream: bool) -> Value {
        let messages: Vec<Value> = self
            .messages
            .iter()
            .map(|message| json!({ "role": message.role.as_str(), "content": message.content }))
            .collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "temperature": TEMPERATURE,
            "stream": stream,
        });
        if let Some(format) = &self.response_format {
            body["response_format"] = format.clone();
        }
        body
    }
}

/// A client for one endpoint, with the API key if it needs one.
pub struct Client {
    http: reqwest::Client,
    endpoint: Endpoint,
    key: Option<String>,
}

impl Client {
    /// A client for `endpoint`. An empty key sends no `Authorization` header, which local
    /// servers such as Ollama and LM Studio accept. Redirects are not followed, so the key
    /// goes only to the endpoint the user named.
    pub fn new(
        endpoint: Endpoint,
        key: Option<String>,
        user_agent: &str,
    ) -> Result<Client, AiError> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(user_agent)
            .build()
            .map_err(network)?;
        let key = key.filter(|key| !key.is_empty());
        Ok(Client {
            http,
            endpoint,
            key,
        })
    }

    /// The endpoint this client talks to.
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// The ids of the models the endpoint serves, sorted.
    pub async fn models(&self, cancel: &CancellationToken) -> Result<Vec<String>, AiError> {
        let request = self.http.get(self.endpoint.join("models"));
        let response = self.send(request, cancel).await?;
        let body = read_body(response, cancel).await?;
        let value: Value = serde_json::from_slice(&body)
            .map_err(|error| malformed(format!("The model list is not JSON: {error}.")))?;
        let Some(data) = value.get("data").and_then(Value::as_array) else {
            return Err(malformed("The model list has no data array."));
        };
        let mut ids: Vec<String> = data
            .iter()
            .filter_map(|model| model.get("id")?.as_str())
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// The model's whole reply to `request`.
    pub async fn complete(
        &self,
        request: &ChatRequest,
        cancel: &CancellationToken,
    ) -> Result<String, AiError> {
        let response = self.post_chat(request, false, cancel).await?;
        let body = read_body(response, cancel).await?;
        reply_text(&body)
    }

    /// The model's reply to `request`, passing each piece of text to `on_text` as it
    /// arrives. A server that ignores streaming and sends the whole reply at once is read
    /// the same way, with one piece.
    pub async fn stream(
        &self,
        request: &ChatRequest,
        cancel: &CancellationToken,
        mut on_text: impl FnMut(&str),
    ) -> Result<String, AiError> {
        let mut response = self.post_chat(request, true, cancel).await?;
        if is_json(response.headers()) {
            let body = read_body(response, cancel).await?;
            let text = reply_text(&body)?;
            on_text(&text);
            return Ok(text);
        }
        let mut events = EventStream::default();
        let mut text = String::new();
        loop {
            let chunk = tokio::select! {
                chunk = response.chunk() => chunk.map_err(network)?,
                () = cancel.cancelled() => return Err(AiError::Cancelled),
            };
            let finished = chunk.is_none();
            let payloads = match chunk {
                Some(bytes) => events.push(&bytes),
                None => events.finish().into_iter().collect(),
            };
            for payload in payloads {
                if payload.trim() == DONE {
                    return Ok(text);
                }
                let Some(delta) = stream_delta(&payload)? else {
                    continue;
                };
                if text.len() + delta.len() > MAX_REPLY_BYTES {
                    return Err(too_large());
                }
                on_text(&delta);
                text.push_str(&delta);
            }
            if finished {
                break;
            }
        }
        if text.is_empty() {
            return Err(malformed("The reply ended before any text arrived."));
        }
        Ok(text)
    }

    /// Posts `request` to the chat completions path.
    async fn post_chat(
        &self,
        request: &ChatRequest,
        stream: bool,
        cancel: &CancellationToken,
    ) -> Result<Response, AiError> {
        let body = request.body(stream).to_string();
        let builder = self
            .http
            .post(self.endpoint.join("chat/completions"))
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        self.send(builder, cancel).await
    }

    /// Sends `request` with the key, and turns an HTTP error status into its category.
    async fn send(
        &self,
        request: RequestBuilder,
        cancel: &CancellationToken,
    ) -> Result<Response, AiError> {
        let request = match &self.key {
            Some(key) => request.bearer_auth(key),
            None => request,
        };
        let response = tokio::select! {
            response = request.send() => response.map_err(network)?,
            () = cancel.cancelled() => return Err(AiError::Cancelled),
        };
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let retry_after = retry_after(response.headers());
        let body = match read_body(response, cancel).await {
            Ok(body) => body,
            Err(AiError::Cancelled) => return Err(AiError::Cancelled),
            Err(_) => Vec::new(),
        };
        let message = self.redact(&error_message(&body, status));
        Err(status_error(status, retry_after, message))
    }

    /// `text` with any copy of the API key masked, since some servers echo it back.
    fn redact(&self, text: &str) -> String {
        match &self.key {
            Some(key) => text.replace(key.as_str(), "***"),
            None => text.to_owned(),
        }
    }
}

/// Reads a whole body, refusing one larger than [`MAX_REPLY_BYTES`].
async fn read_body(mut reply: Response, cancel: &CancellationToken) -> Result<Vec<u8>, AiError> {
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            chunk = reply.chunk() => chunk.map_err(network)?,
            () = cancel.cancelled() => return Err(AiError::Cancelled),
        };
        let Some(chunk) = chunk else {
            return Ok(body);
        };
        if body.len() + chunk.len() > MAX_REPLY_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
}

/// Whether the response is a plain JSON body rather than an event stream.
fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"))
}

/// The message text of a whole chat completion.
fn reply_text(body: &[u8]) -> Result<String, AiError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|error| malformed(format!("The reply is not JSON: {error}.")))?;
    match value.pointer("/choices/0/message/content") {
        Some(Value::String(text)) => Ok(text.clone()),
        _ => Err(malformed("The reply has no message text.")),
    }
}

/// The text one streamed event adds, or the error it reports.
fn stream_delta(payload: &str) -> Result<Option<String>, AiError> {
    let value: Value = serde_json::from_str(payload)
        .map_err(|error| malformed(format!("A streamed event is not JSON: {error}.")))?;
    if let Some(error) = value.get("error") {
        return Err(AiError::Failed(error_text(error)));
    }
    match value.pointer("/choices/0/delta/content") {
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.clone())),
        _ => Ok(None),
    }
}

/// The message of an `error` value, which is an object with a message or a bare string.
fn error_text(error: &Value) -> String {
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str());
    message.unwrap_or("no reason given").to_owned()
}

/// What an error body says, shortened, or the status's reason when it says nothing.
fn error_message(body: &[u8], status: StatusCode) -> String {
    let text = match serde_json::from_slice::<Value>(body) {
        Ok(value) => error_text(value.get("error").unwrap_or(&value)),
        Err(_) => String::from_utf8_lossy(body).trim().to_owned(),
    };
    let text: String = text.chars().take(MAX_ERROR_CHARS).collect();
    if text.is_empty() || text == "no reason given" {
        return status
            .canonical_reason()
            .unwrap_or("no reason given")
            .to_owned();
    }
    text
}

/// The wait in seconds a `Retry-After` header asks for. A date is not used.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?;
    value.trim().parse().ok()
}

/// The category of an HTTP error status.
fn status_error(status: StatusCode, retry_after: Option<u64>, message: String) -> AiError {
    let code = status.as_u16();
    match code {
        401 | 403 => AiError::Auth {
            status: code,
            message,
        },
        429 => AiError::RateLimited {
            retry_after,
            message,
        },
        _ => AiError::Refused {
            status: code,
            message,
        },
    }
}

/// A connection failure, with every cause, such as a refused connection or a timeout.
fn network(error: reqwest::Error) -> AiError {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    AiError::Network(text)
}

/// A reply over the size limit.
fn too_large() -> AiError {
    malformed("The reply is larger than 4 MiB.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_bodies_carry_the_model_messages_and_format() {
        let request = ChatRequest {
            model: "small".to_owned(),
            messages: vec![
                Message::system("Be brief."),
                Message::user("Hi"),
                Message::assistant("Hello."),
            ],
            response_format: Some(json!({ "type": "json_object" })),
        };
        let body = request.body(true);
        assert_eq!(body["model"], "small");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "Hi");
        assert_eq!(body["messages"][2]["role"], "assistant");
        assert_eq!(body["response_format"]["type"], "json_object");
        let plain = ChatRequest {
            response_format: None,
            ..request
        };
        assert!(plain.body(false).get("response_format").is_none());
    }

    #[test]
    fn error_bodies_are_read_in_every_common_shape() {
        let openai = br#"{"error":{"message":"Invalid model","type":"invalid_request"}}"#;
        assert_eq!(
            error_message(openai, StatusCode::NOT_FOUND),
            "Invalid model"
        );
        let ollama = br#"{"error":"model 'x' not found"}"#;
        assert_eq!(
            error_message(ollama, StatusCode::NOT_FOUND),
            "model 'x' not found"
        );
        let text = error_message(b" upstream down ", StatusCode::BAD_GATEWAY);
        assert_eq!(text, "upstream down");
        let empty = error_message(b"", StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(empty, "Service Unavailable");
    }

    #[test]
    fn statuses_map_to_their_categories() {
        let auth = status_error(StatusCode::UNAUTHORIZED, None, "bad key".to_owned());
        assert_eq!(
            auth,
            AiError::Auth {
                status: 401,
                message: "bad key".to_owned(),
            }
        );
        let limited = status_error(StatusCode::TOO_MANY_REQUESTS, Some(7), String::new());
        let AiError::RateLimited { retry_after, .. } = limited else {
            panic!("expected a rate limit");
        };
        assert_eq!(retry_after, Some(7));
        let missing = status_error(StatusCode::NOT_FOUND, None, String::new());
        let AiError::Refused { status, .. } = missing else {
            panic!("expected a refusal");
        };
        assert_eq!(status, 404);
    }

    #[test]
    fn streamed_events_yield_text_or_their_error() {
        let chunk = r#"{"choices":[{"index":0,"delta":{"content":"Hel"}}]}"#;
        assert_eq!(stream_delta(chunk).unwrap().as_deref(), Some("Hel"));
        let role_only = r#"{"choices":[{"index":0,"delta":{"role":"assistant"}}]}"#;
        assert_eq!(stream_delta(role_only).unwrap(), None);
        let failed = stream_delta(r#"{"error":{"message":"overloaded"}}"#);
        assert_eq!(failed, Err(AiError::Failed("overloaded".to_owned())));
    }
}
