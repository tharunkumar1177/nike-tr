//! Excellon drill files: one for plated holes (through-hole pads and vias) and one for
//! non-plated holes, in metric decimal millimeters. Oval holes are routed slots.

use tron_core::copper::{PadCopper, PadKind};
use tron_core::geometry::rotate;
use tron_core::{Board, Nm, Point};

use crate::gerber::Provenance;
use crate::number::mm_decimal;

/// One hole: a round hole when `start` and `end` are the same point, else a slot of the
/// tool's diameter routed from `start` to `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hole {
    pub start: Point,
    pub end: Point,
    pub diameter: Nm,
}

/// The plated and the non-plated holes of the board, pads first in file order, then vias.
pub fn holes(board: &Board, pads: &[PadCopper]) -> (Vec<Hole>, Vec<Hole>) {
    let mut plated = Vec::new();
    let mut non_plated = Vec::new();
    for pad in pads {
        let Some(hole) = pad_hole(pad) else {
            continue;
        };
        match pad.kind {
            PadKind::ThroughHole => plated.push(hole),
            PadKind::NonPlated => non_plated.push(hole),
            PadKind::Smd | PadKind::Connect => {}
        }
    }
    for via in board.vias() {
        if via.drill.0 > 0 {
            plated.push(Hole {
                start: via.position,
                end: via.position,
                diameter: via.drill,
            });
        }
    }
    (plated, non_plated)
}

/// The hole of a pad: round, or an oval turned with the pad, as a slot along its long side.
fn pad_hole(pad: &PadCopper) -> Option<Hole> {
    let (width, height) = pad.drill?;
    if width.0 <= 0 || height.0 <= 0 {
        return None;
    }
    if width == height {
        return Some(Hole {
            start: pad.center,
            end: pad.center,
            diameter: width,
        });
    }
    let half = Nm((width.0 - height.0).abs() / 2);
    let along = if width > height {
        Point::new(half, Nm::ZERO)
    } else {
        Point::new(Nm::ZERO, half)
    };
    let along = rotate(along, pad.rotation);
    Some(Hole {
        start: pad.center.offset(-along.x, -along.y),
        end: pad.center.offset(along.x, along.y),
        diameter: width.min(height),
    })
}

/// `X<x>Y<y>` in millimeters, with Y negated so the drill file lines up with the Gerbers.
fn xy(point: Point) -> String {
    format!("X{}Y{}", mm_decimal(point.x), mm_decimal(-point.y))
}

/// The text of an Excellon file for `holes` on a board with `copper` copper layers. Tools
/// are numbered from the smallest diameter up.
pub fn write(holes: &[Hole], plated: bool, copper: usize, provenance: &Provenance) -> String {
    let Provenance { version, created } = provenance;
    let function = if plated {
        format!("Plated,1,{copper},PTH")
    } else {
        format!("NonPlated,1,{copper},NPTH")
    };
    let mut diameters: Vec<Nm> = holes.iter().map(|hole| hole.diameter).collect();
    diameters.sort();
    diameters.dedup();
    let mut lines = vec![
        "M48".to_owned(),
        format!("; DRILL file {{Tron {version}}} date {created}"),
        "; FORMAT={-:-/ absolute / metric / decimal}".to_owned(),
        format!("; #@! TF.CreationDate,{created}"),
        format!("; #@! TF.GenerationSoftware,Tron,Tron,{version}"),
        format!("; #@! TF.FileFunction,{function}"),
        "FMAT,2".to_owned(),
        "METRIC".to_owned(),
    ];
    for (index, diameter) in diameters.iter().enumerate() {
        lines.push(format!("T{}C{}", index + 1, mm_decimal(*diameter)));
    }
    lines.extend(["%".to_owned(), "G90".to_owned(), "G05".to_owned()]);
    for (index, diameter) in diameters.iter().enumerate() {
        lines.push(format!("T{}", index + 1));
        for hole in holes.iter().filter(|hole| hole.diameter == *diameter) {
            if hole.start == hole.end {
                lines.push(xy(hole.start));
            } else {
                lines.push(format!("{}G85{}", xy(hole.start), xy(hole.end)));
            }
        }
    }
    lines.push("M30".to_owned());
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: i64, y: i64) -> Point {
        Point::new(Nm(x), Nm(y))
    }

    #[test]
    fn holes_group_by_tool_and_slots_route() {
        let holes = [
            Hole {
                start: point(25_000_000, 15_000_000),
                end: point(25_000_000, 15_000_000),
                diameter: Nm(700_000),
            },
            Hole {
                start: point(5_000_000, 15_000_000),
                end: point(5_000_000, 15_000_000),
                diameter: Nm(300_000),
            },
            Hole {
                start: point(1_000_000, 2_000_000),
                end: point(1_000_000, 3_000_000),
                diameter: Nm(700_000),
            },
        ];
        let provenance = Provenance {
            version: "1.2.3".to_owned(),
            created: "2026-11-29T00:00:00+00:00".to_owned(),
        };
        let expected = "M48
; DRILL file {Tron 1.2.3} date 2026-11-29T00:00:00+00:00
; FORMAT={-:-/ absolute / metric / decimal}
; #@! TF.CreationDate,2026-11-29T00:00:00+00:00
; #@! TF.GenerationSoftware,Tron,Tron,1.2.3
; #@! TF.FileFunction,Plated,1,4,PTH
FMAT,2
METRIC
T1C0.3
T2C0.7
%
G90
G05
T1
X5.0Y-15.0
T2
X25.0Y-15.0
X1.0Y-2.0G85X1.0Y-3.0
M30
";
        assert_eq!(write(&holes, true, 4, &provenance), expected);
    }
}
