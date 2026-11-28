//! Zone fill: the copper each zone pours, computed with `i_overlay`'s 64-bit integer engine
//! so the result is exact and the same on every run.
//!
//! A zone layer starts as the zone outline inside the board. Copper of other nets is cut
//! away with the larger of the zone and board clearances around it, the board edge with the
//! edge clearance, rule areas entirely, and the fills of higher-priority zones of other nets
//! with the clearance. Same-net pads join through thermal reliefs (a gap crossed by four
//! spokes), solid copper, or not at all, as the zone says; same-net tracks and vias join
//! solid. Necks narrower than the zone's minimum width are opened, then islands that touch
//! no copper of the zone's net are removed. Grown shapes are polygons circumscribed about
//! their true outline, plus a small margin for rounding, so a fill never comes closer to
//! other copper than its clearance.
//!
//! KiCad's `filled_polygon` is one outline without holes, so each filled area with holes is
//! cut along vertical lines through its holes into pieces without any.

use std::f64::consts::{FRAC_PI_2, TAU};

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay::{Overlay, ShapeType};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::i_float::int::angle::Angle as TurnAngle;
use i_overlay::i_float::int::point::IntPoint;
use i_overlay::i_shape::int::shape::{IntShape, IntShapes};
use i_overlay::i_shape::source::int::resource::IntShapeResource;
use i_overlay::mesh::int::arc::ArcOptions;
use i_overlay::mesh::int::outline::offset::IntOutlineOffset;
use i_overlay::mesh::int::style::{IntLineJoin, IntOutlineStyle};
use uuid::Uuid;

use crate::board::Board;
use crate::copper::{LayerSet, PadCopper, PadKind, board_pads};
use crate::design_rules::DesignRules;
use crate::geometry::{
    Bounds, Core, Shape, bounds_overlap, circle_polygon, doubled_area, edges, points_bounds,
    rectangle, rotate,
};
use crate::outline::{board_loops, outline_edges};
use crate::route::{PadConnection, Zone, ZoneFill};
use crate::units::{Nm, Point};

/// One closed path in the overlay engine's coordinates.
type Contour = Vec<IntPoint<i64>>;
/// Areas with holes, as the overlay engine returns them: each shape is an outline
/// (counterclockwise) followed by its holes (clockwise).
type Areas = IntShapes<i64>;

/// Sides of the polygon that stands for a full circle.
const CIRCLE_SIDES: usize = 32;
/// Extra clearance that absorbs rounding to whole nanometers.
const ROUNDING_MARGIN: Nm = Nm(10);
/// The most cuts one filled area gets while its holes are removed.
const MAX_CUTS: usize = 100_000;
/// The largest angle between the points of a rounded corner when necks are opened: 1/64
/// of a turn.
const ROUND_STEP: TurnAngle = TurnAngle::from_bits(1 << 26);

/// Pads, tracks, and vias on the board: the copper zones pour around.
struct FixedCopper {
    net: Option<String>,
    layers: LayerSet,
    shape: Shape,
    bounds: Bounds,
    /// The pad, for pads; thermal reliefs and connection modes need its kind and size.
    pad: Option<PadCopper>,
}

/// A zone's fill on one layer, kept while lower-priority zones are filled.
struct Poured {
    net: Option<String>,
    layer: String,
    pieces: Vec<Vec<Point>>,
}

/// The fills of every copper zone on `board`, by zone UUID, in the order the zones appear
/// in the file. Rule areas are left out. Zones fill from the highest priority down, and a
/// zone ties with an earlier one of the same priority by losing to it.
pub fn fill_zones(board: &Board, rules: &DesignRules) -> Vec<(Uuid, Vec<ZoneFill>)> {
    let copper = fixed_copper(board);
    let zones = board.zones();
    let board_area = board_loops(board).map(|loops| board_region(&loops));
    let edge_knockouts: Vec<Contour> = outline_edges(board)
        .into_iter()
        .map(|(a, b)| capsule(a, b, rules.edge_clearance + ROUNDING_MARGIN))
        .collect();
    let layers = board.copper_layer_names();
    let mut order: Vec<usize> = (0..zones.len())
        .filter(|&index| !zones[index].keepout)
        .collect();
    order.sort_by_key(|&index| (std::cmp::Reverse(zones[index].priority), index));
    let mut poured: Vec<Poured> = Vec::new();
    let mut fills: Vec<Option<Vec<ZoneFill>>> = vec![None; zones.len()];
    for index in order {
        let zone = &zones[index];
        let mut zone_fills = Vec::new();
        for layer in zone.layers.iter().filter(|layer| layers.contains(layer)) {
            let context = LayerContext {
                zone,
                layer,
                rules,
                copper: &copper,
                keepouts: &zones,
                poured: &poured,
                board_area: board_area.as_ref(),
                edge_knockouts: &edge_knockouts,
            };
            let pieces = context.fill();
            for points in &pieces {
                zone_fills.push(ZoneFill {
                    layer: layer.clone(),
                    points: points.clone(),
                });
            }
            poured.push(Poured {
                net: zone.net.clone(),
                layer: layer.clone(),
                pieces,
            });
        }
        fills[index] = Some(zone_fills);
    }
    zones
        .iter()
        .zip(fills)
        .filter_map(|(zone, fill)| Some((zone.uuid, fill?)))
        .collect()
}

/// Everything one zone layer's fill depends on.
struct LayerContext<'a> {
    zone: &'a Zone,
    layer: &'a str,
    rules: &'a DesignRules,
    copper: &'a [FixedCopper],
    /// Every zone on the board; the rule areas among them are kept clear.
    keepouts: &'a [Zone],
    /// The fills of the zones that filled before this one.
    poured: &'a [Poured],
    board_area: Option<&'a Areas>,
    edge_knockouts: &'a [Contour],
}

impl LayerContext<'_> {
    /// The filled pieces of the zone on the layer, each without holes.
    fn fill(&self) -> Vec<Vec<Point>> {
        let mut area = region(&[contour(&self.zone.outline)]);
        if let Some(board) = self.board_area {
            area = combine(&area, board, OverlayRule::Intersect);
        }
        if area.is_empty() {
            return Vec::new();
        }
        let blocked = self.knockouts();
        let mut fill = combine(&area, &blocked, OverlayRule::Difference);
        fill = opened(&fill, self.zone.min_thickness);
        let spokes = self.spokes(&area, &fill);
        if !spokes.is_empty() {
            fill = combine(&fill, &spokes, OverlayRule::Union);
        }
        let mut pieces = Vec::new();
        for shape in fill {
            if self.connected(&shape) {
                without_holes(shape, &mut pieces);
            }
        }
        pieces
            .iter()
            .map(|piece| piece.iter().map(board_point).collect())
            .collect()
    }

    /// The clearance the zone keeps from copper of other nets.
    fn clearance(&self) -> Nm {
        self.zone.clearance.max(self.rules.clearance) + ROUNDING_MARGIN
    }

    /// How the zone joins `pad`, a pad of its own net.
    fn connection(&self, pad: &PadCopper) -> PadConnection {
        match self.zone.connection {
            PadConnection::ThermalThroughHoleOnly if pad.kind == PadKind::ThroughHole => {
                PadConnection::Thermal
            }
            PadConnection::ThermalThroughHoleOnly => PadConnection::Solid,
            connection => connection,
        }
    }

    /// Whether `item`, on the layer, carries the zone's net.
    fn same_net(&self, item: &FixedCopper) -> bool {
        self.zone.net.is_some() && item.net == self.zone.net
    }

    /// Everything the fill must stay clear of except the spokes' own pads: other-net copper
    /// grown by the clearance, same-net pads by their thermal gap or clearance, the board
    /// edge, rule areas, and the fills of zones of other nets that filled first.
    fn knockouts(&self) -> Vec<Contour> {
        let mut blocked = self.other_net_knockouts();
        for item in self.on_layer() {
            let Some(pad) = item.pad.as_ref().filter(|_| self.same_net(item)) else {
                continue;
            };
            let gap = match self.connection(pad) {
                PadConnection::Solid => continue,
                PadConnection::None => self.clearance(),
                _ => self.zone.thermal_gap + ROUNDING_MARGIN,
            };
            blocked.extend(grown(&item.shape, gap));
        }
        blocked
    }

    /// The knockouts that spokes must stay clear of too: everything in [`Self::knockouts`]
    /// except same-net pads.
    fn other_net_knockouts(&self) -> Vec<Contour> {
        let clearance = self.clearance();
        let mut blocked: Vec<Contour> = self.edge_knockouts.to_vec();
        for item in self.on_layer().filter(|item| !self.same_net(item)) {
            blocked.extend(grown(&item.shape, clearance));
        }
        for keepout in self.keepouts.iter().filter(|zone| zone.keepout) {
            if keepout.layers.iter().any(|layer| layer == self.layer) {
                blocked.push(contour(&keepout.outline));
            }
        }
        let other_zones = self
            .poured
            .iter()
            .filter(|poured| poured.layer == self.layer && poured.net != self.zone.net);
        for poured in other_zones {
            for piece in &poured.pieces {
                blocked.extend(grown(&Shape::polygon(piece.clone()), clearance));
            }
        }
        blocked
    }

    /// The copper on the zone's layer.
    fn on_layer(&self) -> impl Iterator<Item = &FixedCopper> {
        self.copper
            .iter()
            .filter(|item| item.layers.contains(self.layer))
    }

    /// The thermal spokes of the zone's thermally joined pads that reach `fill`, clipped to
    /// `area` and kept clear of other copper.
    fn spokes(&self, area: &Areas, fill: &Areas) -> Areas {
        if fill.is_empty() {
            return Vec::new();
        }
        let mut clear: Option<Vec<Contour>> = None;
        let mut kept: Vec<Contour> = Vec::new();
        for item in self.on_layer().filter(|item| self.same_net(item)) {
            let Some(pad) = &item.pad else {
                continue;
            };
            if self.connection(pad) != PadConnection::Thermal {
                continue;
            }
            let clear = clear.get_or_insert_with(|| self.other_net_knockouts());
            for spoke in pad_spokes(pad, self.zone.thermal_gap, self.zone.thermal_spoke) {
                let inside = combine(&spoke, area, OverlayRule::Intersect);
                let spoke = combine(&inside, &*clear, OverlayRule::Difference);
                if !combine(&spoke, fill, OverlayRule::Intersect).is_empty() {
                    kept.extend(spoke.into_iter().flatten());
                }
            }
        }
        if kept.is_empty() {
            return Vec::new();
        }
        region_nonzero(&kept)
    }

    /// Whether the filled `shape` touches copper of the zone's net on the layer. A zone
    /// without a net keeps every island.
    fn connected(&self, shape: &IntShape<i64>) -> bool {
        if self.zone.net.is_none() {
            return true;
        }
        let Some(outer) = shape.first() else {
            return false;
        };
        let points: Vec<Point> = outer.iter().map(board_point).collect();
        let Some(bounds) = points_bounds(&points) else {
            return false;
        };
        let island = Shape::polygon(points);
        self.on_layer()
            .filter(|item| self.same_net(item) && bounds_overlap(item.bounds, bounds))
            .any(|item| item.shape.touches(&island))
    }
}

/// The pads, tracks, and vias of `board` with their nets and layers.
fn fixed_copper(board: &Board) -> Vec<FixedCopper> {
    let mut copper = Vec::new();
    for pad in board_pads(board) {
        copper.push(FixedCopper {
            net: pad.net.clone(),
            layers: pad.layers,
            bounds: pad.shape.bounds(),
            shape: pad.shape.clone(),
            pad: Some(pad),
        });
    }
    for track in board.tracks() {
        let shape = Shape::stroke(track.start, track.end, track.width);
        copper.push(FixedCopper {
            net: track.net,
            layers: LayerSet::named([track.layer.as_str()]),
            bounds: shape.bounds(),
            shape,
            pad: None,
        });
    }
    for via in board.vias() {
        let shape = Shape::disc(via.position, Nm(via.size.0 / 2));
        copper.push(FixedCopper {
            net: via.net,
            layers: LayerSet::span(&via.layers.0, &via.layers.1),
            bounds: shape.bounds(),
            shape,
            pad: None,
        });
    }
    copper
}

/// The four spokes of a thermal relief on `pad`: bars `width` wide from its center out
/// across the `gap` and as far again into the fill, along the pad's axes, or diagonally for
/// round pads as KiCad does.
fn pad_spokes(pad: &PadCopper, gap: Nm, width: Nm) -> Vec<Contour> {
    let round = matches!(pad.shape.core, Core::Point(_));
    let base = pad.rotation + if round { 450 } else { 0 };
    let mut spokes = Vec::with_capacity(4);
    for turn in 0..4 {
        let across = if round || turn % 2 == 0 {
            pad.size.0
        } else {
            pad.size.1
        };
        let reach = Nm(across.0 / 2 + gap.0 + width.0);
        let angle = base + 900 * turn;
        let middle = rotate(Point::new(Nm(reach.0 / 2), Nm::ZERO), angle);
        let center = pad.center.offset(middle.x, middle.y);
        spokes.push(contour(&rectangle(center, reach, width, angle)));
    }
    spokes
}

/// The polygons that together cover `shape` grown by `by`, each counterclockwise: a disc,
/// a capsule, or a polygon with a capsule along each edge.
fn grown(shape: &Shape, by: Nm) -> Vec<Contour> {
    let radius = shape.radius + by;
    match &shape.core {
        Core::Point(center) if radius > Nm::ZERO => {
            vec![contour(&circle_polygon(*center, radius, CIRCLE_SIDES))]
        }
        Core::Segment(a, b) if radius > Nm::ZERO => vec![capsule(*a, *b, radius)],
        Core::Polygon(points) if points.len() >= 3 => {
            let mut parts = vec![contour(points)];
            if radius > Nm::ZERO {
                for (a, b) in edges(points) {
                    parts.push(capsule(a, b, radius));
                }
            }
            parts
        }
        _ => Vec::new(),
    }
}

/// A counterclockwise polygon around every point within `radius` of the segment `ab`, its
/// round ends circumscribed so it never falls short of the true shape.
fn capsule(a: Point, b: Point, radius: Nm) -> Contour {
    let dx = (b.x.0 - a.x.0) as f64;
    let dy = (b.y.0 - a.y.0) as f64;
    let heading = if dx == 0.0 && dy == 0.0 {
        0.0
    } else {
        dy.atan2(dx)
    };
    let half = CIRCLE_SIDES / 2;
    let step = TAU / CIRCLE_SIDES as f64;
    let outer = radius.0 as f64 / (step / 2.0).cos();
    let mut points = Vec::with_capacity(2 * (half + 1));
    for (end, first) in [(b, heading - FRAC_PI_2), (a, heading + FRAC_PI_2)] {
        for index in 0..=half {
            let angle = first + step * index as f64;
            points.push(IntPoint {
                x: end.x.0 + (outer * angle.cos()).round() as i64,
                y: end.y.0 + (outer * angle.sin()).round() as i64,
            });
        }
    }
    points
}

/// A board point in the overlay engine's coordinates.
fn int_point(point: &Point) -> IntPoint<i64> {
    IntPoint {
        x: point.x.0,
        y: point.y.0,
    }
}

/// A point from the overlay engine on the board.
fn board_point(point: &IntPoint<i64>) -> Point {
    Point::new(Nm(point.x), Nm(point.y))
}

/// `points` as a counterclockwise contour.
fn contour(points: &[Point]) -> Contour {
    let mut contour: Contour = points.iter().map(int_point).collect();
    if doubled_area(points) < 0 {
        contour.reverse();
    }
    contour
}

/// The area inside the board outline's closed `loops`.
fn board_region(loops: &[Vec<Point>]) -> Areas {
    let contours: Vec<Contour> = loops
        .iter()
        .map(|path| path.iter().map(int_point).collect())
        .collect();
    region(&contours)
}

/// The area inside an odd number of `contours`.
fn region(contours: &[Contour]) -> Areas {
    let mut overlay = Overlay::<i64>::new(0);
    overlay.add_source(contours, ShapeType::Subject);
    overlay.overlay(OverlayRule::Subject, FillRule::EvenOdd)
}

/// The area inside any of the counterclockwise `contours`.
fn region_nonzero(contours: &[Contour]) -> Areas {
    let mut overlay = Overlay::<i64>::new(0);
    overlay.add_source(contours, ShapeType::Subject);
    overlay.overlay(OverlayRule::Subject, FillRule::NonZero)
}

/// `rule` applied to `subject` and `clip`, counting every enclosed area.
fn combine<A, B>(subject: &A, clip: &B, rule: OverlayRule) -> Areas
where
    A: IntShapeResource<i64> + ?Sized,
    B: IntShapeResource<i64> + ?Sized,
{
    let mut overlay = Overlay::<i64>::new(0);
    overlay.add_source(subject, ShapeType::Subject);
    overlay.add_source(clip, ShapeType::Clip);
    overlay.overlay(rule, FillRule::NonZero)
}

/// `fill` with every part narrower than `width` removed: shrunk by half the width, grown
/// back, and kept inside the original.
fn opened(fill: &Areas, width: Nm) -> Areas {
    let half = width.0 / 2;
    if half <= 0 || fill.is_empty() {
        return fill.clone();
    }
    let join = IntLineJoin::Round(ArcOptions {
        max_step: ROUND_STEP,
        rotation_precision: 5,
    });
    let shrink = IntOutlineStyle::new(-half).line_join(join);
    let grow = IntOutlineStyle::new(half).line_join(join);
    let Ok(shrunk) = fill.outline(&shrink) else {
        return fill.clone();
    };
    let Ok(regrown) = shrunk.outline(&grow) else {
        return fill.clone();
    };
    combine(&regrown, fill, OverlayRule::Intersect)
}

/// Adds `shape`, an outline and its holes, to `pieces` as outlines without holes, cutting
/// it along a vertical line through the middle of a hole until none is left. A hole too
/// thin to cut through is filled.
fn without_holes(shape: IntShape<i64>, pieces: &mut Vec<Contour>) {
    let mut pending = vec![shape];
    let mut cuts = 0;
    while let Some(mut shape) = pending.pop() {
        if shape.len() < 2 || cuts >= MAX_CUTS {
            pieces.extend(shape.into_iter().take(1));
            continue;
        }
        let (low, high) = x_range(&shape[1]);
        if high - low < 2 {
            shape.remove(1);
            pending.push(shape);
            continue;
        }
        cuts += 1;
        let cut = low + (high - low) / 2;
        let (left, right) = x_range(&shape[0]);
        let (top, bottom) = y_range(&shape[0]);
        for (from, to) in [(left, cut), (cut, right)] {
            let band = vec![
                IntPoint { x: from, y: top },
                IntPoint { x: to, y: top },
                IntPoint { x: to, y: bottom },
                IntPoint { x: from, y: bottom },
            ];
            pending.extend(combine(&shape, &band, OverlayRule::Intersect));
        }
    }
}

/// The smallest and largest x of `contour`.
fn x_range(contour: &Contour) -> (i64, i64) {
    let low = contour.iter().map(|p| p.x).min().unwrap_or_default();
    let high = contour.iter().map(|p| p.x).max().unwrap_or_default();
    (low, high)
}

/// The smallest and largest y of `contour`.
fn y_range(contour: &Contour) -> (i64, i64) {
    let low = contour.iter().map(|p| p.y).min().unwrap_or_default();
    let high = contour.iter().map(|p| p.y).max().unwrap_or_default();
    (low, high)
}
