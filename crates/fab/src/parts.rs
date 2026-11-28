//! The bill of materials and the pick and place files, read from the footprints on the
//! board. Footprints marked do-not-populate are left out of both; `exclude_from_bom` and
//! `exclude_from_pos_files` leave a footprint out of one.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use tron_core::sexpr::SExpr;
use tron_core::{Board, Footprint, Side};

use crate::number::{degrees, mm_fixed};

/// A footprint with the attributes the part lists read.
struct Part {
    footprint: Footprint,
    attributes: Vec<String>,
}

impl Part {
    /// Whether the footprint's `(attr ...)` holds `name`.
    fn has(&self, name: &str) -> bool {
        self.attributes.iter().any(|attribute| attribute == name)
    }
}

/// Every readable footprint of the board with its attributes, in file order.
fn parts(board: &Board) -> Vec<Part> {
    board
        .footprint_nodes()
        .into_iter()
        .map(|(footprint, node)| Part {
            footprint,
            attributes: attributes(node),
        })
        .collect()
}

/// The words of a footprint's `(attr smd exclude_from_bom ...)`. KiCad 10 also writes
/// do-not-populate as a top-level `(dnp yes)`, which reads as the `dnp` attribute.
fn attributes(node: &SExpr) -> Vec<String> {
    let mut words: Vec<String> = node
        .child("attr")
        .map(|attr| {
            let texts = attr.args().iter().filter_map(SExpr::text);
            texts.map(str::to_owned).collect()
        })
        .unwrap_or_default();
    let dnp = node.child("dnp").and_then(|dnp| dnp.args().first());
    if dnp.and_then(SExpr::text) == Some("yes") {
        words.push("dnp".to_owned());
    }
    words
}

/// Orders references the way people read them: `R2` before `R10`.
pub fn compare_references(a: &str, b: &str) -> Ordering {
    natural_key(a).cmp(&natural_key(b))
}

/// A reference split into its letters, its number, and whatever follows.
fn natural_key(reference: &str) -> (&str, u64, &str) {
    let digits_at = reference
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(reference.len());
    let (prefix, rest) = reference.split_at(digits_at);
    let digits_end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (digits, suffix) = rest.split_at(digits_end);
    (prefix, digits.parse().unwrap_or(0), suffix)
}

/// A CSV field in double quotes, with quotes inside doubled.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The footprint name without its library: `R_0603_1608Metric`.
fn package(lib_id: &str) -> &str {
    lib_id.split_once(':').map_or(lib_id, |(_, name)| name)
}

/// The bill of materials as CSV: one row per value and footprint, with the references in
/// reading order, rows ordered by their first reference.
pub fn bom(board: &Board) -> String {
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for part in parts(board) {
        if part.has("exclude_from_bom") || part.has("dnp") {
            continue;
        }
        let footprint = part.footprint;
        let key = (footprint.value, footprint.lib_id);
        groups.entry(key).or_default().push(footprint.reference);
    }
    let mut rows: Vec<_> = groups.into_iter().collect();
    for (_, references) in &mut rows {
        references.sort_by(|a, b| compare_references(a, b));
    }
    rows.sort_by(|a, b| compare_references(&a.1[0], &b.1[0]));
    let mut text = String::from("Reference,Value,Footprint,Quantity\n");
    for ((value, lib_id), references) in rows {
        let line = format!(
            "{},{},{},{}\n",
            quoted(&references.join(",")),
            quoted(&value),
            quoted(&lib_id),
            references.len()
        );
        text.push_str(&line);
    }
    text
}

/// The pick and place file of one side as CSV, in KiCad's columns: footprint origins in
/// millimeters with Y up, and rotations in degrees as the board stores them.
pub fn placement(board: &Board, side: Side) -> String {
    let mut placed: Vec<Footprint> = parts(board)
        .into_iter()
        .filter(|part| !part.has("exclude_from_pos_files") && !part.has("dnp"))
        .map(|part| part.footprint)
        .filter(|footprint| footprint.side == side)
        .collect();
    placed.sort_by(|a, b| compare_references(&a.reference, &b.reference));
    let side_name = match side {
        Side::Front => "top",
        Side::Back => "bottom",
    };
    let mut text = String::from("Ref,Val,Package,PosX,PosY,Rot,Side\n");
    for footprint in placed {
        let line = format!(
            "{},{},{},{},{},{},{side_name}\n",
            quoted(&footprint.reference),
            quoted(&footprint.value),
            quoted(package(&footprint.lib_id)),
            mm_fixed(footprint.position.x),
            mm_fixed(-footprint.position.y),
            degrees(footprint.rotation.decidegrees())
        );
        text.push_str(&line);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_sort_in_reading_order() {
        let mut references = vec!["R10", "C1", "R2", "R1A", "R1", "U"];
        references.sort_by(|a, b| compare_references(a, b));
        assert_eq!(references, ["C1", "R1", "R1A", "R2", "R10", "U"]);
    }

    #[test]
    fn fields_quote_and_packages_drop_the_library() {
        assert_eq!(quoted("10\" rule"), "\"10\"\" rule\"");
        assert_eq!(
            package("Resistor_SMD:R_0603_1608Metric"),
            "R_0603_1608Metric"
        );
        assert_eq!(package("R_0603"), "R_0603");
    }
}
