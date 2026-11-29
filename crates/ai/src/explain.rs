//! Explanations of one check or simulation result: what it means, the likely cause in
//! this design, and how to fix it in Tron.

use crate::client::{ChatRequest, Message};
use crate::context::DesignContext;

const SYSTEM: &str = "You are an electronics design assistant working inside Tron, a \
schematic and PCB editor with an electrical rules checker (ERC), a design rules checker \
(DRC), and an ngspice circuit simulator. Explain the result the user asks about in plain \
language: what it means, the most likely cause in this design, and how to fix it in Tron. \
Name the parts by reference and the nets by name, as the design description writes them, \
and never invent parts or nets. Keep the answer under 200 words, in short paragraphs or a \
short list, without headings.";

/// The result to explain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Topic {
    /// An ERC violation, with the items it names, such as `R3 pin 2 [Passive]`.
    Erc {
        rule: String,
        message: String,
        items: Vec<String>,
    },
    /// A DRC violation, with the copper layer it is on, if any.
    Drc {
        rule: String,
        message: String,
        layer: Option<String>,
    },
    /// A failed or rescued simulation: its error kind, message, and detail.
    Simulation {
        kind: String,
        message: String,
        detail: Option<String>,
    },
}

/// The explanation request for `topic`, with the design it comes from.
pub fn explain_request(model: &str, topic: &Topic, context: &DesignContext) -> ChatRequest {
    let mut lines = Vec::new();
    match topic {
        Topic::Erc {
            rule,
            message,
            items,
        } => {
            let heading = "Explain this electrical rules check (ERC) violation.";
            lines.push(heading.to_owned());
            lines.push(format!("Rule: {rule}"));
            lines.push(format!("Message: {message}"));
            lines.push(format!("Items: {}", items.join("; ")));
        }
        Topic::Drc {
            rule,
            message,
            layer,
        } => {
            let heading = "Explain this design rules check (DRC) violation.";
            lines.push(heading.to_owned());
            lines.push(format!("Rule: {rule}"));
            lines.push(format!("Message: {message}"));
            lines.push(format!("Layer: {}", layer.as_deref().unwrap_or("none")));
        }
        Topic::Simulation {
            kind,
            message,
            detail,
        } => {
            let heading = "Explain why this simulation failed or needed help to converge.";
            lines.push(heading.to_owned());
            lines.push(format!("Error: {kind}"));
            lines.push(format!("Message: {message}"));
            let output = detail.as_deref().unwrap_or("none");
            lines.push(format!("Simulator output: {output}"));
        }
    }
    let user = format!("{}\n\nDesign:\n{}", lines.join("\n"), context.text);
    ChatRequest {
        model: model.to_owned(),
        messages: vec![Message::system(SYSTEM), Message::user(user)],
        response_format: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_name_the_result_and_carry_the_design() {
        let topic = Topic::Drc {
            rule: "clearance".to_owned(),
            message: "Track and pad are 0.1 mm apart; 0.2 mm is required.".to_owned(),
            layer: Some("F.Cu".to_owned()),
        };
        let context = DesignContext {
            text: "Project: amp\n".to_owned(),
            truncated: false,
        };
        let request = explain_request("small", &topic, &context);
        assert_eq!(request.model, "small");
        assert!(request.response_format.is_none());
        let user = &request.messages[1].content;
        let heading = "Explain this design rules check (DRC) violation.";
        assert!(user.starts_with(heading));
        assert!(user.contains("Layer: F.Cu"));
        assert!(user.ends_with("Design:\nProject: amp\n"));
    }
}
