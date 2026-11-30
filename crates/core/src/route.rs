//! Routed copper: tracks (`segment`), vias, and zones, read from and written to the board
//! file in KiCad 10's form, where items name their net, as in `(net "GND")`.
//!
//! The typed fields are the ones Tron draws, connects, fills, and checks. Track arcs, via
//! padstacks, tenting, and other zone options pass through untouched in the file.

use std::collections::BTreeSet;

use uuid::Uuid;

use crate::board::{Board, MAX_COORDINATE};
use crate::copper::child_net;
use crate::design_rules::MAX_RULE;
use crate::kicad::mm_text;
use crate::kicad_value::{child_text, flag, length, number, point, points, text_arg};
use crate::sexpr::SExpr;
use crate::units::{Nm, Point};
use crate::wiring::{node_uuid, uuid_node, xy_node};

/// KiCad's zone clearance for a new zone.
pub const DEFAULT_ZONE_CLEARANCE: Nm = Nm(500_000);
/// KiCad's minimum zone fill width for a new zone.
pub const DEFAULT_ZONE_MIN_THICKNESS: Nm = Nm(250_000);
/// KiCad's thermal relief gap for a new zone.
pub const DEFAULT_THERMAL_GAP: Nm = Nm(500_000);
/// KiCad's thermal spoke width for a new zone.
pub const DEFAULT_THERMAL_SPOKE: Nm = Nm(500_000);

/// One straight track: a top-level `(segment ...)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub uuid: Uuid,
    pub start: Point,
    pub end: Point,
    pub width: Nm,
    pub layer: String,
    pub net: Option<String>,
    pub locked: bool,
}

impl Track {
    /// Reads a `(segment ...)` node. `None` when it isn't one or a typed field is missing.
    pub fn read(node: &SExpr) -> Option<Track> {
        if node.head() != Some("segment") {
            return None;
        }
        Some(Track {
            uuid: node_uuid(node)?,
            start: point(node.child("start")?).ok()?,
            end: point(node.child("end")?).ok()?,
            width: length(node.child("width")?, 0).ok()?,
            layer: child_text(node, "layer")?.to_owned(),
            net: child_net(node),
            locked: flag(node, "locked"),
        })
    }

    /// The `(segment ...)` node KiCad 10 writes for the track.
    pub fn to_node(&self) -> SExpr {
        let mut items = vec![
            xy_pair("start", self.start),
            xy_pair("end", self.end),
            length_node("width", self.width),
        ];
        if self.locked {
            items.push(SExpr::node("locked", vec![SExpr::atom("yes")]));
        }
        items.push(string_node("layer", &self.layer));
        items.push(net_node(self.net.as_deref()));
        items.push(uuid_node(self.uuid));
        SExpr::node("segment", items)
    }
}

/// A plated via: a top-level `(via ...)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Via {
    pub uuid: Uuid,
    pub position: Point,
    /// The pad diameter.
    pub size: Nm,
    pub drill: Nm,
    /// The outermost copper layers it joins, such as `F.Cu` and `B.Cu`.
    pub layers: (String, String),
    pub net: Option<String>,
}

impl Via {
    /// Reads a `(via ...)` node. `None` when it isn't one or a typed field is missing.
    pub fn read(node: &SExpr) -> Option<Via> {
        if node.head() != Some("via") {
            return None;
        }
        let layers = node.child("layers")?;
        Some(Via {
            uuid: node_uuid(node)?,
            position: point(node.child("at")?).ok()?,
            size: length(node.child("size")?, 0).ok()?,
            drill: length(node.child("drill")?, 0).ok()?,
            layers: (
                text_arg(layers, 0)?.to_owned(),
                text_arg(layers, 1)?.to_owned(),
            ),
            net: child_net(node),
        })
    }

    /// The `(via ...)` node KiCad 10 writes for a through via.
    pub fn to_node(&self) -> SExpr {
        let layers = vec![
            SExpr::string(self.layers.0.as_str()),
            SExpr::string(self.layers.1.as_str()),
        ];
        SExpr::node(
            "via",
            vec![
                xy_pair("at", self.position),
                length_node("size", self.size),
                length_node("drill", self.drill),
                SExpr::node("layers", layers),
                net_node(self.net.as_deref()),
                uuid_node(self.uuid),
            ],
        )
    }
}

/// How a zone joins pads of its own net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadConnection {
    /// Thermal reliefs: spokes across a gap. KiCad's default.
    Thermal,
    /// Solid copper.
    Solid,
    /// Thermal reliefs for through-hole pads, solid copper for the rest.
    ThermalThroughHoleOnly,
    /// Not joined.
    None,
}

/// One `(filled_polygon ...)` of a zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneFill {
    pub layer: String,
    pub points: Vec<Point>,
}

/// A copper zone or rule area: a top-level `(zone ...)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub uuid: Uuid,
    pub net: Option<String>,
    pub name: Option<String>,
    pub layers: Vec<String>,
    /// The outline the user drew.
    pub outline: Vec<Point>,
    pub priority: u32,
    pub connection: PadConnection,
    pub clearance: Nm,
    pub min_thickness: Nm,
    pub thermal_gap: Nm,
    pub thermal_spoke: Nm,
    /// A rule area (keepout) rather than copper.
    pub keepout: bool,
    pub fills: Vec<ZoneFill>,
}

impl Zone {
    /// Reads a `(zone ...)` node. `None` when it isn't one or it has no UUID or outline.
    /// Settings that are missing take KiCad's defaults.
    pub fn read(node: &SExpr) -> Option<Zone> {
        if node.head() != Some("zone") {
            return None;
        }
        let layers = match node.child("layers") {
            Some(layers) => layers.args().iter().filter_map(SExpr::text).collect(),
            None => vec![child_text(node, "layer")?],
        };
        let connect = node.child("connect_pads");
        let connection = match connect.and_then(|node| text_arg(node, 0)) {
            Some("yes") => PadConnection::Solid,
            Some("no") => PadConnection::None,
            Some("thru_hole_only") => PadConnection::ThermalThroughHoleOnly,
            _ => PadConnection::Thermal,
        };
        let fill = node.child("fill");
        let setting = |parent: Option<&SExpr>, head: &str, default: Nm| {
            parent
                .and_then(|parent| parent.child(head))
                .and_then(|child| length(child, 0).ok())
                .unwrap_or(default)
        };
        let fills = node
            .args()
            .iter()
            .filter(|item| item.head() == Some("filled_polygon"))
            .filter_map(read_fill)
            .collect();
        Some(Zone {
            uuid: node_uuid(node)?,
            net: child_net(node),
            name: child_text(node, "name").map(str::to_owned),
            layers: layers.into_iter().map(str::to_owned).collect(),
            outline: points(node.child("polygon")?).ok()?,
            priority: node
                .child("priority")
                .and_then(|priority| number(priority, 0).ok())
                .map_or(0, |priority| priority.max(0.0) as u32),
            connection,
            clearance: setting(connect, "clearance", DEFAULT_ZONE_CLEARANCE),
            min_thickness: setting(Some(node), "min_thickness", DEFAULT_ZONE_MIN_THICKNESS),
            thermal_gap: setting(fill, "thermal_gap", DEFAULT_THERMAL_GAP),
            thermal_spoke: setting(fill, "thermal_bridge_width", DEFAULT_THERMAL_SPOKE),
            keepout: node.child("keepout").is_some(),
            fills,
        })
    }

    /// The zone's settings as the user edits them, on its first layer.
    pub fn settings(&self) -> ZoneSettings {
        ZoneSettings {
            net: self.net.clone(),
            name: self.name.clone(),
            layer: self.layers.first().cloned().unwrap_or_default(),
            priority: self.priority,
            connection: self.connection,
            clearance: self.clearance,
            min_thickness: self.min_thickness,
            thermal_gap: self.thermal_gap,
            thermal_spoke: self.thermal_spoke,
            keepout: self.keepout,
        }
    }
}

/// The highest zone priority Tron writes.
pub const MAX_ZONE_PRIORITY: u32 = 1000;
/// The longest zone name.
pub const MAX_ZONE_NAME_CHARS: usize = 256;

/// The settings of a zone the user draws or edits, on one copper layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneSettings {
    /// The net a copper zone pours. Rule areas have none.
    pub net: Option<String>,
    pub name: Option<String>,
    pub layer: String,
    pub priority: u32,
    pub connection: PadConnection,
    pub clearance: Nm,
    pub min_thickness: Nm,
    pub thermal_gap: Nm,
    pub thermal_spoke: Nm,
    /// A rule area that keeps tracks, vias, pads, and copper pours out.
    pub keepout: bool,
}

impl ZoneSettings {
    /// Checks the settings against `board`. Fails with a message for the user when the
    /// layer or net isn't on the board, the name is too long or spans lines, the priority
    /// is above [`MAX_ZONE_PRIORITY`], or a length is out of range.
    pub fn check(&self, board: &Board) -> Result<(), String> {
        if !board.copper_layer_names().contains(&self.layer) {
            return Err(format!("The board has no {} layer.", self.layer));
        }
        if let Some(net) = self.net.as_ref().filter(|_| !self.keepout)
            && !board_nets(board).contains(net)
        {
            return Err(format!("The board has no net named {net}."));
        }
        if let Some(name) = &self.name
            && (name.chars().count() > MAX_ZONE_NAME_CHARS || name.contains(['\n', '\r']))
        {
            return Err(format!(
                "Zone names must be a single line of at most {MAX_ZONE_NAME_CHARS} characters."
            ));
        }
        if self.priority > MAX_ZONE_PRIORITY {
            return Err(format!("Zone priority can be at most {MAX_ZONE_PRIORITY}."));
        }
        if self.clearance.0 < 0 || self.clearance > MAX_RULE {
            return Err("The zone clearance must be between 0 and 25 mm.".to_owned());
        }
        let lengths = [
            ("minimum width", self.min_thickness),
            ("thermal relief gap", self.thermal_gap),
            ("thermal spoke width", self.thermal_spoke),
        ];
        for (what, value) in lengths {
            if value.0 <= 0 || value > MAX_RULE {
                return Err(format!(
                    "The zone's {what} must be greater than 0 mm and at most 25 mm."
                ));
            }
        }
        Ok(())
    }
}

/// The `(zone ...)` node KiCad 10 writes for a new, unfilled zone.
pub fn zone_node(settings: &ZoneSettings, outline: &[Point], uuid: Uuid) -> SExpr {
    let pts = SExpr::node("pts", outline.iter().copied().map(xy_node).collect());
    let thickness = SExpr::node("filled_areas_thickness", vec![SExpr::atom("no")]);
    let mut items = zone_head(settings, uuid, default_hatch());
    items.push(thickness);
    items.extend(keepout_node(settings));
    items.push(fill_node(settings, Vec::new()));
    items.push(SExpr::node("polygon", vec![pts]));
    SExpr::node("zone", items)
}

/// The zone `node` with `settings` in place of its own and its fill dropped. The outline,
/// hatching, and every setting Tron doesn't edit stay as they were. `None` when the node
/// has no UUID or outline.
pub fn edited_zone_node(node: &SExpr, settings: &ZoneSettings) -> Option<SExpr> {
    let uuid = node_uuid(node)?;
    let polygon = node.child("polygon")?.clone();
    let hatch = node.child("hatch").cloned().unwrap_or_else(default_hatch);
    let mut items = zone_head(settings, uuid, hatch);
    for item in node.args() {
        let edited = item
            .head()
            .is_some_and(|head| EDITED_ZONE_NODES.contains(&head));
        if !edited {
            items.push(item.clone());
        }
    }
    items.extend(keepout_node(settings));
    items.push(fill_node(settings, fill_extras(node)));
    items.push(polygon);
    Some(SExpr::node("zone", items))
}

/// KiCad's hatching for a new zone: `(hatch edge 0.5)`.
fn default_hatch() -> SExpr {
    SExpr::node("hatch", vec![SExpr::atom("edge"), SExpr::atom("0.5")])
}

/// The children of a zone's `(fill ...)` other than the fill flag and the thermal relief
/// sizes, such as smoothing and island removal.
fn fill_extras(zone: &SExpr) -> Vec<SExpr> {
    let Some(fill) = zone.child("fill") else {
        return Vec::new();
    };
    let mut extras = Vec::new();
    for item in fill.args() {
        let sized = matches!(item.head(), Some("thermal_gap" | "thermal_bridge_width"));
        if item.head().is_some() && !sized {
            extras.push(item.clone());
        }
    }
    extras
}

/// The children of a zone that [`edited_zone_node`] writes itself.
const EDITED_ZONE_NODES: [&str; 16] = [
    "net",
    "net_name",
    "layer",
    "layers",
    "uuid",
    "tstamp",
    "name",
    "hatch",
    "priority",
    "connect_pads",
    "min_thickness",
    "keepout",
    "fill",
    "polygon",
    "filled_polygon",
    "fill_segments",
];

/// The zone `node` with `fills` as its filled polygons, marked filled when there are any.
pub fn filled_zone_node(node: &SExpr, fills: &[ZoneFill]) -> SExpr {
    let filled = !fills.is_empty();
    let mut items: Vec<SExpr> = Vec::with_capacity(node.args().len() + fills.len());
    let mut has_fill = false;
    for item in node.args() {
        match item.head() {
            Some("filled_polygon" | "fill_segments") => {}
            Some("fill") => {
                has_fill = true;
                let rest = item.args().iter().filter(|arg| arg.head().is_some());
                let mut args: Vec<SExpr> = Vec::new();
                if filled {
                    args.push(SExpr::atom("yes"));
                }
                args.extend(rest.cloned());
                items.push(SExpr::node("fill", args));
            }
            _ => items.push(item.clone()),
        }
    }
    let polygon = items.iter().position(|item| item.head() == Some("polygon"));
    if !has_fill && filled {
        let at = polygon.unwrap_or(items.len());
        items.insert(at, SExpr::node("fill", vec![SExpr::atom("yes")]));
    }
    let after = items
        .iter()
        .position(|item| item.head() == Some("polygon"))
        .map_or(items.len(), |index| index + 1);
    let tail = items.split_off(after);
    items.extend(fills.iter().map(filled_polygon_node));
    items.extend(tail);
    SExpr::node("zone", items)
}

/// `(filled_polygon (layer "F.Cu") (pts ...))` for one piece of a zone's fill.
fn filled_polygon_node(fill: &ZoneFill) -> SExpr {
    let pts = SExpr::node("pts", fill.points.iter().copied().map(xy_node).collect());
    let layer = string_node("layer", &fill.layer);
    SExpr::node("filled_polygon", vec![layer, pts])
}

/// The leading children of a zone node: net, layer, UUID, name, hatching, priority, pad
/// connection, and minimum width, in KiCad's order.
fn zone_head(settings: &ZoneSettings, uuid: Uuid, hatch: SExpr) -> Vec<SExpr> {
    let mut items = Vec::new();
    if let Some(net) = settings.net.as_ref().filter(|_| !settings.keepout) {
        items.push(string_node("net", net));
    }
    items.push(string_node("layer", &settings.layer));
    items.push(uuid_node(uuid));
    if let Some(name) = settings.name.as_ref().filter(|name| !name.is_empty()) {
        items.push(string_node("name", name));
    }
    items.push(hatch);
    if settings.priority > 0 {
        let priority = SExpr::atom(settings.priority.to_string());
        items.push(SExpr::node("priority", vec![priority]));
    }
    let mut connect = Vec::new();
    match settings.connection {
        PadConnection::Thermal => {}
        PadConnection::Solid => connect.push(SExpr::atom("yes")),
        PadConnection::None => connect.push(SExpr::atom("no")),
        PadConnection::ThermalThroughHoleOnly => connect.push(SExpr::atom("thru_hole_only")),
    }
    connect.push(length_node("clearance", settings.clearance));
    items.push(SExpr::node("connect_pads", connect));
    items.push(length_node("min_thickness", settings.min_thickness));
    items
}

/// The `(keepout ...)` of a rule area, which keeps out everything but footprints.
fn keepout_node(settings: &ZoneSettings) -> Option<SExpr> {
    if !settings.keepout {
        return None;
    }
    let rule = |head: &str, allowed: bool| {
        let value = if allowed { "allowed" } else { "not_allowed" };
        SExpr::node(head, vec![SExpr::atom(value)])
    };
    Some(SExpr::node(
        "keepout",
        vec![
            rule("tracks", false),
            rule("vias", false),
            rule("pads", false),
            rule("copperpour", false),
            rule("footprints", true),
        ],
    ))
}

/// The `(fill ...)` of an unfilled zone: the thermal relief sizes, then `extras` from the
/// file.
fn fill_node(settings: &ZoneSettings, extras: Vec<SExpr>) -> SExpr {
    let mut items = Vec::with_capacity(extras.len() + 2);
    items.push(length_node("thermal_gap", settings.thermal_gap));
    items.push(length_node("thermal_bridge_width", settings.thermal_spoke));
    items.extend(extras);
    SExpr::node("fill", items)
}

/// Reads one `(filled_polygon (layer "F.Cu") (pts ...))`.
fn read_fill(node: &SExpr) -> Option<ZoneFill> {
    Some(ZoneFill {
        layer: child_text(node, "layer")?.to_owned(),
        points: points(node).ok()?,
    })
}

impl Board {
    /// Every readable track, in file order.
    pub fn tracks(&self) -> Vec<Track> {
        self.items().iter().filter_map(Track::read).collect()
    }

    /// Every readable via, in file order.
    pub fn vias(&self) -> Vec<Via> {
        self.items().iter().filter_map(Via::read).collect()
    }

    /// Every readable zone, rule areas included, in file order.
    pub fn zones(&self) -> Vec<Zone> {
        self.items().iter().filter_map(Zone::read).collect()
    }

    /// The child index a new track or via goes at: after the last footprint, graphic,
    /// track, or via, before zones and groups, where KiCad writes them.
    pub(crate) fn route_insert_index(&self) -> usize {
        let items = self.items();
        let before = items
            .iter()
            .position(|item| matches!(item.head(), Some("zone" | "group" | "generated")));
        let index = before.unwrap_or(items.len());
        let after_footprints = self.footprint_insert_index() - 1;
        index.max(after_footprints.min(items.len())) + 1
    }

    /// The child index a new zone goes at: after every other item, before groups.
    pub(crate) fn zone_insert_index(&self) -> usize {
        let items = self.items();
        let before = items
            .iter()
            .position(|item| matches!(item.head(), Some("group" | "generated")));
        before.unwrap_or(items.len()) + 1
    }
}

/// The most segments, and separately the most vias, one route can have.
pub const MAX_ROUTE_ITEMS: usize = 1024;

/// One straight piece of a route the user drew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSegment {
    pub start: Point,
    pub end: Point,
    pub layer: String,
}

/// A finished interactive route: connected segments and the vias where it changes layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteRequest {
    pub net: Option<String>,
    pub width: Nm,
    pub via_diameter: Nm,
    pub via_drill: Nm,
    pub segments: Vec<RouteSegment>,
    pub vias: Vec<Point>,
}

/// The track and via nodes for `request`, with UUIDs from `fresh`. Fails with a message
/// for the user when the route isn't connected, has a segment that isn't horizontal,
/// vertical, or diagonal, uses a layer the board lacks, changes layer without a via, puts
/// a via off the route, leaves KiCad's coordinate range, or names a net the board doesn't
/// have.
pub fn route_nodes(
    board: &Board,
    request: &RouteRequest,
    fresh: &mut impl FnMut() -> Uuid,
) -> Result<Vec<SExpr>, String> {
    check_route(board, request)?;
    let mut nodes = Vec::with_capacity(request.segments.len() + request.vias.len());
    for segment in &request.segments {
        let track = Track {
            uuid: fresh(),
            start: segment.start,
            end: segment.end,
            width: request.width,
            layer: segment.layer.clone(),
            net: request.net.clone(),
            locked: false,
        };
        nodes.push(track.to_node());
    }
    for &position in &request.vias {
        let via = Via {
            uuid: fresh(),
            position,
            size: request.via_diameter,
            drill: request.via_drill,
            layers: ("F.Cu".to_owned(), "B.Cu".to_owned()),
            net: request.net.clone(),
        };
        nodes.push(via.to_node());
    }
    Ok(nodes)
}

/// The checks [`route_nodes`] makes.
fn check_route(board: &Board, request: &RouteRequest) -> Result<(), String> {
    let segments = &request.segments;
    if segments.is_empty() {
        return Err("A route needs at least one segment.".to_owned());
    }
    if segments.len() > MAX_ROUTE_ITEMS || request.vias.len() > MAX_ROUTE_ITEMS {
        return Err(format!(
            "A route can have at most {MAX_ROUTE_ITEMS} segments and {MAX_ROUTE_ITEMS} vias."
        ));
    }
    if request.width.0 <= 0 || request.width > MAX_RULE {
        return Err("The track width must be greater than 0 and at most 25 mm.".to_owned());
    }
    if !request.vias.is_empty() {
        let size = request.via_diameter;
        if request.via_drill.0 <= 0 || request.via_drill >= size || size > MAX_RULE {
            return Err("The via drill must be positive and smaller than the via.".to_owned());
        }
    }
    let copper = board.copper_layer_names();
    for (index, segment) in segments.iter().enumerate() {
        if !copper.contains(&segment.layer) {
            return Err(format!("The board has no {} layer.", segment.layer));
        }
        if !in_range(segment.start) || !in_range(segment.end) {
            return Err("The route leaves the area KiCad boards can hold.".to_owned());
        }
        let dx = (segment.end.x - segment.start.x).abs();
        let dy = (segment.end.y - segment.start.y).abs();
        if dx == Nm::ZERO && dy == Nm::ZERO {
            return Err("A route segment has no length.".to_owned());
        }
        if dx != Nm::ZERO && dy != Nm::ZERO && dx != dy {
            return Err("Route segments must be horizontal, vertical, or diagonal.".to_owned());
        }
        let Some(next) = segments.get(index + 1) else {
            continue;
        };
        if next.start != segment.end {
            return Err("The route's segments must join end to start.".to_owned());
        }
        if next.layer != segment.layer && !request.vias.contains(&segment.end) {
            return Err("The route changes layer without a via.".to_owned());
        }
    }
    let on_route = |point: &Point| {
        segments
            .iter()
            .any(|segment| segment.start == *point || segment.end == *point)
    };
    if !request.vias.iter().all(on_route) {
        return Err("Every via must sit on a corner or end of the route.".to_owned());
    }
    if let Some(net) = &request.net
        && !board_nets(board).contains(net)
    {
        return Err(format!("The board has no net named {net}."));
    }
    Ok(())
}

/// The most tracks, and separately the most vias, one routing import can add.
pub const MAX_ROUTING_ITEMS: usize = 100_000;

/// Checks tracks and vias made outside the route tool, such as by the autorouter, against
/// `board`. Unlike an interactive route they may run at any angle and needn't join. Fails
/// with a message for the user when there are too many, a track has no length or leaves
/// KiCad's range, a layer, width, via size, or net doesn't fit the board, or a via joins
/// a layer to itself.
pub fn check_routing(board: &Board, tracks: &[Track], vias: &[Via]) -> Result<(), String> {
    if tracks.len() > MAX_ROUTING_ITEMS || vias.len() > MAX_ROUTING_ITEMS {
        return Err(format!(
            "Routing can add at most {MAX_ROUTING_ITEMS} tracks and {MAX_ROUTING_ITEMS} vias."
        ));
    }
    let copper = board.copper_layer_names();
    let nets = board_nets(board);
    let known_net = |net: &Option<String>| net.as_ref().is_none_or(|net| nets.contains(net));
    for track in tracks {
        if !copper.contains(&track.layer) {
            return Err(format!("The board has no {} layer.", track.layer));
        }
        if !in_range(track.start) || !in_range(track.end) {
            return Err("A track leaves the area KiCad boards can hold.".to_owned());
        }
        if track.start == track.end {
            return Err("A track has no length.".to_owned());
        }
        if track.width.0 <= 0 || track.width > MAX_RULE {
            return Err("The track width must be greater than 0 and at most 25 mm.".to_owned());
        }
        if !known_net(&track.net) {
            let net = track.net.as_deref().unwrap_or_default();
            return Err(format!("The board has no net named {net}."));
        }
    }
    for via in vias {
        let (first, last) = &via.layers;
        if !copper.contains(first) || !copper.contains(last) || first == last {
            return Err(format!("A via can't join {first} to {last} on this board."));
        }
        if !in_range(via.position) {
            return Err("A via leaves the area KiCad boards can hold.".to_owned());
        }
        if via.drill.0 <= 0 || via.drill >= via.size || via.size > MAX_RULE {
            return Err("The via drill must be positive and smaller than the via.".to_owned());
        }
        if !known_net(&via.net) {
            let net = via.net.as_deref().unwrap_or_default();
            return Err(format!("The board has no net named {net}."));
        }
    }
    Ok(())
}

impl Board {
    /// Whether the board has curved tracks, top-level `(arc ...)` items, which Tron passes
    /// through without reading.
    pub fn has_track_arcs(&self) -> bool {
        self.items().iter().any(|item| item.head() == Some("arc"))
    }
}

/// Whether `point` lies in KiCad's 32-bit nanometer range.
fn in_range(point: Point) -> bool {
    point.x.abs() <= MAX_COORDINATE && point.y.abs() <= MAX_COORDINATE
}

/// The name of every net a pad, track, via, or zone on the board carries.
pub fn board_nets(board: &Board) -> BTreeSet<String> {
    let mut nets = BTreeSet::new();
    for footprint in board.footprints() {
        nets.extend(footprint.pads.into_iter().filter_map(|pad| pad.net));
    }
    nets.extend(board.tracks().into_iter().filter_map(|track| track.net));
    nets.extend(board.vias().into_iter().filter_map(|via| via.net));
    nets.extend(board.zones().into_iter().filter_map(|zone| zone.net));
    nets
}

/// `(head x y)` in millimeters.
fn xy_pair(head: &str, at: Point) -> SExpr {
    let x = SExpr::atom(mm_text(at.x));
    let y = SExpr::atom(mm_text(at.y));
    SExpr::node(head, vec![x, y])
}

/// `(head value)` in millimeters.
fn length_node(head: &str, value: Nm) -> SExpr {
    SExpr::node(head, vec![SExpr::atom(mm_text(value))])
}

/// `(head "text")`.
fn string_node(head: &str, text: &str) -> SExpr {
    SExpr::node(head, vec![SExpr::string(text)])
}

/// `(net "Name")`, or `(net "")` for an item without a net, as KiCad 10 writes it.
fn net_node(net: Option<&str>) -> SExpr {
    string_node("net", net.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sexpr::parse;

    fn at(x: i64, y: i64) -> Point {
        Point::new(Nm(x), Nm(y))
    }

    #[test]
    fn tracks_and_vias_round_trip_in_kicad_10_form() {
        let text = "(segment (start 1 2.5) (end 3 2.5) (width 0.2) (layer \"F.Cu\") \
                    (net \"GND\") (uuid \"00000000-0000-4000-8000-000000000001\"))";
        let node = parse(text).unwrap();
        let track = Track::read(&node).unwrap();
        assert_eq!(track.start, at(1_000_000, 2_500_000));
        assert_eq!(track.width, Nm(200_000));
        assert_eq!(track.net.as_deref(), Some("GND"));
        assert!(!track.locked);
        assert_eq!(track.to_node(), node);

        let text = "(via (at 3 2.5) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") \
                    (net \"\") (uuid \"00000000-0000-4000-8000-000000000002\"))";
        let node = parse(text).unwrap();
        let via = Via::read(&node).unwrap();
        assert_eq!(via.size, Nm(600_000));
        assert_eq!(via.net, None);
        assert_eq!(via.layers.1, "B.Cu");
        assert_eq!(via.to_node(), node);
    }

    #[test]
    fn zones_read_their_settings_and_fills() {
        let text = "(zone (net \"GND\") (layer \"B.Cu\") \
                    (uuid \"00000000-0000-4000-8000-000000000003\") (hatch edge 0.5) \
                    (priority 2) (connect_pads (clearance 0.3)) (min_thickness 0.2) \
                    (fill yes (thermal_gap 0.4) (thermal_bridge_width 0.35)) \
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))) \
                    (filled_polygon (layer \"B.Cu\") (pts (xy 1 1) (xy 9 1) (xy 9 9))))";
        let zone = Zone::read(&parse(text).unwrap()).unwrap();
        assert_eq!(zone.layers, ["B.Cu"]);
        assert_eq!(zone.priority, 2);
        assert_eq!(zone.connection, PadConnection::Thermal);
        assert_eq!(zone.clearance, Nm(300_000));
        assert_eq!(zone.min_thickness, Nm(200_000));
        assert_eq!(zone.thermal_gap, Nm(400_000));
        assert_eq!(zone.thermal_spoke, Nm(350_000));
        assert_eq!(zone.outline.len(), 4);
        assert_eq!(zone.fills.len(), 1);
        assert_eq!(zone.fills[0].points[2], at(9_000_000, 9_000_000));

        let bare = "(zone (net \"A\") (layers \"F.Cu\" \"B.Cu\") \
                    (uuid \"00000000-0000-4000-8000-000000000004\") (connect_pads yes) \
                    (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let zone = Zone::read(&parse(bare).unwrap()).unwrap();
        assert_eq!(zone.layers, ["F.Cu", "B.Cu"]);
        assert_eq!(zone.connection, PadConnection::Solid);
        assert_eq!(zone.clearance, DEFAULT_ZONE_CLEARANCE);
        assert_eq!(zone.thermal_spoke, DEFAULT_THERMAL_SPOKE);
        assert!(zone.fills.is_empty());
    }

    #[test]
    fn routes_go_after_footprints_and_before_zones() {
        let board = Board::parse(
            "(kicad_pcb (version 20260206) (layers) \
             (footprint \"R\" (layer \"F.Cu\") (uuid \"00000000-0000-4000-8000-000000000005\") \
             (at 0 0)) \
             (zone (net \"A\") (layer \"F.Cu\") (uuid \"00000000-0000-4000-8000-000000000006\") \
             (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1)))))",
        )
        .unwrap();
        assert_eq!(board.route_insert_index(), 4);
        assert_eq!(board.zones().len(), 1);
    }
}
