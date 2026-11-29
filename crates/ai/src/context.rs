//! The compact text description of a design that AI requests send: rule violations
//! first, then parts, then nets, cut off at a size limit so a large design never fails.

use std::collections::BTreeMap;

use tron_core::kicad::Schematic;
use tron_core::{DrcRule, DrcViolation, Footprint, NetNode, Severity, Violation, netlist};

/// How much design text a design review sends.
pub const REVIEW_LIMIT: usize = 64 * 1024;
/// How much design text an explanation sends, since it is about one result.
pub const EXPLAIN_LIMIT: usize = 16 * 1024;
/// Kept free at the end for the note that says what was left out.
const NOTE_ROOM: usize = 256;

/// What a request says about the design, all read from the open project.
pub struct Design<'a> {
    pub name: &'a str,
    pub schematic: &'a Schematic,
    pub footprints: &'a [Footprint],
    pub erc: &'a [Violation],
    pub drc: &'a [DrcViolation],
}

/// The design as text, and whether anything was left out to fit the limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignContext {
    pub text: String,
    pub truncated: bool,
}

/// Describes `design` in at most `limit` bytes. Lines that don't fit are counted, and a
/// last line says how many of each kind were left out.
pub fn describe(design: &Design<'_>, limit: usize) -> DesignContext {
    let mut writer = Writer::new(limit);
    writer.header(&format!("Project: {}", design.name));
    writer.header(&format!("ERC violations ({}):", design.erc.len()));
    for violation in design.erc {
        writer.line("ERC violations", &erc_line(violation));
    }
    writer.header(&format!("DRC violations ({}):", design.drc.len()));
    for violation in design.drc {
        writer.line("DRC violations", &drc_line(violation));
    }
    let parts = parts(design.schematic);
    writer.header(&format!("Parts ({}):", parts.len()));
    for (reference, part) in &parts {
        writer.line("parts", &format!("- {reference}: {part}"));
    }
    let board_only: Vec<&str> = design
        .footprints
        .iter()
        .map(|footprint| footprint.reference.as_str())
        .filter(|reference| !parts.contains_key(*reference))
        .collect();
    writer.header(&format!(
        "Board: {} footprints, {} without a schematic symbol{}",
        design.footprints.len(),
        board_only.len(),
        if board_only.is_empty() { "." } else { ":" }
    ));
    for reference in board_only {
        writer.line("board-only footprints", &format!("- {reference}"));
    }
    match netlist(design.schematic) {
        Ok(nets) => {
            writer.header(&format!("Nets ({}):", nets.len()));
            for net in &nets {
                let nodes: Vec<String> = net.nodes.iter().map(node_text).collect();
                writer.line("nets", &format!("- {}: {}", net.name, nodes.join(", ")));
            }
        }
        Err(error) => writer.header(&format!("Nets: not available, because {error}")),
    }
    writer.finish()
}

/// One ERC violation: its severity, rule, message, and the items it names.
fn erc_line(violation: &Violation) -> String {
    let severity = match violation.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let rule = violation.rule;
    let message = violation.message;
    let items = violation.items.join("; ");
    format!("- {severity} {rule}: {message} [{items}]")
}

/// One DRC violation: its severity, rule, layer, and message. Unrouted connections are
/// warnings, as the checker reports them.
fn drc_line(violation: &DrcViolation) -> String {
    let severity = match violation.rule {
        DrcRule::Unconnected => "warning",
        _ => "error",
    };
    let rule = violation.rule.key();
    let message = &violation.message;
    match &violation.layer {
        Some(layer) => format!("- {severity} {rule} on {layer}: {message}"),
        None => format!("- {severity} {rule}: {message}"),
    }
}

/// Each annotated part by reference, once even when it has several units, with its
/// value, symbol, and footprint. Power symbols are not parts.
fn parts(schematic: &Schematic) -> BTreeMap<String, String> {
    let mut parts = BTreeMap::new();
    for symbol in schematic.symbols() {
        let reference = symbol.reference();
        if reference.starts_with('#') || parts.contains_key(reference) {
            continue;
        }
        let value = symbol.property("Value").unwrap_or_default();
        let mut text = format!("{value}, symbol {}", symbol.lib_id);
        match symbol.property("Footprint") {
            Some(footprint) if !footprint.is_empty() => {
                text.push_str(&format!(", footprint {footprint}"));
            }
            _ => text.push_str(", no footprint"),
        }
        parts.insert(reference.to_owned(), text);
    }
    parts
}

/// A pin on a net, such as `U1.8 VCC [power_in]`.
fn node_text(node: &NetNode) -> String {
    let mut text = format!("{}.{}", node.reference, node.pin);
    if !node.pin_function.is_empty() {
        text.push(' ');
        text.push_str(&node.pin_function);
    }
    text.push_str(&format!(" [{}]", node.pin_type));
    text
}

/// Builds the text line by line until the limit, then counts what it leaves out.
struct Writer {
    text: String,
    limit: usize,
    full: bool,
    omitted: Vec<(&'static str, usize)>,
}

impl Writer {
    /// An empty description that holds at most `limit` bytes.
    fn new(limit: usize) -> Writer {
        Writer {
            text: String::new(),
            limit: limit.saturating_sub(NOTE_ROOM),
            full: false,
            omitted: Vec::new(),
        }
    }

    /// Adds `line` if it fits, and reports whether it did. Once one line doesn't fit,
    /// nothing after it is added, so the text never skips around.
    fn push(&mut self, line: &str) -> bool {
        if self.full || self.text.len() + line.len() + 1 > self.limit {
            self.full = true;
            return false;
        }
        self.text.push_str(line);
        self.text.push('\n');
        true
    }

    /// A section heading, dropped silently when the text is full.
    fn header(&mut self, line: &str) {
        self.push(line);
    }

    /// An entry of the kind `kind`, counted when it doesn't fit.
    fn line(&mut self, kind: &'static str, line: &str) {
        if self.push(line) {
            return;
        }
        match self.omitted.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, count)) => *count += 1,
            None => self.omitted.push((kind, 1)),
        }
    }

    /// The finished description, with the note on what was left out.
    fn finish(mut self) -> DesignContext {
        let truncated = !self.omitted.is_empty();
        if truncated {
            let counts: Vec<String> = self
                .omitted
                .iter()
                .map(|(kind, count)| format!("{count} {kind}"))
                .collect();
            let note = format!("Left out to fit the size limit: {}.", counts.join(", "));
            self.text.push_str(&note);
            self.text.push('\n');
        }
        DesignContext {
            text: self.text,
            truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_past_the_limit_are_counted_not_written() {
        let mut writer = Writer::new(NOTE_ROOM + 21);
        writer.header("Parts (3):");
        writer.line("parts", "- R1: 10k");
        writer.line("parts", "- R2: 4k7");
        writer.line("nets", "- GND: R1.2 [passive]");
        let context = writer.finish();
        assert!(context.truncated);
        assert_eq!(
            context.text,
            "Parts (3):\n- R1: 10k\nLeft out to fit the size limit: 1 parts, 1 nets.\n"
        );
    }

    #[test]
    fn a_description_that_fits_is_whole() {
        let mut writer = Writer::new(REVIEW_LIMIT);
        writer.header("Nets (1):");
        writer.line("nets", "- GND: R1.2 [passive]");
        let context = writer.finish();
        assert!(!context.truncated);
        assert_eq!(context.text, "Nets (1):\n- GND: R1.2 [passive]\n");
    }
}
