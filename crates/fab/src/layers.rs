//! The board's layers as Gerber layers: copper from pads, tracks, vias, and zone fills;
//! solder mask and paste from the pads that open them; silkscreen and the board profile
//! from graphics. File names and `.FileFunction` values follow KiCad's Protel naming.

use tron_core::copper::{LayerSet, PadCopper, PadKind};
use tron_core::outline::{EDGE_CUTS_WIDTH, graphic_path};
use tron_core::{Board, BoardGraphic, Nm, OutlineShape};

use crate::gerber::{Aperture, Item, Layer, Object, Polarity, shape_objects};

/// The layers that aren't copper that a fabrication package can hold, in output order.
pub const TECHNICAL_LAYERS: [&str; 7] = [
    "F.Mask",
    "B.Mask",
    "F.Paste",
    "B.Paste",
    "F.SilkS",
    "B.SilkS",
    "Edge.Cuts",
];

/// Every layer of `board` that can be plotted: its copper layers in stack order, then the
/// technical layers.
pub fn plottable_layers(board: &Board) -> Vec<String> {
    let mut names = board.copper_layer_names();
    names.extend(TECHNICAL_LAYERS.iter().map(|name| (*name).to_owned()));
    names
}

/// How one layer is written: the file name suffix and extension, and the file function.
struct Description {
    suffix: String,
    extension: String,
    function: String,
    polarity: Polarity,
}

/// The description of `name` on a board with `copper` copper layers, or `None` when the
/// layer can't be plotted.
fn describe(name: &str, copper: usize) -> Option<Description> {
    let fixed = |suffix: &str, extension: &str, function: &str, polarity| Description {
        suffix: suffix.to_owned(),
        extension: extension.to_owned(),
        function: function.to_owned(),
        polarity,
    };
    let positive = Polarity::Positive;
    let description = match name {
        "F.Cu" => fixed("F_Cu", "gtl", "Copper,L1,Top", positive),
        "B.Cu" => Description {
            function: format!("Copper,L{copper},Bot"),
            ..fixed("B_Cu", "gbl", "", positive)
        },
        "F.Mask" => fixed("F_Mask", "gts", "Soldermask,Top", Polarity::Negative),
        "B.Mask" => fixed("B_Mask", "gbs", "Soldermask,Bot", Polarity::Negative),
        "F.Paste" => fixed("F_Paste", "gtp", "Paste,Top", positive),
        "B.Paste" => fixed("B_Paste", "gbp", "Paste,Bot", positive),
        "F.SilkS" => fixed("F_Silkscreen", "gto", "Legend,Top", positive),
        "B.SilkS" => fixed("B_Silkscreen", "gbo", "Legend,Bot", positive),
        "Edge.Cuts" => fixed("Edge_Cuts", "gm1", "Profile,NP", positive),
        _ => {
            let inner: usize = name.strip_prefix("In")?.strip_suffix(".Cu")?.parse().ok()?;
            Description {
                suffix: format!("In{inner}_Cu"),
                extension: format!("g{}", inner + 1),
                function: format!("Copper,L{},Inr", inner + 1),
                polarity: positive,
            }
        }
    };
    Some(description)
}

/// The file name and Gerber layer of `name`, or `None` when `board` has no such layer to
/// plot. `pads` are the board's pads, read once for every layer.
pub fn gerber_layer(
    board: &Board,
    board_name: &str,
    pads: &[PadCopper],
    name: &str,
) -> Option<(String, Layer)> {
    let copper_names = board.copper_layer_names();
    let is_copper = name.ends_with(".Cu");
    if is_copper && !copper_names.iter().any(|copper| copper == name) {
        return None;
    }
    let Description {
        suffix,
        extension,
        function,
        polarity,
    } = describe(name, copper_names.len())?;
    let items = if is_copper {
        copper_items(board, pads, name)
    } else if name == "Edge.Cuts" {
        graphic_items(board, name, EDGE_CUTS_WIDTH, false, Some("Profile"))
    } else if name.ends_with(".SilkS") {
        graphic_items(board, name, Nm::ZERO, true, None)
    } else {
        let mut items = opening_items(pads, name);
        items.extend(graphic_items(board, name, Nm::ZERO, true, None));
        items
    };
    let file_name = format!("{board_name}-{suffix}.{extension}");
    let layer = Layer {
        function,
        polarity,
        items,
    };
    Some((file_name, layer))
}

/// The copper on layer `name`: zone fills, then tracks, vias, and pads. Non-plated holes
/// carry copper only when their pad is larger than the hole.
fn copper_items(board: &Board, pads: &[PadCopper], name: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for zone in board.zones().iter().filter(|zone| !zone.keepout) {
        for fill in zone.fills.iter().filter(|fill| fill.layer == name) {
            items.push(Item {
                object: Object::Region {
                    points: fill.points.clone(),
                },
                function: Some("Conductor"),
            });
        }
    }
    for track in board.tracks().iter().filter(|track| track.layer == name) {
        items.push(Item {
            object: Object::Stroke {
                diameter: track.width,
                path: vec![track.start, track.end],
            },
            function: Some("Conductor"),
        });
    }
    for via in board.vias() {
        if LayerSet::span(&via.layers.0, &via.layers.1).contains(name) {
            items.push(Item {
                object: Object::Flash {
                    aperture: Aperture::Circle(via.size),
                    at: via.position,
                },
                function: Some("ViaPad"),
            });
        }
    }
    for pad in pads.iter().filter(|pad| pad.layers.contains(name)) {
        let function = match pad.kind {
            PadKind::Smd | PadKind::Connect => "SMDPad,CuDef",
            PadKind::ThroughHole => "ComponentPad",
            PadKind::NonPlated if larger_than_hole(pad) => "WasherPad",
            PadKind::NonPlated => continue,
        };
        let objects = shape_objects(&pad.shape).into_iter();
        items.extend(objects.map(|object| Item {
            object,
            function: Some(function),
        }));
    }
    items
}

/// Whether a pad reaches past its hole in either direction.
fn larger_than_hole(pad: &PadCopper) -> bool {
    match pad.drill {
        Some((width, height)) => pad.size.0 > width || pad.size.1 > height,
        None => true,
    }
}

/// The pad openings on the mask or paste layer `name`: every pad that names the layer, or
/// the same kind of layer on both sides, such as `*.Mask`.
fn opening_items(pads: &[PadCopper], name: &str) -> Vec<Item> {
    let Some((_, kind)) = name.split_once('.') else {
        return Vec::new();
    };
    let both = format!("*.{kind}");
    let mut items = Vec::new();
    for pad in pads {
        let opens = pad
            .technical
            .iter()
            .any(|layer| layer == name || *layer == both);
        if opens {
            let objects = shape_objects(&pad.shape).into_iter();
            items.extend(objects.map(|object| Item {
                object,
                function: None,
            }));
        }
    }
    items
}

/// The board and footprint graphics on layer `name`. Strokes without a width take
/// `zero_width`; filled shapes are drawn filled when `fill` is set.
fn graphic_items(
    board: &Board,
    name: &str,
    zero_width: Nm,
    fill: bool,
    function: Option<&'static str>,
) -> Vec<Item> {
    let mut graphics = board.graphics_on(name);
    graphics.extend(board.footprint_graphics(name));
    let mut items = Vec::new();
    for graphic in &graphics {
        let objects = graphic_objects(graphic, zero_width, fill).into_iter();
        items.extend(objects.map(|object| Item { object, function }));
    }
    items
}

/// The objects that draw one graphic: its fill as a region, then its outline as a stroke.
/// Arcs and circles are drawn as chords within the core's curve tolerance.
fn graphic_objects(graphic: &BoardGraphic, zero_width: Nm, fill: bool) -> Vec<Object> {
    let path = graphic_path(&graphic.shape);
    let closed = matches!(
        graphic.shape,
        OutlineShape::Rect { .. } | OutlineShape::Circle { .. } | OutlineShape::Polygon { .. }
    );
    let mut objects = Vec::new();
    if fill && graphic.filled && closed && path.len() >= 3 {
        objects.push(Object::Region {
            points: path.clone(),
        });
    }
    let width = if graphic.width.0 > 0 {
        graphic.width
    } else {
        zero_width
    };
    if width.0 > 0 && path.len() >= 2 {
        let mut stroke = path.clone();
        if closed {
            stroke.push(path[0]);
        }
        objects.push(Object::Stroke {
            diameter: width,
            path: stroke,
        });
    }
    objects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_are_named_like_kicad_protel_files() {
        let names = |name: &str| {
            let Description {
                suffix,
                extension,
                function,
                ..
            } = describe(name, 4).unwrap();
            format!("{suffix}.{extension} {function}")
        };
        assert_eq!(names("F.Cu"), "F_Cu.gtl Copper,L1,Top");
        assert_eq!(names("In2.Cu"), "In2_Cu.g3 Copper,L3,Inr");
        assert_eq!(names("B.Cu"), "B_Cu.gbl Copper,L4,Bot");
        assert_eq!(names("F.SilkS"), "F_Silkscreen.gto Legend,Top");
        assert_eq!(names("Edge.Cuts"), "Edge_Cuts.gm1 Profile,NP");
        assert_eq!(describe("B.Mask", 2).unwrap().polarity, Polarity::Negative);
        assert!(describe("F.Fab", 2).is_none());
        assert!(describe("Inner.Cu", 2).is_none());
    }
}
