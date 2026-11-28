//! Gerber RS-274X writing with X2 attributes.
//!
//! A layer is a list of objects in board nanometers: flashes of standard apertures,
//! strokes drawn with a round aperture, and filled regions. The writer collects the
//! apertures first, since Gerber needs every aperture defined before it is used, then
//! writes the objects in order. Coordinates use format 4.6 in millimeters, so a coordinate
//! is its nanometer integer. Board Y grows down and Gerber Y grows up, so Y is negated.

use std::collections::HashMap;

use tron_core::geometry::{Core, Shape};
use tron_core::{Nm, Point};

use crate::number::{gerber_coordinate, mm_fixed};

/// A standard aperture, sized in nanometers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Aperture {
    Circle(Nm),
    Rectangle(Nm, Nm),
    Obround(Nm, Nm),
}

/// The geometry of one object on a layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Object {
    /// The aperture's image centered at a point.
    Flash { aperture: Aperture, at: Point },
    /// A polyline drawn with a round aperture of the given diameter.
    Stroke { diameter: Nm, path: Vec<Point> },
    /// A filled polygon, closed implicitly.
    Region { points: Vec<Point> },
}

/// An object with the `.AperFunction` it carries, such as `SMDPad,CuDef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub object: Object,
    pub function: Option<&'static str>,
}

/// Whether the dark objects of a layer are material or its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Polarity {
    Positive,
    /// Objects are openings, as on solder mask.
    Negative,
}

/// One Gerber file: its `.FileFunction`, polarity, and objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub function: String,
    pub polarity: Polarity,
    pub items: Vec<Item>,
}

/// Who wrote a file, and when, for the `.GenerationSoftware` and `.CreationDate` attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    pub version: String,
    /// ISO 8601, such as `2026-11-29T21:10:00+00:00`.
    pub created: String,
}

/// The aperture and function of a flash or stroke, the key apertures are shared by.
type ApertureKey = (Aperture, Option<&'static str>);

/// The aperture an item draws with, if any. Regions have none.
fn aperture_of(item: &Item) -> Option<ApertureKey> {
    match &item.object {
        Object::Flash { aperture, .. } => Some((*aperture, item.function)),
        Object::Stroke { diameter, .. } => Some((Aperture::Circle(*diameter), item.function)),
        Object::Region { .. } => None,
    }
}

/// `X<x>Y<y>` for a board point, with Y negated.
fn xy(point: Point) -> String {
    format!(
        "X{}Y{}",
        gerber_coordinate(point.x),
        gerber_coordinate(-point.y)
    )
}

/// The comment describing the coordinate format, as KiCad writes it.
const FORMAT_COMMENT: &str = "G04 Gerber Fmt 4.6, Leading zero omitted, Abs format (unit mm)*";

/// The `%AD...*%` body of an aperture: `C,0.800000`.
fn aperture_template(aperture: Aperture) -> String {
    match aperture {
        Aperture::Circle(diameter) => format!("C,{}", mm_fixed(diameter)),
        Aperture::Rectangle(x, y) => format!("R,{}X{}", mm_fixed(x), mm_fixed(y)),
        Aperture::Obround(x, y) => format!("O,{}X{}", mm_fixed(x), mm_fixed(y)),
    }
}

/// The text of `layer` as a Gerber X2 file.
pub fn write(layer: &Layer, provenance: &Provenance) -> String {
    let polarity = match layer.polarity {
        Polarity::Positive => "Positive",
        Polarity::Negative => "Negative",
    };
    let Provenance { version, created } = provenance;
    let file_function = &layer.function;
    let mut out = String::new();
    let mut line = |text: &str| {
        out.push_str(text);
        out.push('\n');
    };
    line(&format!("%TF.GenerationSoftware,Tron,Tron,{version}*%"));
    line(&format!("%TF.CreationDate,{created}*%"));
    line("%TF.SameCoordinates,Original*%");
    line(&format!("%TF.FileFunction,{file_function}*%"));
    line(&format!("%TF.FilePolarity,{polarity}*%"));
    line("%FSLAX46Y46*%");
    line(FORMAT_COMMENT);
    line(&format!("G04 Created by Tron {version}*"));
    line("%MOMM*%");
    line("%LPD*%");
    line("G01*");
    line("G04 APERTURE LIST*");
    let mut codes: HashMap<ApertureKey, u32> = HashMap::new();
    for key in layer.items.iter().filter_map(aperture_of) {
        if codes.contains_key(&key) {
            continue;
        }
        let code = 10 + codes.len() as u32;
        codes.insert(key, code);
        let (aperture, function) = key;
        if let Some(function) = function {
            line(&format!("%TA.AperFunction,{function}*%"));
        }
        line(&format!("%ADD{code}{}*%", aperture_template(aperture)));
        if function.is_some() {
            line("%TD*%");
        }
    }
    line("G04 APERTURE END LIST*");
    let mut current = None;
    for item in &layer.items {
        if let Some(key) = aperture_of(item) {
            let code = codes[&key];
            if current != Some(code) {
                line(&format!("D{code}*"));
                current = Some(code);
            }
        }
        match &item.object {
            Object::Flash { at, .. } => line(&format!("{}D03*", xy(*at))),
            Object::Stroke { path, .. } => {
                for (index, point) in path.iter().enumerate() {
                    let operation = if index == 0 { "D02" } else { "D01" };
                    line(&format!("{}{operation}*", xy(*point)));
                }
            }
            Object::Region { points } => {
                if let Some(function) = item.function {
                    line(&format!("%TA.AperFunction,{function}*%"));
                }
                line("G36*");
                for (index, point) in points.iter().enumerate() {
                    let operation = if index == 0 { "D02" } else { "D01" };
                    line(&format!("{}{operation}*", xy(*point)));
                }
                if let Some(first) = points.first() {
                    line(&format!("{}D01*", xy(*first)));
                }
                line("G37*");
                if item.function.is_some() {
                    line("%TD*%");
                }
            }
        }
    }
    line("M02*");
    out
}

/// The objects that draw `shape` exactly: a circle or obround flash for round shapes, a
/// rectangle flash for an axis-aligned rectangle, and otherwise its core as a region or
/// stroke, with the rounding drawn as a stroke around the core. A convex core grown by a
/// radius is the core joined with that stroke, so nothing is approximated.
pub fn shape_objects(shape: &Shape) -> Vec<Object> {
    let radius = shape.radius;
    let diameter = Nm(radius.0 * 2);
    match &shape.core {
        Core::Point(center) => {
            if radius.0 <= 0 {
                return Vec::new();
            }
            vec![Object::Flash {
                aperture: Aperture::Circle(diameter),
                at: *center,
            }]
        }
        Core::Segment(a, b) => {
            if radius.0 <= 0 {
                return Vec::new();
            }
            let (sum_x, sum_y) = (a.x.0 + b.x.0, a.y.0 + b.y.0);
            let straight = a.x == b.x || a.y == b.y;
            if straight && sum_x % 2 == 0 && sum_y % 2 == 0 {
                let width = Nm((b.x.0 - a.x.0).abs() + diameter.0);
                let height = Nm((b.y.0 - a.y.0).abs() + diameter.0);
                let at = Point::new(Nm(sum_x / 2), Nm(sum_y / 2));
                let aperture = if width == height {
                    Aperture::Circle(width)
                } else {
                    Aperture::Obround(width, height)
                };
                return vec![Object::Flash { aperture, at }];
            }
            vec![Object::Stroke {
                diameter,
                path: vec![*a, *b],
            }]
        }
        Core::Polygon(points) => {
            if radius.0 <= 0
                && let Some((at, width, height)) = axis_rectangle(points)
            {
                let aperture = Aperture::Rectangle(width, height);
                return vec![Object::Flash { aperture, at }];
            }
            let mut objects = Vec::new();
            if has_area(points) {
                objects.push(Object::Region {
                    points: points.clone(),
                });
            }
            if radius.0 > 0 && !points.is_empty() {
                let mut path = points.clone();
                path.push(points[0]);
                objects.push(Object::Stroke { diameter, path });
            }
            objects
        }
    }
}

/// The center, width, and height of `points` when they are the corners of an axis-aligned
/// rectangle with a whole-nanometer center.
fn axis_rectangle(points: &[Point]) -> Option<(Point, Nm, Nm)> {
    let [a, b, c, d] = points else {
        return None;
    };
    let horizontal_first = a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x;
    let vertical_first = a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y;
    if !horizontal_first && !vertical_first {
        return None;
    }
    let width = (c.x.0 - a.x.0).abs();
    let height = (c.y.0 - a.y.0).abs();
    let (sum_x, sum_y) = (a.x.0 + c.x.0, a.y.0 + c.y.0);
    if width == 0 || height == 0 || sum_x % 2 != 0 || sum_y % 2 != 0 {
        return None;
    }
    let center = Point::new(Nm(sum_x / 2), Nm(sum_y / 2));
    Some((center, Nm(width), Nm(height)))
}

/// Whether the polygon encloses an area: twice its signed area isn't zero.
fn has_area(points: &[Point]) -> bool {
    let mut twice: i128 = 0;
    for (index, a) in points.iter().enumerate() {
        let b = points[(index + 1) % points.len()];
        twice += i128::from(a.x.0) * i128::from(b.y.0) - i128::from(b.x.0) * i128::from(a.y.0);
    }
    twice != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use tron_core::geometry::rectangle;

    fn point(x: i64, y: i64) -> Point {
        Point::new(Nm(x), Nm(y))
    }

    #[test]
    fn round_and_rectangular_shapes_flash_standard_apertures() {
        let disc = Shape::disc(point(1, 2), Nm(400_000));
        let flash = Object::Flash {
            aperture: Aperture::Circle(Nm(800_000)),
            at: point(1, 2),
        };
        assert_eq!(shape_objects(&disc), [flash]);
        let oval = Shape::stroke(point(0, -500), point(0, 500), Nm(1_000));
        let obround = Object::Flash {
            aperture: Aperture::Obround(Nm(1_000), Nm(2_000)),
            at: point(0, 0),
        };
        assert_eq!(shape_objects(&oval), [obround]);
        let rect = Shape::polygon(rectangle(point(10, 20), Nm(800), Nm(950), 900));
        let flash = Object::Flash {
            aperture: Aperture::Rectangle(Nm(950), Nm(800)),
            at: point(10, 20),
        };
        assert_eq!(shape_objects(&rect), [flash]);
    }

    #[test]
    fn turned_and_rounded_shapes_draw_regions_and_strokes() {
        let turned = Shape::polygon(rectangle(point(0, 0), Nm(800), Nm(950), 450));
        let objects = shape_objects(&turned);
        assert!(matches!(objects.as_slice(), [Object::Region { .. }]));
        let rounded = Shape {
            core: Core::Polygon(rectangle(point(0, 0), Nm(400), Nm(550), 0)),
            radius: Nm(200),
        };
        let objects = shape_objects(&rounded);
        assert_eq!(objects.len(), 2);
        match &objects[1] {
            Object::Stroke { diameter, path } => {
                assert_eq!(*diameter, Nm(400));
                assert_eq!(path.len(), 5);
                assert_eq!(path[0], path[4]);
            }
            other => panic!("expected a stroke, got {other:?}"),
        }
    }

    #[test]
    fn files_define_apertures_before_use_and_flip_y() {
        let layer = Layer {
            function: "Copper,L1,Top".to_owned(),
            polarity: Polarity::Positive,
            items: vec![
                Item {
                    object: Object::Stroke {
                        diameter: Nm(250_000),
                        path: vec![point(1_000_000, 2_000_000), point(3_000_000, 2_000_000)],
                    },
                    function: Some("Conductor"),
                },
                Item {
                    object: Object::Region {
                        points: vec![point(0, 0), point(1_000, 0), point(0, 1_000)],
                    },
                    function: Some("Conductor"),
                },
            ],
        };
        let provenance = Provenance {
            version: "1.2.3".to_owned(),
            created: "2026-11-29T00:00:00+00:00".to_owned(),
        };
        let text = write(&layer, &provenance);
        let expected = "%TF.GenerationSoftware,Tron,Tron,1.2.3*%
%TF.CreationDate,2026-11-29T00:00:00+00:00*%
%TF.SameCoordinates,Original*%
%TF.FileFunction,Copper,L1,Top*%
%TF.FilePolarity,Positive*%
%FSLAX46Y46*%
G04 Gerber Fmt 4.6, Leading zero omitted, Abs format (unit mm)*
G04 Created by Tron 1.2.3*
%MOMM*%
%LPD*%
G01*
G04 APERTURE LIST*
%TA.AperFunction,Conductor*%
%ADD10C,0.250000*%
%TD*%
G04 APERTURE END LIST*
D10*
X1000000Y-2000000D02*
X3000000Y-2000000D01*
%TA.AperFunction,Conductor*%
G36*
X0Y0D02*
X1000Y0D01*
X0Y-1000D01*
X0Y0D01*
G37*
%TD*%
M02*
";
        assert_eq!(text, expected);
    }
}
