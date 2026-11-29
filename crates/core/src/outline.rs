//! The board outline: the polygon Tron edits it as, and the edges and loops zone fill and
//! DRC measure against.
//!
//! Tron edits the `Edge.Cuts` outline as a single `gr_poly`. A polygon is accepted when it
//! has at least three distinct corners, encloses an area, stays inside KiCad's 32-bit
//! nanometer range, and no edge crosses or touches an edge it doesn't share a corner with.
//! The same check applies to zone outlines. All of it uses exact integer arithmetic. Any
//! `Edge.Cuts` graphics can be read back as straight edges, arcs and circles as chords.

use uuid::Uuid;

use crate::board::{Board, MAX_COORDINATE, OutlineShape};
use crate::geometry::point_in_polygon;
use crate::kicad::mm_text;
use crate::sexpr::SExpr;
use crate::units::{Nm, Point};
use crate::wiring::{uuid_node, xy_node};

/// The most corners an edited outline can have.
pub const MAX_OUTLINE_POINTS: usize = 1024;

/// KiCad's default line width on `Edge.Cuts`.
pub const EDGE_CUTS_WIDTH: Nm = Nm(50_000);

/// The corners of the board outline through `points`, as [`validate_shape`] checks them.
pub fn validate_polygon(points: &[Point]) -> Result<Vec<Point>, String> {
    validate_shape(points, "board outline")
}

/// The corners of the polygon through `points`, without a closing point that repeats the
/// first or consecutive duplicates. Fails with a message for the user, naming the polygon
/// `what`, when it is not one simple closed shape.
pub fn validate_shape(points: &[Point], what: &str) -> Result<Vec<Point>, String> {
    let mut corners: Vec<Point> = Vec::with_capacity(points.len());
    for point in points {
        if corners.last() != Some(point) {
            corners.push(*point);
        }
    }
    while corners.len() > 1 && corners.first() == corners.last() {
        corners.pop();
    }
    if corners.len() < 3 {
        return Err(format!("The {what} needs at least three corners."));
    }
    if corners.len() > MAX_OUTLINE_POINTS {
        return Err(format!(
            "The {what} can have at most {MAX_OUTLINE_POINTS} points."
        ));
    }
    if let Some(point) = corners.iter().find(|point| !fits(**point)) {
        return Err(format!(
            "The {what} at ({}, {}) mm is outside the ±{} mm area KiCad boards can hold",
            mm_text(point.x),
            mm_text(point.y),
            mm_text(MAX_COORDINATE)
        ));
    }
    if collinear(&corners) {
        return Err(format!("The {what} must enclose an area."));
    }
    if self_intersects(&corners) {
        return Err(format!("The {what} must not cross itself."));
    }
    Ok(corners)
}

/// The `Edge.Cuts` polygon through `corners`, as KiCad 10 writes it.
pub fn outline_node(corners: &[Point], uuid: Uuid) -> SExpr {
    let width = SExpr::atom(mm_text(EDGE_CUTS_WIDTH));
    SExpr::node(
        "gr_poly",
        vec![
            SExpr::node("pts", corners.iter().copied().map(xy_node).collect()),
            SExpr::node(
                "stroke",
                vec![
                    SExpr::node("width", vec![width]),
                    SExpr::node("type", vec![SExpr::atom("default")]),
                ],
            ),
            SExpr::node("fill", vec![SExpr::atom("no")]),
            SExpr::node("layer", vec![SExpr::string("Edge.Cuts")]),
            uuid_node(uuid),
        ],
    )
}

/// The most a chord of a polygonized `Edge.Cuts` arc or circle strays from the curve.
pub const CURVE_TOLERANCE: Nm = Nm(1_000);

/// The straight edges of every `Edge.Cuts` graphic, with arcs and circles split into chords
/// within [`CURVE_TOLERANCE`] of the curve. Zone fill and DRC measure the board edge
/// against these same edges, so a fill never fails the edge check.
pub fn outline_edges(board: &Board) -> Vec<(Point, Point)> {
    let mut edges = Vec::new();
    for graphic in board.edge_cuts() {
        let path = graphic_path(&graphic.shape);
        let closed = matches!(
            graphic.shape,
            OutlineShape::Rect { .. } | OutlineShape::Circle { .. } | OutlineShape::Polygon { .. }
        );
        edges.extend(path.windows(2).map(|pair| (pair[0], pair[1])));
        if closed && let (Some(&first), Some(&last)) = (path.first(), path.last()) {
            edges.push((last, first));
        }
    }
    edges
}

/// The closed loops the `Edge.Cuts` graphics form: closed shapes as they are, and lines and
/// arcs joined end to end. The board is inside an odd number of loops. `None` when there are
/// no graphics or a line or arc doesn't close into a loop.
pub fn board_loops(board: &Board) -> Option<Vec<Vec<Point>>> {
    let mut loops = Vec::new();
    let mut open: Vec<Vec<Point>> = Vec::new();
    for graphic in board.edge_cuts() {
        let path = graphic_path(&graphic.shape);
        match graphic.shape {
            OutlineShape::Line { .. } | OutlineShape::Arc { .. } => open.push(path),
            _ => loops.push(path),
        }
    }
    while let Some(mut chain) = open.pop() {
        loop {
            let (start, end) = (chain[0], chain[chain.len() - 1]);
            if chain.len() > 2 && start == end {
                chain.pop();
                loops.push(chain);
                break;
            }
            let next = open
                .iter()
                .position(|path| path[0] == end || path[path.len() - 1] == end)?;
            let mut path = open.swap_remove(next);
            if path[0] != end {
                path.reverse();
            }
            chain.extend(path.into_iter().skip(1));
        }
    }
    loops.retain(|path| path.len() >= 3);
    (!loops.is_empty()).then_some(loops)
}

/// Whether `point` is on the board inside `loops`, by the even-odd rule.
pub fn inside_board(point: Point, loops: &[Vec<Point>]) -> bool {
    let inside = loops
        .iter()
        .filter(|path| point_in_polygon(point, path))
        .count();
    inside % 2 == 1
}

/// The points along one graphic, from its start, with arcs and circles split into chords
/// within [`CURVE_TOLERANCE`]. Closed shapes don't repeat their first point.
pub fn graphic_path(shape: &OutlineShape) -> Vec<Point> {
    match *shape {
        OutlineShape::Line { start, end } => vec![start, end],
        OutlineShape::Arc { start, mid, end } => arc_path(start, mid, end),
        OutlineShape::Rect { start, end } => vec![
            start,
            Point::new(end.x, start.y),
            end,
            Point::new(start.x, end.y),
        ],
        OutlineShape::Circle { center, end } => circle_path(center, end),
        OutlineShape::Polygon { ref points } => points.clone(),
    }
}

/// The largest angle one chord of a circle of `radius` nanometers may span to stay within
/// [`CURVE_TOLERANCE`], at most a quarter turn.
fn chord_step(radius: f64) -> f64 {
    let tolerance = CURVE_TOLERANCE.0 as f64;
    if radius <= tolerance {
        return std::f64::consts::FRAC_PI_2;
    }
    (2.0 * (1.0 - tolerance / radius).acos()).min(std::f64::consts::FRAC_PI_2)
}

/// The point at `angle` on the circle of `radius` around `(cx, cy)`, rounded.
fn on_circle(cx: f64, cy: f64, radius: f64, angle: f64) -> Point {
    let x = (cx + radius * angle.cos()).round() as i64;
    let y = (cy + radius * angle.sin()).round() as i64;
    Point::new(Nm(x), Nm(y))
}

/// The chords of the arc from `start` through `mid` to `end`, ending exactly on `end`. A
/// degenerate arc whose points are collinear is a straight line.
fn arc_path(start: Point, mid: Point, end: Point) -> Vec<Point> {
    let coordinates = [start.x, start.y, mid.x, mid.y, end.x, end.y];
    let [ax, ay, bx, by, cx, cy] = coordinates.map(|value| value.0 as f64);
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1.0 {
        return vec![start, end];
    }
    let (a2, b2, c2) = (ax * ax + ay * ay, bx * bx + by * by, cx * cx + cy * cy);
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let radius = (ax - ux).hypot(ay - uy);
    let tau = std::f64::consts::TAU;
    let from = (ay - uy).atan2(ax - ux);
    let through = ((by - uy).atan2(bx - ux) - from).rem_euclid(tau);
    let to = ((cy - uy).atan2(cx - ux) - from).rem_euclid(tau);
    let sweep = if through < to { to } else { to - tau };
    let steps = (sweep.abs() / chord_step(radius)).ceil().max(1.0) as usize;
    let mut path = Vec::with_capacity(steps + 1);
    path.push(start);
    for index in 1..steps {
        let angle = from + sweep * index as f64 / steps as f64;
        path.push(on_circle(ux, uy, radius, angle));
    }
    path.push(end);
    path
}

/// The chords of the circle around `center` through `end`, starting at `end`.
fn circle_path(center: Point, end: Point) -> Vec<Point> {
    let (cx, cy) = (center.x.0 as f64, center.y.0 as f64);
    let (dx, dy) = (end.x.0 as f64 - cx, end.y.0 as f64 - cy);
    let radius = dx.hypot(dy);
    let tau = std::f64::consts::TAU;
    let steps = (tau / chord_step(radius)).ceil().max(8.0) as usize;
    let from = dy.atan2(dx);
    let mut path = Vec::with_capacity(steps);
    path.push(end);
    for index in 1..steps {
        let angle = from + tau * index as f64 / steps as f64;
        path.push(on_circle(cx, cy, radius, angle));
    }
    path
}

/// Whether both coordinates of `point` fit KiCad's 32-bit nanometer range.
fn fits(point: Point) -> bool {
    let limit = MAX_COORDINATE.0.unsigned_abs();
    point.x.0.unsigned_abs() <= limit && point.y.0.unsigned_abs() <= limit
}

/// Whether every corner lies on one line, so the polygon encloses no area. Any other
/// polygon with zero area crosses itself, which `self_intersects` reports.
fn collinear(corners: &[Point]) -> bool {
    let (first, second) = (corners[0], corners[1]);
    corners.iter().all(|&p| cross(first, second, p) == 0)
}

/// The cross product of `a - o` and `b - o`: positive when `o`, `a`, `b` turn
/// counterclockwise in a Y-up frame, zero when they are collinear.
fn cross(o: Point, a: Point, b: Point) -> i128 {
    let (ox, oy) = (i128::from(o.x.0), i128::from(o.y.0));
    let (ax, ay) = (i128::from(a.x.0) - ox, i128::from(a.y.0) - oy);
    let (bx, by) = (i128::from(b.x.0) - ox, i128::from(b.y.0) - oy);
    ax * by - ay * bx
}

/// The dot product of `a - o` and `b - o`.
fn dot(o: Point, a: Point, b: Point) -> i128 {
    let (ox, oy) = (i128::from(o.x.0), i128::from(o.y.0));
    let (ax, ay) = (i128::from(a.x.0) - ox, i128::from(a.y.0) - oy);
    let (bx, by) = (i128::from(b.x.0) - ox, i128::from(b.y.0) - oy);
    ax * bx + ay * by
}

/// Whether `p`, already known to be collinear with `a` and `b`, lies on the segment `ab`.
fn within(a: Point, b: Point, p: Point) -> bool {
    a.x.min(b.x) <= p.x && p.x <= a.x.max(b.x) && a.y.min(b.y) <= p.y && p.y <= a.y.max(b.y)
}

/// Whether the segments `ab` and `cd` share any point.
fn segments_touch(a: Point, b: Point, c: Point, d: Point) -> bool {
    let d1 = cross(c, d, a).signum();
    let d2 = cross(c, d, b).signum();
    let d3 = cross(a, b, c).signum();
    let d4 = cross(a, b, d).signum();
    if d1 * d2 < 0 && d3 * d4 < 0 {
        return true;
    }
    (d1 == 0 && within(c, d, a))
        || (d2 == 0 && within(c, d, b))
        || (d3 == 0 && within(a, b, c))
        || (d4 == 0 && within(a, b, d))
}

/// Whether any two edges of the polygon through `corners` meet anywhere other than the
/// corner they share. Adjacent edges overlap when the second folds back along the first.
fn self_intersects(corners: &[Point]) -> bool {
    let count = corners.len();
    let edge = |index: usize| (corners[index], corners[(index + 1) % count]);
    for i in 0..count {
        let (a, b) = edge(i);
        let (_, next) = edge((i + 1) % count);
        if cross(b, a, next) == 0 && dot(b, a, next) > 0 {
            return true;
        }
        for j in (i + 2)..count {
            if i == 0 && j == count - 1 {
                continue;
            }
            let (c, d) = edge(j);
            if segments_touch(a, b, c, d) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point at whole millimeters.
    fn mm(x: i64, y: i64) -> Point {
        Point::new(Nm(x * 1_000_000), Nm(y * 1_000_000))
    }

    fn square() -> Vec<Point> {
        vec![mm(0, 0), mm(10, 0), mm(10, 10), mm(0, 10)]
    }

    #[test]
    fn a_closing_point_and_repeated_corners_are_dropped() {
        let points = [
            mm(0, 0),
            mm(10, 0),
            mm(10, 0),
            mm(10, 10),
            mm(0, 10),
            mm(0, 0),
        ];
        assert_eq!(validate_polygon(&points), Ok(square()));
    }

    #[test]
    fn either_winding_is_accepted() {
        let mut points = square();
        points.reverse();
        assert_eq!(validate_polygon(&points).map(|c| c.len()), Ok(4));
    }

    #[test]
    fn polygons_need_three_corners_and_an_area() {
        let two = [mm(0, 0), mm(5, 0), mm(0, 0)];
        let error = validate_polygon(&two).unwrap_err();
        assert_eq!(error, "The board outline needs at least three corners.");
        let flat = [mm(0, 0), mm(5, 0), mm(10, 0)];
        let error = validate_polygon(&flat).unwrap_err();
        assert_eq!(error, "The board outline must enclose an area.");
    }

    #[test]
    fn too_many_corners_are_refused() {
        let points: Vec<Point> = (0..=MAX_OUTLINE_POINTS as i64)
            .map(|i| mm(i, i * i))
            .collect();
        let error = validate_polygon(&points).unwrap_err();
        assert_eq!(error, "The board outline can have at most 1024 points.");
    }

    #[test]
    fn crossing_and_touching_edges_are_refused() {
        let crossing = "The board outline must not cross itself.";
        let bowtie = [mm(0, 0), mm(10, 10), mm(10, 0), mm(0, 10)];
        assert_eq!(validate_polygon(&bowtie).unwrap_err(), crossing);
        let folded = [mm(0, 0), mm(10, 0), mm(10, 10), mm(5, 0)];
        assert_eq!(validate_polygon(&folded).unwrap_err(), crossing);
        let pinched = [
            mm(0, 0),
            mm(10, 0),
            mm(5, 5),
            mm(10, 10),
            mm(0, 10),
            mm(5, 5),
        ];
        assert_eq!(validate_polygon(&pinched).unwrap_err(), crossing);
        let on_edge = [mm(0, 0), mm(10, 0), mm(10, 10), mm(5, 10), mm(5, 0)];
        assert_eq!(validate_polygon(&on_edge).unwrap_err(), crossing);
    }

    #[test]
    fn concave_polygons_are_accepted() {
        let notch = [mm(0, 0), mm(10, 0), mm(10, 10), mm(5, 5), mm(0, 10)];
        assert_eq!(validate_polygon(&notch).map(|c| c.len()), Ok(5));
    }

    #[test]
    fn coordinates_must_fit_kicads_range() {
        let edge = MAX_COORDINATE.0;
        let largest = [
            Point::new(Nm(-edge), Nm(-edge)),
            Point::new(Nm(edge), Nm(-edge)),
            Point::new(Nm(edge), Nm(edge)),
        ];
        assert!(validate_polygon(&largest).is_ok());
        let far = [mm(0, 0), Point::new(Nm(i64::MIN), Nm(0)), mm(0, 10)];
        let error = validate_polygon(&far).unwrap_err();
        assert!(error.starts_with("The board outline at ("), "{error}");
    }

    #[test]
    fn the_outline_node_is_a_kicad_10_polygon() {
        let uuid = Uuid::from_u128(7);
        let text = outline_node(&square(), uuid).to_pretty_string();
        assert!(text.starts_with("(gr_poly"), "{text}");
        assert!(text.contains("(xy 10 10)"), "{text}");
        assert!(text.contains("(width 0.05)"), "{text}");
        assert!(text.contains("(fill no)"), "{text}");
        assert!(text.contains("(layer \"Edge.Cuts\")"), "{text}");
        assert!(text.contains(&uuid.to_string()), "{text}");
    }
}
