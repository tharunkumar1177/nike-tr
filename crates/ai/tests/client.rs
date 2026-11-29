//! The AI client against a real HTTP server on the loopback interface, speaking the
//! OpenAI-compatible protocol the way hosted and local servers do: whole replies, event
//! streams, error statuses, and a stalled connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tron_ai::{AiError, ChatRequest, Client, DesignContext, Endpoint, FindingSeverity, Message};

const KEY: &str = "sk-test-0123456789";

/// One request as the server received it.
#[derive(Debug, Clone)]
struct Received {
    path: String,
    authorization: Option<String>,
    body: String,
}

impl Received {
    /// The request body as JSON.
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

/// What the server sends for one request: the status line and headers, then the body in
/// pieces with a pause between them.
struct Reply {
    head: String,
    pieces: Vec<String>,
    /// Holds the connection open after the last piece instead of closing it.
    stall: bool,
}

/// A whole reply with a known length. `extra_headers` are complete header lines.
fn whole(status: &str, extra_headers: &str, body: &str) -> Reply {
    let mut head = format!("HTTP/1.1 {status}\r\n");
    head.push_str("Content-Type: application/json\r\n");
    head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    head.push_str(extra_headers);
    head.push_str("Connection: close\r\n\r\n");
    Reply {
        head,
        pieces: vec![body.to_owned()],
        stall: false,
    }
}

/// An event stream sent in `pieces`, ended by closing the connection.
fn events(pieces: &[&str]) -> Reply {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
    Reply {
        head: head.to_owned(),
        pieces: pieces.iter().map(|piece| (*piece).to_owned()).collect(),
        stall: false,
    }
}

/// A chat completion whose message is `text`.
fn completion(text: &str) -> String {
    let message = json!({ "role": "assistant", "content": text });
    let choice = json!({ "index": 0, "message": message, "finish_reason": "stop" });
    json!({ "object": "chat.completion", "choices": [choice] }).to_string()
}

/// One streamed event adding `text`.
fn delta(text: &str) -> String {
    let choice = json!({ "index": 0, "delta": { "content": text } });
    let chunk = json!({ "object": "chat.completion.chunk", "choices": [choice] });
    format!("data: {chunk}\n\n")
}

/// A server that answers one connection per reply, in order.
struct Server {
    base: String,
    received: Arc<Mutex<Vec<Received>>>,
}

impl Server {
    /// The requests received so far.
    fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    /// A client for this server with `key`.
    fn client(&self, key: Option<&str>) -> Client {
        let endpoint = Endpoint::parse(&self.base).unwrap();
        let key = key.map(str::to_owned);
        Client::new(endpoint, key, "Tron-test").unwrap()
    }
}

/// Starts a server that sends `replies`.
fn serve(replies: Vec<Reply>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&received);
    thread::spawn(move || {
        for reply in replies {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let request = read_request(&stream);
            seen.lock().unwrap().push(request);
            respond(stream, &reply);
        }
    });
    Server { base, received }
}

/// Reads the request line, the headers these tests check, and the body.
fn read_request(stream: &TcpStream) -> Received {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let path = line.split_whitespace().nth(1).unwrap_or_default();
    let mut length = 0;
    let mut authorization = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim().to_owned();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().unwrap();
        } else if name.eq_ignore_ascii_case("authorization") {
            authorization = Some(value);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Received {
        path: path.to_owned(),
        authorization,
        body: String::from_utf8(body).unwrap(),
    }
}

/// Sends `reply`, pausing between pieces so they arrive as separate reads.
fn respond(mut stream: TcpStream, reply: &Reply) {
    let _ = stream.write_all(reply.head.as_bytes());
    for piece in &reply.pieces {
        let _ = stream.write_all(piece.as_bytes());
        let _ = stream.flush();
        thread::sleep(Duration::from_millis(20));
    }
    if reply.stall {
        thread::sleep(Duration::from_secs(5));
    }
}

/// Runs `future` to completion on a fresh runtime.
fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// A request for the model `small` saying hello.
fn hello() -> ChatRequest {
    ChatRequest {
        model: "small".to_owned(),
        messages: vec![Message::system("Be brief."), Message::user("Hello")],
        response_format: None,
    }
}

#[test]
fn a_whole_reply_returns_the_text_and_sends_the_key() {
    let reply = whole("200 OK", "", &completion("Add a capacitor."));
    let server = serve(vec![reply]);
    let client = server.client(Some(KEY));
    let cancel = CancellationToken::new();
    let text = run(client.complete(&hello(), &cancel)).unwrap();
    assert_eq!(text, "Add a capacitor.");
    let received = server.received();
    assert_eq!(received[0].path, "/v1/chat/completions");
    let bearer = format!("Bearer {KEY}");
    let authorization = received[0].authorization.as_deref();
    assert_eq!(authorization, Some(bearer.as_str()));
    let body = received[0].json();
    assert_eq!(body["model"], "small");
    assert_eq!(body["stream"], false);
    assert_eq!(body["messages"][1]["content"], "Hello");
}

#[test]
fn a_keyless_endpoint_gets_no_authorization_header() {
    let reply = whole("200 OK", "", &completion("Hi."));
    let server = serve(vec![reply]);
    let client = server.client(Some(""));
    let cancel = CancellationToken::new();
    run(client.complete(&hello(), &cancel)).unwrap();
    assert_eq!(server.received()[0].authorization, None);
}

#[test]
fn streamed_text_arrives_piece_by_piece() {
    let first = delta("Hel");
    let second = delta("lo");
    let (head, tail) = second.split_at(20);
    let body = [
        first.as_str(),
        head,
        tail,
        ": keep-alive\n\n",
        "data: [DONE]\n\n",
    ];
    let server = serve(vec![events(&body)]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let request = hello();
    let mut pieces = Vec::new();
    let streamed = client.stream(&request, &cancel, |text| pieces.push(text.to_owned()));
    let text = run(streamed).unwrap();
    assert_eq!(text, "Hello");
    assert_eq!(pieces, ["Hel", "lo"]);
    assert_eq!(server.received()[0].json()["stream"], true);
}

#[test]
fn a_server_that_ignores_streaming_is_read_whole() {
    let reply = whole("200 OK", "", &completion("Whole."));
    let server = serve(vec![reply]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let request = hello();
    let mut pieces = Vec::new();
    let streamed = client.stream(&request, &cancel, |text| pieces.push(text.to_owned()));
    assert_eq!(run(streamed).unwrap(), "Whole.");
    assert_eq!(pieces, ["Whole."]);
}

#[test]
fn an_error_in_the_stream_stops_it() {
    let partial = delta("Par");
    let failure = "data: {\"error\": {\"message\": \"overloaded\"}}\n\n";
    let server = serve(vec![events(&[partial.as_str(), failure])]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let error = run(client.stream(&hello(), &cancel, |_| {})).unwrap_err();
    assert_eq!(error, AiError::Failed("overloaded".to_owned()));
}

#[test]
fn a_rejected_key_is_an_authentication_error_that_hides_the_key() {
    let message = format!("Incorrect API key provided: {KEY}");
    let body = json!({ "error": { "message": message } }).to_string();
    let reply = whole("401 Unauthorized", "", &body);
    let server = serve(vec![reply]);
    let client = server.client(Some(KEY));
    let cancel = CancellationToken::new();
    let error = run(client.complete(&hello(), &cancel)).unwrap_err();
    let expected = AiError::Auth {
        status: 401,
        message: "Incorrect API key provided: ***".to_owned(),
    };
    assert_eq!(error, expected);
}

#[test]
fn rate_limits_carry_the_wait_the_server_asked_for() {
    let body = "{\"error\": {\"message\": \"Slow down\"}}";
    let reply = whole("429 Too Many Requests", "Retry-After: 12\r\n", body);
    let server = serve(vec![reply]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let error = run(client.complete(&hello(), &cancel)).unwrap_err();
    let expected = AiError::RateLimited {
        retry_after: Some(12),
        message: "Slow down".to_owned(),
    };
    assert_eq!(error, expected);
}

#[test]
fn server_errors_are_refusals_with_their_status() {
    let reply = whole("503 Service Unavailable", "", "");
    let server = serve(vec![reply]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let error = run(client.complete(&hello(), &cancel)).unwrap_err();
    let expected = AiError::Refused {
        status: 503,
        message: "Service Unavailable".to_owned(),
    };
    assert_eq!(error, expected);
}

#[test]
fn the_model_list_is_sorted_without_repeats() {
    let data = json!([{ "id": "b" }, { "id": "a" }, { "id": "a" }]);
    let models = json!({ "object": "list", "data": data }).to_string();
    let reply = whole("200 OK", "", &models);
    let server = serve(vec![reply]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let ids = run(client.models(&cancel)).unwrap();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(server.received()[0].path, "/v1/models");
}

#[test]
fn a_reply_that_is_not_a_completion_is_malformed() {
    let reply = whole("200 OK", "", "{\"choices\": []}");
    let server = serve(vec![reply]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let error = run(client.complete(&hello(), &cancel)).unwrap_err();
    let expected = AiError::Malformed("The reply has no message text.".to_owned());
    assert_eq!(error, expected);
}

#[test]
fn cancelling_stops_a_stalled_stream() {
    let thinking = delta("Thinking");
    let mut reply = events(&[thinking.as_str()]);
    reply.stall = true;
    let server = serve(vec![reply]);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let request = hello();
    let streamed = client.stream(&request, &cancel, |_| cancel.cancel());
    assert_eq!(run(streamed).unwrap_err(), AiError::Cancelled);
}

#[test]
fn an_unreachable_endpoint_is_a_network_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    drop(listener);
    let endpoint = Endpoint::parse(&base).unwrap();
    let client = Client::new(endpoint, None, "Tron-test").unwrap();
    let cancel = CancellationToken::new();
    let error = run(client.complete(&hello(), &cancel)).unwrap_err();
    assert!(matches!(error, AiError::Network(_)), "{error:?}");
}

#[test]
fn a_review_asks_again_without_the_schema_when_the_server_refuses_it() {
    let refusal = "{\"error\": {\"message\": \"response_format is not supported\"}}";
    let findings = "```json\n{\"findings\": [{\"severity\": \"error\", \"summary\": \
                    \"Nothing drives VIN.\", \"detail\": \"Add a source.\", \
                    \"references\": [], \"nets\": [\"VIN\"]}]}\n```";
    let replies = vec![
        whole("400 Bad Request", "", refusal),
        whole("200 OK", "", &completion(findings)),
    ];
    let server = serve(replies);
    let client = server.client(None);
    let cancel = CancellationToken::new();
    let context = DesignContext {
        text: "Project: amp\n".to_owned(),
        truncated: false,
    };
    let review = tron_ai::review(&client, "small", &context, &cancel);
    let reviewed = run(review).unwrap();
    assert_eq!(reviewed.len(), 1);
    assert_eq!(reviewed[0].severity, FindingSeverity::Error);
    assert_eq!(reviewed[0].nets, ["VIN"]);
    let received = server.received();
    let first = received[0].json();
    assert_eq!(first["response_format"]["type"], "json_schema");
    assert!(received[1].json().get("response_format").is_none());
}
