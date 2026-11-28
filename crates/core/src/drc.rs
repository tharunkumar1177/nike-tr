//! Design rule checks over the board's copper: shorts and clearance between nets, the
//! board edge, keepout areas, track width, via and hole sizes, annular rings, and unrouted
//! connections.
//!
//! Copper is checked pairwise through the same R-Tree connectivity uses, so only items
//! whose boxes come within the clearance are measured. Distances come from
//! [`crate::geometry`] and the board edge from [`crate::outline::outline_edges`], the same
//! edges zone fill keeps clear of. A gap counts as too small only when it falls short by
//! more than [`TOLERANCE`], so copper placed exactly at the clearance passes.

use std::collections::HashSet;

use uuid::Uuid;

use crate::board::Board;
use crate::connectivity::CopperIndex;
use crate::copper::{
    CopperItem, LayerSet, PadCopper, PadKind, board_pads, pad_item, track_item, via_item,
    zone_items,
};
use crate::design_rules::DesignRules;
use crate::geometry::{Shape, nearest_points};
use crate::outline::{board_loops, inside_board, outline_edges};
use crate::ratsnest::Ratsnest;
use crate::units::{Nm, Point};

/// How far, in nanometers, a gap may fall short of a rule before it is reported.
pub const TOLERANCE: f64 = 1.0;

/// The rule a violation breaks, in the order the checker reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DrcRule {
    /// Copper of different nets touches.
    Short,
    /// Copper of different nets is closer than the clearance.
    Clearance,
    /// Copper is closer to the board edge than the edge clearance, or off the board.
    EdgeClearance,
    /// A track, via, or pad is inside a keepout area.
    Keepout,
    TrackWidth,
    ViaDiameter,
    /// A via or pad hole is smaller than the smallest drill.
    HoleSize,
    AnnularRing,
    /// Copper of one net that the ratsnest still has to join.
    Unconnected,
}

impl DrcRule {
    /// The rule's stable identifier.
    pub fn key(self) -> &'static str {
        match self {
            DrcRule::Short => "short",
            DrcRule::Clearance => "clearance",
            DrcRule::EdgeClearance => "edge_clearance",
            DrcRule::Keepout => "keepout",
            DrcRule::TrackWidth => "track_width",
            DrcRule::ViaDiameter => "via_diameter",
            DrcRule::HoleSize => "hole_size",
            DrcRule::AnnularRing => "annular_ring",
            DrcRule::Unconnected => "unconnected",
        }
    }

    /// What a size rule measures, as messages name it.
    fn measure(self) -> &'static str {
        match self {
            DrcRule::TrackWidth => "width",
            DrcRule::ViaDiameter => "diameter",
            DrcRule::HoleSize => "hole",
            _ => "annular ring",
        }
    }
}

/// A board item a violation involves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DrcItem {
    /// A pad, by its footprint and pad number.
    Pad {
        footprint: Uuid,
        number: String,
    },
    Track(Uuid),
    Via(Uuid),
    Zone(Uuid),
}

/// One broken rule, where it is, and what it involves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrcViolation {
    pub rule: DrcRule,
    /// A sentence for the user naming the items and the numbers.
    pub message: String,
    pub position: Point,
    /// The copper layer it is on, when it is on one.
    pub layer: Option<String>,
    pub items: Vec<DrcItem>,
}

/// A piece of copper with what DRC reports about it.
struct Checked {
    copper: CopperItem,
    item: DrcItem,
    /// How messages name it, such as `Track on F.Cu (/OUT)`.
    label: String,
    /// A point on it, for the off-board test.
    anchor: Point,
}

/// An item whose sizes are checked against the minimums.
struct Measured {
    label: String,
    position: Point,
    item: DrcItem,
    layer: Option<String>,
}

impl Measured {
    /// Reports a violation of `rule` to `out` when `value` is below `minimum`.
    fn check(&self, out: &mut Vec<DrcViolation>, rule: DrcRule, value: Nm, minimum: Nm) {
        if value >= minimum {
            return;
        }
        let message = format!(
            "{} {} is {} mm; needs {} mm",
            self.label,
            rule.measure(),
            mm(value.0 as f64),
            mm(minimum.0 as f64)
        );
        out.push(DrcViolation {
            rule,
            message,
            position: self.position,
            layer: self.layer.clone(),
            items: vec![self.item.clone()],
        });
    }
}

/// Every violation on `board` under `rules`, sorted by rule, then by message.
pub fn check_board(board: &Board, rules: &DesignRules) -> Vec<DrcViolation> {
    let checked = checked_copper(board);
    let mut violations = Vec::new();
    check_pairs(&checked, rules, &mut violations);
    check_edges(board, &checked, rules, &mut violations);
    check_keepouts(board, &checked, &mut violations);
    check_sizes(board, rules, &mut violations);
    check_unconnected(board, &mut violations);
    violations.sort_by(|a, b| (a.rule, &a.message).cmp(&(b.rule, &b.message)));
    violations
}

/// The board's copper as DRC sees it: plated pads, tracks, vias, and zone fills.
fn checked_copper(board: &Board) -> Vec<Checked> {
    let mut checked = Vec::new();
    for pad in board_pads(board) {
        if pad.kind == PadKind::NonPlated {
            continue;
        }
        let label = pad_label(&pad);
        let item = pad_id(&pad);
        let anchor = pad.center;
        checked.push(Checked {
            copper: pad_item(pad),
            item,
            label,
            anchor,
        });
    }
    for track in board.tracks() {
        let net = net_label(track.net.as_deref());
        checked.push(Checked {
            copper: track_item(&track),
            item: DrcItem::Track(track.uuid),
            label: format!("Track on {} {net}", track.layer),
            anchor: track.start,
        });
    }
    for via in board.vias() {
        let net = net_label(via.net.as_deref());
        checked.push(Checked {
            copper: via_item(&via),
            item: DrcItem::Via(via.uuid),
            label: format!("Via {net}"),
            anchor: via.position,
        });
    }
    for zone in board.zones() {
        let name = zone_label(zone.name.as_deref(), zone.net.as_deref());
        for (copper, fill) in zone_items(&zone).into_iter().zip(&zone.fills) {
            let Some(&anchor) = fill.points.first() else {
                continue;
            };
            checked.push(Checked {
                copper,
                item: DrcItem::Zone(zone.uuid),
                label: format!("Zone {name} on {}", fill.layer),
                anchor,
            });
        }
    }
    checked
}

/// Shorts and clearance violations between copper of different nets on a shared layer.
fn check_pairs(checked: &[Checked], rules: &DesignRules, out: &mut Vec<DrcViolation>) {
    let items: Vec<CopperItem> = checked.iter().map(|item| item.copper.clone()).collect();
    let index = CopperIndex::new(&items);
    let clearance = rules.clearance;
    let needed = clearance.0 as f64;
    let mut seen: HashSet<(DrcRule, DrcItem, DrcItem)> = HashSet::new();
    for (position, first) in checked.iter().enumerate() {
        let (min, max) = first.copper.shape.bounds();
        let reach = (
            min.offset(-clearance, -clearance),
            max.offset(clearance, clearance),
        );
        let mut near = index.near(reach);
        near.sort_unstable();
        for other in near.into_iter().filter(|&other| other > position) {
            let second = &checked[other];
            let shared = LayerSet(first.copper.layers.0 & second.copper.layers.0);
            if shared.is_empty() || first.item == second.item {
                continue;
            }
            if first.copper.net.is_some() && first.copper.net == second.copper.net {
                continue;
            }
            let (a, b) = (&first.copper.shape, &second.copper.shape);
            let gap = a.distance(b);
            let rule = if a.touches(b) {
                DrcRule::Short
            } else if gap + TOLERANCE < needed {
                DrcRule::Clearance
            } else {
                continue;
            };
            if !seen.insert((rule, first.item.clone(), second.item.clone())) {
                continue;
            }
            let message = if rule == DrcRule::Short {
                format!("Short between {} and {}", first.label, second.label)
            } else {
                format!(
                    "Clearance {} mm between {} and {}; needs {} mm",
                    mm(gap),
                    first.label,
                    second.label,
                    mm(needed)
                )
            };
            out.push(DrcViolation {
                rule,
                message,
                position: between(a, b),
                layer: layer_name(shared),
                items: vec![first.item.clone(), second.item.clone()],
            });
        }
    }
}

/// Copper closer to the board edge than the edge clearance, and copper off the board.
fn check_edges(
    board: &Board,
    checked: &[Checked],
    rules: &DesignRules,
    out: &mut Vec<DrcViolation>,
) {
    let edges: Vec<Shape> = outline_edges(board)
        .into_iter()
        .map(|(a, b)| Shape::stroke(a, b, Nm::ZERO))
        .collect();
    let loops = board_loops(board);
    let needed = rules.edge_clearance.0 as f64;
    let mut seen: HashSet<DrcItem> = HashSet::new();
    for item in checked {
        let shape = &item.copper.shape;
        let nearest = edges
            .iter()
            .map(|edge| (shape.distance(edge), edge))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let found = match nearest {
            Some((gap, edge)) if gap + TOLERANCE < needed => {
                let message = format!(
                    "{} is {} mm from the board edge; needs {} mm",
                    item.label,
                    mm(gap),
                    mm(needed)
                );
                Some((message, between(shape, edge)))
            }
            _ => off_board(item, loops.as_deref()),
        };
        let Some((message, position)) = found else {
            continue;
        };
        if !seen.insert(item.item.clone()) {
            continue;
        }
        out.push(DrcViolation {
            rule: DrcRule::EdgeClearance,
            message,
            position,
            layer: layer_name(item.copper.layers),
            items: vec![item.item.clone()],
        });
    }
}

/// The message and position for `item` when it lies outside the board's `loops`.
fn off_board(item: &Checked, loops: Option<&[Vec<Point>]>) -> Option<(String, Point)> {
    if inside_board(item.anchor, loops?) {
        return None;
    }
    Some((format!("{} is outside the board", item.label), item.anchor))
}

/// Tracks, vias, and pads inside a keepout area on one of its layers.
fn check_keepouts(board: &Board, checked: &[Checked], out: &mut Vec<DrcViolation>) {
    for zone in board.zones().into_iter().filter(|zone| zone.keepout) {
        let layers = LayerSet::named(zone.layers.iter().map(String::as_str));
        let area = Shape::polygon(zone.outline.clone());
        let name = match zone.name.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => format!("keepout {name}"),
            None => "a keepout area".to_owned(),
        };
        for item in checked {
            if matches!(item.item, DrcItem::Zone(_)) {
                continue;
            }
            let shared = LayerSet(item.copper.layers.0 & layers.0);
            if shared.is_empty() || !item.copper.shape.touches(&area) {
                continue;
            }
            out.push(DrcViolation {
                rule: DrcRule::Keepout,
                message: format!("{} is inside {name}", item.label),
                position: between(&item.copper.shape, &area),
                layer: layer_name(shared),
                items: vec![item.item.clone(), DrcItem::Zone(zone.uuid)],
            });
        }
    }
}

/// Tracks narrower than the minimum width, and vias and pads whose size, hole, or annular
/// ring is below the minimum.
fn check_sizes(board: &Board, rules: &DesignRules, out: &mut Vec<DrcViolation>) {
    for track in board.tracks() {
        let net = net_label(track.net.as_deref());
        let measured = Measured {
            label: format!("Track on {} {net}", track.layer),
            position: midpoint(track.start, track.end),
            item: DrcItem::Track(track.uuid),
            layer: Some(track.layer.clone()),
        };
        measured.check(out, DrcRule::TrackWidth, track.width, rules.min_track_width);
    }
    for via in board.vias() {
        let net = net_label(via.net.as_deref());
        let measured = Measured {
            label: format!("Via {net}"),
            position: via.position,
            item: DrcItem::Via(via.uuid),
            layer: None,
        };
        let ring = Nm((via.size.0 - via.drill.0) / 2);
        measured.check(out, DrcRule::ViaDiameter, via.size, rules.min_via_diameter);
        measured.check(out, DrcRule::HoleSize, via.drill, rules.min_via_drill);
        measured.check(out, DrcRule::AnnularRing, ring, rules.min_annular_ring);
    }
    for pad in board_pads(board) {
        let Some((width, height)) = pad.drill else {
            continue;
        };
        if pad.kind != PadKind::ThroughHole {
            continue;
        }
        let measured = Measured {
            label: pad_label(&pad),
            position: pad.center,
            item: pad_id(&pad),
            layer: None,
        };
        let hole = width.min(height);
        let across = (pad.size.0.0 - width.0).min(pad.size.1.0 - height.0);
        let ring = Nm(across / 2);
        measured.check(out, DrcRule::HoleSize, hole, rules.min_via_drill);
        measured.check(out, DrcRule::AnnularRing, ring, rules.min_annular_ring);
    }
}

/// One violation for each line of the ratsnest: a connection still to be routed.
fn check_unconnected(board: &Board, out: &mut Vec<DrcViolation>) {
    for line in Ratsnest::new(board).lines() {
        let dx = (line.to.x.0 - line.from.x.0) as f64;
        let dy = (line.to.y.0 - line.from.y.0) as f64;
        let message = format!(
            "Unrouted connection on net {}, {} mm long",
            line.net,
            mm(dx.hypot(dy))
        );
        out.push(DrcViolation {
            rule: DrcRule::Unconnected,
            message,
            position: midpoint(line.from, line.to),
            layer: None,
            items: Vec::new(),
        });
    }
}

/// The point halfway between the closest points of two shapes.
fn between(a: &Shape, b: &Shape) -> Point {
    let (p, q) = nearest_points(&a.core, &b.core);
    midpoint(p, q)
}

/// The point halfway between `a` and `b`, rounded toward zero.
fn midpoint(a: Point, b: Point) -> Point {
    Point::new(Nm((a.x.0 + b.x.0) / 2), Nm((a.y.0 + b.y.0) / 2))
}

/// The name of the first copper layer in `layers`.
fn layer_name(layers: LayerSet) -> Option<String> {
    let position = (0..32_u32).find(|&bit| layers.0 & (1 << bit) != 0)?;
    Some(match position {
        0 => "F.Cu".to_owned(),
        31 => "B.Cu".to_owned(),
        inner => format!("In{inner}.Cu"),
    })
}

/// How messages name a pad: `Pad R1-2 (GND)`.
fn pad_label(pad: &PadCopper) -> String {
    let net = net_label(pad.net.as_deref());
    format!("Pad {}-{} {net}", pad.reference, pad.number)
}

/// The violation item for a pad.
fn pad_id(pad: &PadCopper) -> DrcItem {
    DrcItem::Pad {
        footprint: pad.footprint,
        number: pad.number.clone(),
    }
}

/// How messages name a net: `(GND)`, or `(no net)`.
fn net_label(net: Option<&str>) -> String {
    match net {
        Some(net) => format!("({net})"),
        None => "(no net)".to_owned(),
    }
}

/// How messages name a zone: by its name, or its net in parentheses.
fn zone_label(name: Option<&str>, net: Option<&str>) -> String {
    match name.filter(|name| !name.is_empty()) {
        Some(name) => name.to_owned(),
        None => net_label(net),
    }
}

/// `nanometers` in millimeters with up to four decimals, without trailing zeros.
fn mm(nanometers: f64) -> String {
    let text = format!("{:.4}", nanometers / 1_000_000.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        return "0".to_owned();
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millimeters_drop_trailing_zeros() {
        assert_eq!(mm(200_000.0), "0.2");
        assert_eq!(mm(1_000_000.0), "1");
        assert_eq!(mm(123_456.0), "0.1235");
        assert_eq!(mm(0.0), "0");
    }

    #[test]
    fn layer_names_follow_the_stack() {
        assert_eq!(layer_name(LayerSet(1)).as_deref(), Some("F.Cu"));
        assert_eq!(layer_name(LayerSet(1 << 31)).as_deref(), Some("B.Cu"));
        assert_eq!(layer_name(LayerSet(0b110)).as_deref(), Some("In1.Cu"));
        assert_eq!(layer_name(LayerSet::EMPTY), None);
    }
}
