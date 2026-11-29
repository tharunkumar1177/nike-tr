//! The AI assistant of Tron: an OpenAI-compatible client, the compact design description
//! it sends, the design review, explanations of check and simulation results, and circuit
//! generation.
//!
//! Review and explanations only read the design, and every location a review cites is
//! looked up in the design rather than taken from the model. A generated circuit is written
//! in a small language, laid out by Tron, and offered only after it passes the electrical
//! rules check and its own simulated assertions; merging it is the user's choice.

pub mod check;
pub mod circuit;
pub mod client;
pub mod context;
pub mod dsl;
pub mod endpoint;
pub mod error;
pub mod explain;
pub mod generate;
pub mod review;
pub mod sse;

pub use check::{AssertionResult, Simulator};
pub use circuit::{Circuit, MERGE_LABEL, PartLibrary, apply};
pub use client::{ChatRequest, Client, MAX_REPLY_BYTES, Message, Role};
pub use context::{Design, DesignContext, EXPLAIN_LIMIT, REVIEW_LIMIT, describe};
pub use endpoint::Endpoint;
pub use error::AiError;
pub use explain::{Topic, explain_request};
pub use generate::{
    Attempt, DEFAULT_ATTEMPTS, GenerateError, Generated, Generator, MAX_ATTEMPTS, MAX_PROMPT_CHARS,
    Phase, Progress, Request,
};
pub use review::{
    Citation, CitationKind, Finding, FindingSeverity, Location, RawFinding, View, parse_findings,
    resolve, review, review_request,
};
