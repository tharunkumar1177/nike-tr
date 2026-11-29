//! The AI assistant of Tron: an OpenAI-compatible client, the compact design description
//! it sends, the design review, and explanations of check and simulation results.
//!
//! Nothing here edits the design. Review and explanations only read it, and every location
//! a review cites is looked up in the design rather than taken from the model.

pub mod client;
pub mod context;
pub mod endpoint;
pub mod error;
pub mod explain;
pub mod review;
pub mod sse;

pub use client::{ChatRequest, Client, MAX_REPLY_BYTES, Message, Role};
pub use context::{Design, DesignContext, EXPLAIN_LIMIT, REVIEW_LIMIT, describe};
pub use endpoint::Endpoint;
pub use error::AiError;
pub use explain::{Topic, explain_request};
pub use review::{
    Citation, CitationKind, Finding, FindingSeverity, Location, RawFinding, View, parse_findings,
    resolve, review, review_request,
};
