//! Specctra DSN export of a board, in the dialect KiCad's exporter writes for freerouting:
//! micrometers at a resolution of 10, the Y axis pointing up, and names in double quotes.
//!
//! Every footprint becomes its own image placed at the origin, with its pins at their
//! board positions and one padstack per distinct pad shape, so no side or rotation has to
//! be undone on import. Pads are the copper DRC measures: discs, oval strokes, and
//! polygons, with rounded corners drawn as polygons around the arcs, never inside them.
//! Rule areas and holes in the outline become keepouts. Copper zones are left out: their
//! fill is redone around the routing once it is applied. Tracks and vias of the exported
//! nets go into the wiring as protected, so the router routes around them and connects
//! to them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_8, PI, TAU};

use tron_core::copper::{LayerSet, PadCopper, board_pads};
use tron_core::geometry::{Core, Shape, doubled_area};
use tron_core::outline::board_loops;
use tron_core::{Board, DesignRules, Nm, Point, Ratsnest, Via};
use uuid::Uuid;

/// How much more than the design rules the router keeps copper apart and away from the
/// edge, so rounding to its 0.1 µm grid never brings copper closer than the rules allow.
pub const CLEARANCE_MARGIN: Nm = Nm(1_000);
/// The DSN name of the net class every net belongs to.
const CLASS: &str = "kicad_default";
/// The prefix of the DSN names that stand for nets whose own names can't be written.
const ALIAS_PREFIX: &str = "TronNet";

const NO_OUTLINE: &str =
    "The board needs a closed outline on Edge.Cuts before it can be autorouted.";
const ARCS: &str = "The board has curved tracks, which the autorouter can't keep. Delete them, \
                    then autoroute again.";
const NOTHING_TO_ROUTE: &str = "There is nothing to route: every net is already connected.";

/// A kind of via: its pad diameter, drill, and the copper layers it joins.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViaKind {
    pub size: Nm,
    pub drill: Nm,
    pub layers: (String, String),
}

impl ViaKind {
    /// The kind of an existing via.
    fn of(via: &Via) -> ViaKind {
        ViaKind {
            size: via.size,
            drill: via.drill,
            layers: via.layers.clone(),
        }
    }
}

/// A board written as a Specctra design, with what the import needs to read the session
/// the router returns.
#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    /// The DSN file.
    pub text: String,
    /// The board net each DSN net name stands for.
    pub nets: HashMap<String, String>,
    /// The via each DSN via padstack name stands for.
    pub vias: HashMap<String, ViaKind>,
    /// The via the router places.
    pub default_via: ViaKind,
    /// The board's copper layers, top to bottom.
    pub copper: Vec<String>,
    /// The tracks and vias exported as protected wiring, which the router must return
    /// and the board keeps as they are.
    pub protected: Vec<Uuid>,
}

/// Writes `board` as a Specctra design routed with `rules`. Fails with a message for the
/// user when the board has no closed outline, has curved tracks, leaves KiCad's
/// coordinate range, or has nothing left to route.
pub fn export(board: &Board, rules: &DesignRules) -> Result<Export, String> {
    board.check_export_bounds()?;
    if board.has_track_arcs() {
        return Err(ARCS.to_owned());
    }
    let loops = board_loops(board).ok_or_else(|| NO_OUTLINE.to_owned())?;
    if Ratsnest::new(board).lines().is_empty() {
        return Err(NOTHING_TO_ROUTE.to_owned());
    }
    let copper = board.copper_layer_names();
    let pads = board_pads(board);
    let footprints = footprint_pins(&pads, &copper);
    let pins = net_pins(&footprints);
    let net_names = dsn_net_names(pins.keys());
    let default_via = ViaKind {
        size: rules.via_diameter,
        drill: rules.via_drill,
        layers: outer_copper(&copper),
    };
    let mut writer = Writer {
        copper: &copper,
        text: String::new(),
        depth: 0,
        padstacks: BTreeMap::new(),
        vias: BTreeMap::new(),
    };
    let default_via_name = writer.via_name(&default_via);
    let board_vias = board.vias();
    let wired_vias: Vec<&Via> = board_vias
        .iter()
        .filter(|via| exported(via.net.as_deref(), &net_names))
        .filter(|via| copper.contains(&via.layers.0) && copper.contains(&via.layers.1))
        .collect();
    for via in &wired_vias {
        writer.via_name(&ViaKind::of(via));
    }

    writer.open("pcb \"tron\"");
    writer.parser();
    writer.line("(resolution um 10)");
    writer.line("(unit um)");
    writer.structure(board, &loops, rules, &default_via_name);
    writer.placement(&footprints);
    writer.library(&footprints);
    writer.network(&net_names, &pins, rules, &default_via_name);
    let protected = writer.wiring(board, &wired_vias, &net_names);
    writer.close();

    let nets = net_names
        .iter()
        .map(|(board_name, dsn_name)| (dsn_name.clone(), board_name.clone()))
        .collect();
    let vias = writer
        .vias
        .iter()
        .map(|(kind, name)| (name.clone(), kind.clone()))
        .collect();
    Ok(Export {
        text: writer.text,
        nets,
        vias,
        default_via,
        copper,
        protected,
    })
}

/// A length in micrometers, exact to the nanometer, without trailing zeros.
pub(crate) fn um(nm: i64) -> String {
    let sign = if nm < 0 { "-" } else { "" };
    let magnitude = nm.unsigned_abs();
    let (whole, fraction) = (magnitude / 1000, magnitude % 1000);
    if fraction == 0 {
        return format!("{sign}{whole}");
    }
    let digits = format!("{fraction:03}");
    format!("{sign}{whole}.{}", digits.trim_end_matches('0'))
}

/// A board point as DSN coordinates, with the Y axis turned up.
fn xy(point: Point) -> String {
    format!("{} {}", um(point.x.0), um(-point.y.0))
}

/// `points` as DSN coordinates, separated by spaces.
fn coordinates(points: &[Point]) -> String {
    let parts: Vec<String> = points.iter().copied().map(xy).collect();
    parts.join(" ")
}

/// `text` in double quotes. Callers only pass text without double quotes.
fn quoted(text: &str) -> String {
    format!("\"{text}\"")
}

/// Whether a net name can be written in double quotes as it is: printable ASCII without a
/// double quote or backslash, at most 200 characters.
fn writable(name: &str) -> bool {
    let printable = |c: char| c == ' ' || c.is_ascii_graphic();
    !name.is_empty()
        && name.len() <= 200
        && name.chars().all(printable)
        && !name.contains(['"', '\\'])
}

/// Whether a reference can name a component as it is: letters and digits only.
fn plain(reference: &str) -> bool {
    !reference.is_empty() && reference.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The DSN name of each board net in `names`: the name itself when it can be written,
/// else an alias no other net uses.
fn dsn_net_names<'a>(names: impl Iterator<Item = &'a String>) -> BTreeMap<String, String> {
    let names: BTreeSet<&String> = names.collect();
    let mut taken: HashSet<String> = names
        .iter()
        .filter(|name| writable(name))
        .map(|name| (*name).clone())
        .collect();
    let mut next = 1;
    let mut out = BTreeMap::new();
    for name in names {
        let dsn = if writable(name) {
            name.clone()
        } else {
            loop {
                let alias = format!("{ALIAS_PREFIX}{next}");
                next += 1;
                if taken.insert(alias.clone()) {
                    break alias;
                }
            }
        };
        out.insert(name.clone(), dsn);
    }
    out
}

/// Whether an item on `net` belongs in the wiring: its net is exported.
fn exported(net: Option<&str>, net_names: &BTreeMap<String, String>) -> bool {
    net.is_some_and(|net| net_names.contains_key(net))
}

/// The outermost copper layers of the stack.
fn outer_copper(copper: &[String]) -> (String, String) {
    let first = copper.first().cloned().unwrap_or_else(|| "F.Cu".to_owned());
    let last = copper.last().cloned().unwrap_or_else(|| "B.Cu".to_owned());
    (first, last)
}

/// A footprint as the design places it: its component and image names, and its pins,
/// numbered from 1 in file order.
struct PlacedFootprint<'a> {
    component: String,
    image: String,
    pins: Vec<&'a PadCopper>,
}

/// The pads of every footprint that has copper on the board's layers, grouped by
/// footprint in file order. Components keep their reference when it is letters and digits
/// used by no other footprint, ignoring case; the rest get a name no reference uses.
fn footprint_pins<'a>(pads: &'a [PadCopper], copper: &[String]) -> Vec<PlacedFootprint<'a>> {
    let mut groups: Vec<(Uuid, &str, Vec<&PadCopper>)> = Vec::new();
    for pad in pads {
        if !copper.iter().any(|layer| pad.layers.contains(layer)) {
            continue;
        }
        let same = groups
            .last()
            .is_some_and(|(uuid, _, _)| *uuid == pad.footprint);
        if same && let Some((_, _, pins)) = groups.last_mut() {
            pins.push(pad);
        } else {
            groups.push((pad.footprint, pad.reference.as_str(), vec![pad]));
        }
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, reference, _) in &groups {
        *counts.entry(reference.to_ascii_lowercase()).or_default() += 1;
    }
    let mut taken: HashSet<String> = counts.keys().cloned().collect();
    let mut next = 1;
    let mut placed = Vec::with_capacity(groups.len());
    for (index, (_, reference, pins)) in groups.into_iter().enumerate() {
        let unique = counts.get(&reference.to_ascii_lowercase()) == Some(&1);
        let component = if plain(reference) && unique {
            reference.to_owned()
        } else {
            loop {
                let name = format!("Fp{next}");
                next += 1;
                if taken.insert(name.to_ascii_lowercase()) {
                    break name;
                }
            }
        };
        placed.push(PlacedFootprint {
            component,
            image: format!("Image{}", index + 1),
            pins,
        });
    }
    placed
}

/// Each board net's pins as the network names them, `<component>-<pin>`.
fn net_pins(footprints: &[PlacedFootprint<'_>]) -> BTreeMap<String, Vec<String>> {
    let mut pins: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for footprint in footprints {
        for (index, pad) in footprint.pins.iter().enumerate() {
            if let Some(net) = &pad.net {
                let name = format!("{}-{}", footprint.component, index + 1);
                pins.entry(net.clone()).or_default().push(name);
            }
        }
    }
    pins
}

/// The DSN shape of `shape` on `layer`, relative to `origin`. `None` for a shape with no
/// area.
fn shape_text(shape: &Shape, origin: Point, layer: &str) -> Option<String> {
    let relative = |point: Point| xy(Point::new(point.x - origin.x, point.y - origin.y));
    let diameter = um(2 * shape.radius.0);
    let round = shape.radius > Nm::ZERO;
    match &shape.core {
        Core::Point(center) if round => {
            let at = relative(*center);
            Some(format!("(circle {layer} {diameter} {at})"))
        }
        Core::Segment(a, b) if round && a == b => {
            let at = relative(*a);
            Some(format!("(circle {layer} {diameter} {at})"))
        }
        Core::Segment(a, b) if round => {
            let (start, end) = (relative(*a), relative(*b));
            Some(format!("(path {layer} {diameter} {start} {end})"))
        }
        Core::Polygon(points) if points.len() >= 3 => {
            let outline = if round {
                rounded(points, shape.radius)
            } else {
                points.clone()
            };
            let parts: Vec<String> = outline.into_iter().map(relative).collect();
            let points = parts.join(" ");
            Some(format!("(polygon {layer} 0 {points})"))
        }
        _ => None,
    }
}

/// The convex polygon `points` grown by `radius`, its corners rounded by arcs of at most
/// an eighth of a turn per chord. Each chord lies outside its arc, so the polygon holds
/// the whole rounded shape.
fn rounded(points: &[Point], radius: Nm) -> Vec<Point> {
    let mut corners: Vec<(f64, f64)> = points
        .iter()
        .map(|point| (point.x.0 as f64, point.y.0 as f64))
        .collect();
    if doubled_area(points) < 0 {
        corners.reverse();
    }
    let count = corners.len();
    let radius = radius.0 as f64;
    let mut out: Vec<Point> = Vec::new();
    for index in 0..count {
        let previous = corners[(index + count - 1) % count];
        let here = corners[index];
        let next = corners[(index + 1) % count];
        let start = outward(previous, here);
        let sweep = (outward(here, next) - start).rem_euclid(TAU);
        let sweep = if sweep > PI { 0.0 } else { sweep };
        let steps = (sweep / FRAC_PI_8 - 1e-9).ceil().max(1.0);
        let step = sweep / steps;
        let reach = radius / (step / 2.0).cos();
        for k in 0..=(steps as usize) {
            let angle = start + step * k as f64;
            let x = (here.0 + reach * angle.cos()).round() as i64;
            let y = (here.1 + reach * angle.sin()).round() as i64;
            let point = Point::new(Nm(x), Nm(y));
            if out.last() != Some(&point) {
                out.push(point);
            }
        }
    }
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}

/// The direction, as an angle, that points out of a counterclockwise polygon across its
/// edge from `from` to `to`.
fn outward(from: (f64, f64), to: (f64, f64)) -> f64 {
    (to.1 - from.1).atan2(to.0 - from.0) - FRAC_PI_2
}

/// The track width and clearance the router keeps, the clearance raised by
/// [`CLEARANCE_MARGIN`].
fn rule_text(rules: &DesignRules) -> String {
    let width = um(rules.track_width.0);
    let clearance = um((rules.clearance + CLEARANCE_MARGIN).0);
    format!("(rule (width {width}) (clearance {clearance}))")
}

/// Builds the DSN text, two spaces per open scope.
struct Writer<'a> {
    copper: &'a [String],
    text: String,
    /// How many scopes are open.
    depth: usize,
    /// Padstack name by its shapes, one per line.
    padstacks: BTreeMap<String, String>,
    /// Via padstack name by the via it stands for.
    vias: BTreeMap<ViaKind, String>,
}

impl Writer<'_> {
    /// Writes one complete line at the current depth.
    fn line(&mut self, text: &str) {
        self.text.push_str(&"  ".repeat(self.depth));
        self.text.push_str(text);
        self.text.push('\n');
    }

    /// Opens a scope `(head` on its own line.
    fn open(&mut self, head: &str) {
        self.line(&format!("({head}"));
        self.depth += 1;
    }

    /// Closes the innermost scope.
    fn close(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        self.line(")");
    }

    /// The parser settings: names in double quotes, which may hold spaces.
    fn parser(&mut self) {
        self.open("parser");
        self.line("(string_quote \")");
        self.line("(space_in_quoted_tokens on)");
        self.line("(host_cad \"Tron\")");
        self.line(&format!(
            "(host_version {})",
            quoted(env!("CARGO_PKG_VERSION"))
        ));
        self.close();
    }

    /// The name of the padstack of `via`, added to the library when new.
    fn via_name(&mut self, via: &ViaKind) -> String {
        if let Some(name) = self.vias.get(via) {
            return name.clone();
        }
        let copper = self.copper;
        let position = |layer: &str| copper.iter().position(|name| name == layer);
        let last_index = copper.len().saturating_sub(1);
        let first = position(&via.layers.0).unwrap_or(0);
        let last = position(&via.layers.1).unwrap_or(last_index);
        let (low, high) = (first.min(last), first.max(last));
        let (size, drill) = (um(via.size.0), um(via.drill.0));
        let name = format!("Via[{low}-{high}]_{size}:{drill}_um");
        self.vias.insert(via.clone(), name.clone());
        name
    }

    /// The layers, outline, keepouts, default via, and rules.
    fn structure(&mut self, board: &Board, loops: &[Vec<Point>], rules: &DesignRules, via: &str) {
        let copper = self.copper;
        self.open("structure");
        for (index, layer) in copper.iter().enumerate() {
            let entry = format!("(layer {layer} (type signal) (property (index {index})))");
            self.line(&entry);
        }
        let outer = loops
            .iter()
            .enumerate()
            .max_by_key(|(_, path)| doubled_area(path).abs())
            .map_or(0, |(index, _)| index);
        let mut boundary = loops[outer].clone();
        boundary.push(boundary[0]);
        let points = coordinates(&boundary);
        self.line(&format!("(boundary (path pcb 0 {points}))"));
        for (index, path) in loops.iter().enumerate() {
            if index == outer {
                continue;
            }
            let points = coordinates(path);
            for layer in copper {
                self.line(&format!("(keepout \"\" (polygon {layer} 0 {points}))"));
            }
        }
        for zone in board.zones().into_iter().filter(|zone| zone.keepout) {
            let layers = LayerSet::named(zone.layers.iter().map(String::as_str));
            let points = coordinates(&zone.outline);
            for layer in copper.iter().filter(|layer| layers.contains(layer)) {
                self.line(&format!("(keepout \"\" (polygon {layer} 0 {points}))"));
            }
        }
        self.line(&format!("(via {})", quoted(via)));
        self.line(&rule_text(rules));
        self.line("(control (via_at_smd off))");
        self.close();
    }

    /// Every footprint's component, placed at the origin on the front.
    fn placement(&mut self, footprints: &[PlacedFootprint<'_>]) {
        self.open("placement");
        for footprint in footprints {
            let image = quoted(&footprint.image);
            let component = &footprint.component;
            self.line(&format!(
                "(component {image} (place {component} 0 0 front 0))"
            ));
        }
        self.close();
    }

    /// Every footprint's image, and the padstacks its pins and the vias use.
    fn library(&mut self, footprints: &[PlacedFootprint<'_>]) {
        let copper = self.copper;
        self.open("library");
        for footprint in footprints {
            self.open(&format!("image {}", quoted(&footprint.image)));
            for (index, pad) in footprint.pins.iter().enumerate() {
                let Some(padstack) = self.padstack(pad) else {
                    continue;
                };
                let padstack = quoted(&padstack);
                let (pin, at) = (index + 1, xy(pad.center));
                self.line(&format!("(pin {padstack} {pin} {at})"));
            }
            self.close();
        }
        let padstacks: Vec<(String, String)> = self
            .padstacks
            .iter()
            .map(|(shapes, name)| (name.clone(), shapes.clone()))
            .collect();
        for (name, shapes) in padstacks {
            self.open(&format!("padstack {}", quoted(&name)));
            for shape in shapes.lines() {
                self.line(&format!("(shape {shape})"));
            }
            self.line("(attach off)");
            self.close();
        }
        let vias: Vec<(ViaKind, String)> = self
            .vias
            .iter()
            .map(|(kind, name)| (kind.clone(), name.clone()))
            .collect();
        for (kind, name) in vias {
            self.open(&format!("padstack {}", quoted(&name)));
            let span = LayerSet::span(&kind.layers.0, &kind.layers.1);
            let diameter = um(kind.size.0);
            for layer in copper.iter().filter(|layer| span.contains(layer)) {
                self.line(&format!("(shape (circle {layer} {diameter} 0 0))"));
            }
            self.line("(attach off)");
            self.close();
        }
        self.close();
    }

    /// The name of the padstack for `pad`'s shape on each of its copper layers, added to
    /// the library when new. `None` when the pad has no shape on the board's copper.
    fn padstack(&mut self, pad: &PadCopper) -> Option<String> {
        let shapes: Vec<String> = self
            .copper
            .iter()
            .filter(|layer| pad.layers.contains(layer))
            .filter_map(|layer| shape_text(&pad.shape, pad.center, layer))
            .collect();
        if shapes.is_empty() {
            return None;
        }
        let count = self.padstacks.len();
        let name = self
            .padstacks
            .entry(shapes.join("\n"))
            .or_insert_with(|| format!("Pad{}", count + 1));
        Some(name.clone())
    }

    /// Every net with its pins, and the one net class that routes them all with `rules`.
    fn network(
        &mut self,
        net_names: &BTreeMap<String, String>,
        pins: &BTreeMap<String, Vec<String>>,
        rules: &DesignRules,
        via: &str,
    ) {
        self.open("network");
        for (board_name, dsn_name) in net_names {
            let members = pins.get(board_name).map(|pins| pins.join(" "));
            let members = members.unwrap_or_default();
            self.line(&format!("(net {} (pins {members}))", quoted(dsn_name)));
        }
        let mut class = format!("class {CLASS}");
        for dsn_name in net_names.values() {
            class.push(' ');
            class.push_str(&quoted(dsn_name));
        }
        self.open(&class);
        self.line(&format!("(circuit (use_via {}))", quoted(via)));
        self.line(&rule_text(rules));
        self.close();
        self.close();
    }

    /// The tracks of the exported nets and `vias`, protected from the router. Returns their
    /// UUIDs.
    fn wiring(
        &mut self,
        board: &Board,
        vias: &[&Via],
        net_names: &BTreeMap<String, String>,
    ) -> Vec<Uuid> {
        let copper = self.copper;
        self.open("wiring");
        let mut protected = Vec::new();
        for track in board.tracks() {
            let Some(net) = track.net.as_ref().and_then(|net| net_names.get(net)) else {
                continue;
            };
            if !copper.contains(&track.layer) || track.start == track.end {
                continue;
            }
            let layer = &track.layer;
            let width = um(track.width.0);
            let (start, end) = (xy(track.start), xy(track.end));
            let net = quoted(net);
            let path = format!("(path {layer} {width} {start} {end})");
            self.line(&format!("(wire {path} (net {net}) (type protect))"));
            protected.push(track.uuid);
        }
        for via in vias {
            let Some(net) = via.net.as_ref().and_then(|net| net_names.get(net)) else {
                continue;
            };
            let name = quoted(&self.via_name(&ViaKind::of(via)));
            let (at, net) = (xy(via.position), quoted(net));
            self.line(&format!("(via {name} {at} (net {net}) (type protect))"));
            protected.push(via.uuid);
        }
        self.close();
        protected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_micrometers_to_the_nanometer() {
        assert_eq!(um(0), "0");
        assert_eq!(um(825_000), "825");
        assert_eq!(um(1_234_567), "1234.567");
        assert_eq!(um(-1_500), "-1.5");
        assert_eq!(um(-20), "-0.02");
        assert_eq!(xy(Point::new(Nm(1_000), Nm(2_000))), "1 -2");
    }

    #[test]
    fn net_names_that_cant_be_quoted_get_unused_aliases() {
        let names = [
            "GND".to_owned(),
            "/OUT A".to_owned(),
            "say \"hi\"".to_owned(),
            "TronNet1".to_owned(),
            "Ω".to_owned(),
        ];
        let dsn = dsn_net_names(names.iter());
        assert_eq!(dsn["GND"], "GND");
        assert_eq!(dsn["/OUT A"], "/OUT A");
        assert_eq!(dsn["TronNet1"], "TronNet1");
        assert_eq!(dsn["say \"hi\""], "TronNet2");
        assert_eq!(dsn["Ω"], "TronNet3");
    }

    #[test]
    fn rounded_corners_lie_outside_the_arcs() {
        let square = [
            Point::new(Nm(0), Nm(0)),
            Point::new(Nm(1_000_000), Nm(0)),
            Point::new(Nm(1_000_000), Nm(1_000_000)),
            Point::new(Nm(0), Nm(1_000_000)),
        ];
        let radius = 250_000.0;
        let outline = rounded(&square, Nm(250_000));
        assert_eq!(outline.len(), 4 * 5);
        for point in &outline {
            let x = (point.x.0 as f64).clamp(0.0, 1_000_000.0);
            let y = (point.y.0 as f64).clamp(0.0, 1_000_000.0);
            let reach = (point.x.0 as f64 - x).hypot(point.y.0 as f64 - y);
            assert!(reach >= radius - 1.0, "{point:?} is {reach} from the core");
        }
        let corner = outline.iter().find(|p| p.x.0 < 0 && p.y.0 < 0).unwrap();
        assert!(corner.x.0 > -250_000 && corner.y.0 > -250_000, "{corner:?}");
    }

    #[test]
    fn components_keep_plain_unique_references() {
        let board = Board::parse(
            "(kicad_pcb (version 20260206) \
             (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal)) \
             (footprint \"R\" (layer \"F.Cu\") (uuid \"00000000-0000-4000-8000-000000000001\") \
             (at 0 0) (property \"Reference\" \"R1\") \
             (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (net \"A\"))) \
             (footprint \"R\" (layer \"F.Cu\") (uuid \"00000000-0000-4000-8000-000000000002\") \
             (at 5 0) (property \"Reference\" \"r1\") \
             (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (net \"A\"))) \
             (footprint \"R\" (layer \"F.Cu\") (uuid \"00000000-0000-4000-8000-000000000003\") \
             (at 9 0) (property \"Reference\" \"U-2\") \
             (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Mask\"))))",
        )
        .unwrap();
        let pads = board_pads(&board);
        let copper = board.copper_layer_names();
        let placed = footprint_pins(&pads, &copper);
        let names: Vec<&str> = placed.iter().map(|f| f.component.as_str()).collect();
        assert_eq!(names, ["Fp1", "Fp2"]);
        let pins = net_pins(&placed);
        assert_eq!(pins["A"], ["Fp1-1", "Fp2-1"]);
    }
}
