//! What to tell the user before a fabrication export: problems a board house would reject
//! or misbuild, none of which stop the export.

use tron_core::outline::{board_loops, inside_board};
use tron_core::{Board, DrcRule, DrcViolation};

use crate::parts::compare_references;

/// The state of a board before export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readiness {
    /// Whether the `Edge.Cuts` graphics close into an outline.
    pub has_outline: bool,
    pub drc_errors: usize,
    /// Unrouted connections, which DRC reports as warnings.
    pub drc_warnings: usize,
    /// References that end in `?` or are empty, in reading order.
    pub unannotated: Vec<String>,
    /// References of footprints whose origin is outside the outline, in reading order.
    pub outside_outline: Vec<String>,
    pub footprints: usize,
}

/// The readiness of `board`, given the `violations` a fresh design rules check found.
pub fn readiness(board: &Board, violations: &[DrcViolation]) -> Readiness {
    let loops = board_loops(board);
    let footprints = board.footprints();
    let mut unannotated: Vec<String> = footprints
        .iter()
        .map(|footprint| footprint.reference.clone())
        .filter(|reference| reference.is_empty() || reference.ends_with('?'))
        .collect();
    unannotated.sort_by(|a, b| compare_references(a, b));
    unannotated.dedup();
    let mut outside_outline: Vec<String> = match &loops {
        Some(loops) => footprints
            .iter()
            .filter(|footprint| !inside_board(footprint.position, loops))
            .map(|footprint| footprint.reference.clone())
            .collect(),
        None => Vec::new(),
    };
    outside_outline.sort_by(|a, b| compare_references(a, b));
    let drc_warnings = violations
        .iter()
        .filter(|violation| violation.rule == DrcRule::Unconnected)
        .count();
    Readiness {
        has_outline: loops.is_some(),
        drc_errors: violations.len() - drc_warnings,
        drc_warnings,
        unannotated,
        outside_outline,
        footprints: footprints.len(),
    }
}
