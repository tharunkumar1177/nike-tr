//! The design review: the request that asks for findings as JSON, a tolerant reader of
//! the reply, and the lookup that ties each cited part and net to the design. Locations
//! always come from the design, never from the model.

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tron_core::kicad::Schematic;
use tron_core::{Footprint, Net, PlacedSymbol, Point, netlist};
use uuid::Uuid;

use crate::AiError;
use crate::client::{ChatRequest, Client, Message};
use crate::context::DesignContext;
use crate::error::malformed;

/// The most findings kept from one review.
pub const MAX_FINDINGS: usize = 30;
/// The most parts or nets one finding may cite.
const MAX_CITATIONS: usize = 20;
const MAX_SUMMARY_CHARS: usize = 300;
const MAX_DETAIL_CHARS: usize = 2000;

const SYSTEM: &str = "You are an experienced electronics design reviewer working inside \
Tron, a schematic and PCB editor. The user describes a design: its parts, its nets, and the \
results of the electrical rules check (ERC) and the design rules check (DRC). Review it for \
real problems and risks, such as missing decoupling capacitors, floating inputs, missing \
pull-up or pull-down resistors, power pins with no source, values or footprints that don't \
fit the part, and DRC problems that matter for manufacturing. Don't restate ERC or DRC \
violations one by one; explain the ones that matter and what to change. Cite every part by \
its exact reference, such as R1, and every net by its exact name as the description writes \
it. Never invent parts or nets. Give at most 20 findings, the most important first, and an \
empty list when the design looks sound.";

const SHAPE: &str = "Answer with only a JSON object of this shape: {\"findings\": \
[{\"severity\": \"error\" | \"warning\" | \"suggestion\", \"summary\": \"one sentence\", \
\"detail\": \"what to change and why\", \"references\": [\"R1\"], \"nets\": [\"GND\"]}]}";

/// How much a finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingSeverity {
    Error,
    Warning,
    Suggestion,
}

/// A finding as the model wrote it, before its citations are looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFinding {
    pub severity: FindingSeverity,
    pub summary: String,
    pub detail: String,
    pub references: Vec<String>,
    pub nets: Vec<String>,
}

/// What a citation names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CitationKind {
    Part,
    Net,
}

/// Which canvas a location is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Schematic,
    Board,
}

/// Where a cited item is, and the items to select there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub view: View,
    pub position: Point,
    pub uuids: Vec<Uuid>,
}

/// A part or net a finding names. `location` is `None` when the design has no such item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub kind: CitationKind,
    pub name: String,
    pub location: Option<Location>,
}

/// A finding with its citations located in the design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: FindingSeverity,
    pub summary: String,
    pub detail: String,
    pub citations: Vec<Citation>,
}

/// The review request. `structured` asks for the findings through `response_format`; the
/// instructions describe the shape either way, for servers that don't support it.
pub fn review_request(model: &str, context: &DesignContext, structured: bool) -> ChatRequest {
    let user = format!("Review this design.\n\n{}", context.text);
    ChatRequest {
        model: model.to_owned(),
        messages: vec![
            Message::system(format!("{SYSTEM} {SHAPE}")),
            Message::user(user),
        ],
        response_format: structured.then(response_format),
    }
}

/// The JSON schema of the reply, strict as OpenAI requires: every key required and no
/// others allowed.
pub fn response_format() -> Value {
    let names = json!({ "type": "array", "items": { "type": "string" } });
    let finding = json!({
        "type": "object",
        "properties": {
            "severity": { "type": "string", "enum": ["error", "warning", "suggestion"] },
            "summary": { "type": "string" },
            "detail": { "type": "string" },
            "references": names,
            "nets": names,
        },
        "required": ["severity", "summary", "detail", "references", "nets"],
        "additionalProperties": false,
    });
    json!({
        "type": "json_schema",
        "json_schema": {
            "name": "design_review",
            "strict": true,
            "schema": {
                "type": "object",
                "properties": { "findings": { "type": "array", "items": finding } },
                "required": ["findings"],
                "additionalProperties": false,
            },
        },
    })
}

/// Asks the model to review the design in `context`. A server that refuses the
/// `response_format` field (400 or 422) is asked once more without it.
pub async fn review(
    client: &Client,
    model: &str,
    context: &DesignContext,
    cancel: &CancellationToken,
) -> Result<Vec<RawFinding>, AiError> {
    let request = review_request(model, context, true);
    let reply = match client.complete(&request, cancel).await {
        Err(error) if refuses_format(&error) => {
            let plain = review_request(model, context, false);
            client.complete(&plain, cancel).await?
        }
        other => other?,
    };
    parse_findings(&reply)
}

/// Whether `error` is how a server says it doesn't support `response_format`.
fn refuses_format(error: &AiError) -> bool {
    match error {
        AiError::Refused { status, .. } => *status == 400 || *status == 422,
        _ => false,
    }
}

/// Reads the findings from a reply. The JSON may sit inside a code fence or prose, and a
/// finding without a summary is skipped. An unknown severity reads as a suggestion.
pub fn parse_findings(reply: &str) -> Result<Vec<RawFinding>, AiError> {
    let Some(object) = first_object(reply) else {
        return Err(malformed("The review has no JSON object."));
    };
    let value: Value = serde_json::from_str(object)
        .map_err(|error| malformed(format!("The review is not valid JSON: {error}.")))?;
    let Some(items) = value.get("findings").and_then(Value::as_array) else {
        return Err(malformed("The review has no findings list."));
    };
    Ok(items
        .iter()
        .filter_map(raw_finding)
        .take(MAX_FINDINGS)
        .collect())
}

/// The first balanced `{...}` in `text`, minding braces inside strings.
fn first_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, character) in text[start..].char_indices() {
        if in_string {
            match character {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match character {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..=start + offset]);
                }
            }
            _ => {}
        }
    }
    None
}

/// One finding, or `None` when it has no summary.
fn raw_finding(item: &Value) -> Option<RawFinding> {
    let summary = clip(item.get("summary")?.as_str()?, MAX_SUMMARY_CHARS);
    if summary.is_empty() {
        return None;
    }
    let severity = match item.get("severity").and_then(Value::as_str) {
        Some("error") => FindingSeverity::Error,
        Some("warning") => FindingSeverity::Warning,
        _ => FindingSeverity::Suggestion,
    };
    let detail = item
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(RawFinding {
        severity,
        summary,
        detail: clip(detail, MAX_DETAIL_CHARS),
        references: names(item, "references"),
        nets: names(item, "nets"),
    })
}

/// The distinct, non-empty strings of the array `key`.
fn names(item: &Value, key: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let values = item.get(key).and_then(Value::as_array);
    for value in values.into_iter().flatten() {
        let Some(name) = value.as_str().map(str::trim) else {
            continue;
        };
        if !name.is_empty() && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names.truncate(MAX_CITATIONS);
    names
}

/// `text` trimmed and cut to `limit` characters.
fn clip(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}

/// Locates each finding's parts and nets in the design.
pub fn resolve(
    findings: Vec<RawFinding>,
    schematic: &Schematic,
    footprints: &[Footprint],
) -> Vec<Finding> {
    let design = Lookup {
        schematic,
        symbols: schematic.symbols(),
        footprints,
        nets: netlist(schematic).unwrap_or_default(),
    };
    let mut located = Vec::with_capacity(findings.len());
    for raw in findings {
        let mut citations = Vec::new();
        for name in raw.references {
            citations.push(design.cite(CitationKind::Part, name));
        }
        for name in raw.nets {
            citations.push(design.cite(CitationKind::Net, name));
        }
        located.push(Finding {
            severity: raw.severity,
            summary: raw.summary,
            detail: raw.detail,
            citations,
        });
    }
    located
}

/// The design's parts and nets, read once for every citation.
struct Lookup<'a> {
    schematic: &'a Schematic,
    symbols: Vec<PlacedSymbol>,
    footprints: &'a [Footprint],
    nets: Vec<Net>,
}

impl Lookup<'_> {
    /// A citation of `kind` for `name`, located when the design has it.
    fn cite(&self, kind: CitationKind, name: String) -> Citation {
        let location = match kind {
            CitationKind::Part => self.part(&name),
            CitationKind::Net => self.net(&name),
        };
        Citation {
            kind,
            name,
            location,
        }
    }

    /// The schematic symbol with reference `name`, or else the board footprint. An exact
    /// match wins over one that ignores case.
    fn part(&self, name: &str) -> Option<Location> {
        if let Some(symbol) = find(&self.symbols, name, PlacedSymbol::reference) {
            return Some(Location {
                view: View::Schematic,
                position: symbol.position,
                uuids: vec![symbol.uuid],
            });
        }
        let footprint = find(self.footprints, name, footprint_reference)?;
        Some(Location {
            view: View::Board,
            position: footprint.position,
            uuids: vec![footprint.uuid],
        })
    }

    /// The first pin of the net `name` on the schematic. A local net may be cited with or
    /// without the `/` its name starts with.
    fn net(&self, name: &str) -> Option<Location> {
        let name = name.trim_start_matches('/');
        let net = find(&self.nets, name, |net| net.name.trim_start_matches('/'))?;
        for node in &net.nodes {
            if let Some(location) = self.pin(&node.reference, &node.pin) {
                return Some(location);
            }
        }
        None
    }

    /// Where pin `number` of the part `reference` connects, on whichever unit has it.
    fn pin(&self, reference: &str, number: &str) -> Option<Location> {
        for symbol in &self.symbols {
            if symbol.reference() != reference {
                continue;
            }
            let Some(definition) = self.schematic.lib_symbol(&symbol.lib_id) else {
                continue;
            };
            let Ok(pins) = symbol.pin_connections(definition) else {
                continue;
            };
            if let Some(pin) = pins.into_iter().find(|pin| pin.number == number) {
                return Some(Location {
                    view: View::Schematic,
                    position: pin.position,
                    uuids: vec![symbol.uuid],
                });
            }
        }
        None
    }
}

/// A footprint's reference, as [`find`] reads names.
fn footprint_reference(footprint: &Footprint) -> &str {
    &footprint.reference
}

/// The item whose name is `name`, or else the first whose name matches ignoring case.
fn find<'a, T>(items: &'a [T], name: &str, name_of: impl Fn(&T) -> &str) -> Option<&'a T> {
    if let Some(item) = items.iter().find(|&item| name_of(item) == name) {
        return Some(item);
    }
    items
        .iter()
        .find(|&item| name_of(item).eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_are_read_from_fenced_json_with_stray_text() {
        let reply = "Here you go:\n```json\n{\"findings\": [{\"severity\": \"warning\", \
                     \"summary\": \" Add a {bypass} capacitor \", \"detail\": \"Near U1.\", \
                     \"references\": [\"U1\", \"U1\", \" \"], \"nets\": [\"VCC\"]}, \
                     {\"severity\": \"odd\", \"summary\": \"Check R1\"}, \
                     {\"summary\": \"\"}]}\n```\nDone.";
        let findings = parse_findings(reply).unwrap();
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].severity, FindingSeverity::Warning);
        assert_eq!(findings[0].summary, "Add a {bypass} capacitor");
        assert_eq!(findings[0].references, ["U1"]);
        assert_eq!(findings[0].nets, ["VCC"]);
        assert_eq!(findings[1].severity, FindingSeverity::Suggestion);
        assert!(findings[1].detail.is_empty());
    }

    #[test]
    fn replies_without_findings_are_malformed() {
        let prose = parse_findings("Looks fine to me.").unwrap_err();
        let reason = "The review has no JSON object.".to_owned();
        assert_eq!(prose, AiError::Malformed(reason));
        let other = parse_findings("{\"issues\": []}").unwrap_err();
        let reason = "The review has no findings list.".to_owned();
        assert_eq!(other, AiError::Malformed(reason));
        assert!(parse_findings("{\"findings\": []}").unwrap().is_empty());
    }

    const DIVIDER: &str = include_str!("../../core/tests/golden/wiring/divider.kicad_sch");
    const R1: Uuid = Uuid::from_u128(0xa100_0000_0000_4000_8000_0000_0000_0001);
    const R2: Uuid = Uuid::from_u128(0xa100_0000_0000_4000_8000_0000_0000_0002);

    #[test]
    fn citations_point_at_the_parts_and_nets_they_name() {
        let schematic = Schematic::parse(DIVIDER).unwrap();
        let raw = RawFinding {
            severity: FindingSeverity::Warning,
            summary: "Check the divider ratio".to_owned(),
            detail: String::new(),
            references: vec!["r1".to_owned(), "U9".to_owned()],
            nets: vec!["OUT".to_owned(), "NOPE".to_owned()],
        };
        let findings = resolve(vec![raw], &schematic, &[]);
        let citations = &findings[0].citations;
        assert_eq!(citations.len(), 4);
        let part = citations[0].location.as_ref().unwrap();
        assert_eq!(part.view, View::Schematic);
        assert_eq!(part.uuids, [R1]);
        assert_eq!(citations[1].location, None);
        let net = citations[2].location.as_ref().unwrap();
        assert_eq!(net.view, View::Schematic);
        assert!(net.uuids == [R1] || net.uuids == [R2]);
        assert_eq!(citations[3].location, None);
    }

    #[test]
    fn the_schema_requires_every_key() {
        let format = response_format();
        let schema = &format["json_schema"]["schema"];
        let finding = &schema["properties"]["findings"]["items"];
        assert_eq!(finding["required"].as_array().unwrap().len(), 5);
        assert_eq!(finding["additionalProperties"], false);
        assert_eq!(format["json_schema"]["strict"], true);
    }
}
