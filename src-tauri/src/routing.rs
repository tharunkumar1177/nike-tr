//! Routed copper as the UI sees it: tracks, vias, and zones, the design rules, the
//! finished interactive route and zone settings the UI sends back to be committed, and the
//! design rules violations.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tron_core::{
    Board, DesignRules, DrcItem, DrcRule, Nm, PadConnection, Point, RouteRequest, RouteSegment,
    Track, Via, Xy, Zone, ZoneSettings,
};
use ts_rs::TS;
use uuid::Uuid;

use crate::ipc::ErcSeverity;

/// A straight track on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BoardTrack {
    pub uuid: Uuid,
    pub start: Xy,
    pub end: Xy,
    #[ts(type = "number")]
    pub width_nm: i64,
    pub layer: String,
    pub net: Option<String>,
}

impl From<&Track> for BoardTrack {
    /// The IPC form of a track.
    fn from(track: &Track) -> BoardTrack {
        BoardTrack {
            uuid: track.uuid,
            start: Xy::from(track.start),
            end: Xy::from(track.end),
            width_nm: track.width.0,
            layer: track.layer.clone(),
            net: track.net.clone(),
        }
    }
}

/// A via on the board, joining the copper layers from its first to its last layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BoardVia {
    pub uuid: Uuid,
    pub position: Xy,
    #[ts(type = "number")]
    pub diameter_nm: i64,
    #[ts(type = "number")]
    pub drill_nm: i64,
    pub layers: Vec<String>,
    pub net: Option<String>,
}

impl From<&Via> for BoardVia {
    /// The IPC form of a via.
    fn from(via: &Via) -> BoardVia {
        BoardVia {
            uuid: via.uuid,
            position: Xy::from(via.position),
            diameter_nm: via.size.0,
            drill_nm: via.drill.0,
            layers: vec![via.layers.0.clone(), via.layers.1.clone()],
            net: via.net.clone(),
        }
    }
}

/// One filled polygon of a zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BoardZoneFill {
    pub layer: String,
    pub points: Vec<Xy>,
}

/// How a zone joins pads of its own net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ZoneConnection {
    Thermal,
    Solid,
    ThermalThroughHoleOnly,
    None,
}

impl From<PadConnection> for ZoneConnection {
    /// The IPC form of a pad connection.
    fn from(connection: PadConnection) -> ZoneConnection {
        match connection {
            PadConnection::Thermal => ZoneConnection::Thermal,
            PadConnection::Solid => ZoneConnection::Solid,
            PadConnection::ThermalThroughHoleOnly => ZoneConnection::ThermalThroughHoleOnly,
            PadConnection::None => ZoneConnection::None,
        }
    }
}

impl From<ZoneConnection> for PadConnection {
    /// The core form of the pad connection the UI sent.
    fn from(connection: ZoneConnection) -> PadConnection {
        match connection {
            ZoneConnection::Thermal => PadConnection::Thermal,
            ZoneConnection::Solid => PadConnection::Solid,
            ZoneConnection::ThermalThroughHoleOnly => PadConnection::ThermalThroughHoleOnly,
            ZoneConnection::None => PadConnection::None,
        }
    }
}

/// A copper zone or rule area on the board, with its settings and fill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BoardZone {
    pub uuid: Uuid,
    pub net: Option<String>,
    pub name: Option<String>,
    pub layers: Vec<String>,
    pub outline: Vec<Xy>,
    pub priority: u32,
    pub connection: ZoneConnection,
    #[ts(type = "number")]
    pub clearance_nm: i64,
    #[ts(type = "number")]
    pub min_thickness_nm: i64,
    #[ts(type = "number")]
    pub thermal_gap_nm: i64,
    #[ts(type = "number")]
    pub thermal_spoke_nm: i64,
    pub keepout: bool,
    pub fills: Vec<BoardZoneFill>,
}

impl From<&Zone> for BoardZone {
    /// The IPC form of a zone.
    fn from(zone: &Zone) -> BoardZone {
        let fills = zone
            .fills
            .iter()
            .map(|fill| BoardZoneFill {
                layer: fill.layer.clone(),
                points: fill.points.iter().copied().map(Xy::from).collect(),
            })
            .collect();
        BoardZone {
            uuid: zone.uuid,
            net: zone.net.clone(),
            name: zone.name.clone(),
            layers: zone.layers.clone(),
            outline: zone.outline.iter().copied().map(Xy::from).collect(),
            priority: zone.priority,
            connection: zone.connection.into(),
            clearance_nm: zone.clearance.0,
            min_thickness_nm: zone.min_thickness.0,
            thermal_gap_nm: zone.thermal_gap.0,
            thermal_spoke_nm: zone.thermal_spoke.0,
            keepout: zone.keepout,
            fills,
        }
    }
}

/// The settings of a zone the UI adds or edits, in nanometers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ZoneProperties {
    pub net: Option<String>,
    pub name: Option<String>,
    pub layer: String,
    pub priority: u32,
    pub connection: ZoneConnection,
    #[ts(type = "number")]
    pub clearance_nm: i64,
    #[ts(type = "number")]
    pub min_thickness_nm: i64,
    #[ts(type = "number")]
    pub thermal_gap_nm: i64,
    #[ts(type = "number")]
    pub thermal_spoke_nm: i64,
    pub keepout: bool,
}

impl From<ZoneProperties> for ZoneSettings {
    /// The core form of the zone settings the UI sent. An empty name is no name.
    fn from(zone: ZoneProperties) -> ZoneSettings {
        ZoneSettings {
            net: zone.net,
            name: zone.name.filter(|name| !name.is_empty()),
            layer: zone.layer,
            priority: zone.priority,
            connection: zone.connection.into(),
            clearance: Nm(zone.clearance_nm),
            min_thickness: Nm(zone.min_thickness_nm),
            thermal_gap: Nm(zone.thermal_gap_nm),
            thermal_spoke: Nm(zone.thermal_spoke_nm),
            keepout: zone.keepout,
        }
    }
}

/// One design rules violation, located on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DrcViolation {
    pub id: String,
    pub rule: String,
    pub severity: ErcSeverity,
    pub message: String,
    pub position: Xy,
    pub layer: Option<String>,
    pub uuids: Vec<Uuid>,
}

/// The IPC form of `violations`. Unrouted connections are warnings and the rest errors.
/// Each id is the rule and the items involved, or the message when there are none, so a
/// violation keeps its id across runs while it lasts.
pub(crate) fn drc_violations(violations: Vec<tron_core::DrcViolation>) -> Vec<DrcViolation> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(violations.len());
    for violation in violations {
        let key = violation.rule.key();
        let mut id = if violation.items.is_empty() {
            format!("{key}:{}", violation.message)
        } else {
            let items: Vec<String> = violation.items.iter().map(item_id).collect();
            format!("{key}:{}", items.join("|"))
        };
        let repeats = seen.entry(id.clone()).or_default();
        *repeats += 1;
        if *repeats > 1 {
            id = format!("{id}#{repeats}");
        }
        let severity = match violation.rule {
            DrcRule::Unconnected => ErcSeverity::Warning,
            _ => ErcSeverity::Error,
        };
        let mut uuids: Vec<Uuid> = violation.items.iter().map(item_uuid).collect();
        uuids.dedup();
        out.push(DrcViolation {
            id,
            rule: key.to_owned(),
            severity,
            message: violation.message,
            position: Xy::from(violation.position),
            layer: violation.layer,
            uuids,
        });
    }
    out
}

/// A stable name for a violation item.
fn item_id(item: &DrcItem) -> String {
    match item {
        DrcItem::Pad { footprint, number } => format!("pad:{footprint}:{number}"),
        DrcItem::Track(uuid) => format!("track:{uuid}"),
        DrcItem::Via(uuid) => format!("via:{uuid}"),
        DrcItem::Zone(uuid) => format!("zone:{uuid}"),
    }
}

/// The board item a violation item belongs to: the footprint, for a pad.
fn item_uuid(item: &DrcItem) -> Uuid {
    match item {
        DrcItem::Pad { footprint, .. } => *footprint,
        DrcItem::Track(uuid) | DrcItem::Via(uuid) | DrcItem::Zone(uuid) => *uuid,
    }
}

/// The board design rules, in nanometers: the constraints DRC checks and the sizes new
/// tracks and vias get.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BoardDesignRules {
    #[ts(type = "number")]
    pub clearance_nm: i64,
    #[ts(type = "number")]
    pub min_track_width_nm: i64,
    #[ts(type = "number")]
    pub min_via_diameter_nm: i64,
    #[ts(type = "number")]
    pub min_via_drill_nm: i64,
    #[ts(type = "number")]
    pub min_annular_ring_nm: i64,
    #[ts(type = "number")]
    pub edge_clearance_nm: i64,
    #[ts(type = "number")]
    pub track_width_nm: i64,
    #[ts(type = "number")]
    pub via_diameter_nm: i64,
    #[ts(type = "number")]
    pub via_drill_nm: i64,
}

impl From<DesignRules> for BoardDesignRules {
    /// The IPC form of the design rules.
    fn from(rules: DesignRules) -> BoardDesignRules {
        BoardDesignRules {
            clearance_nm: rules.clearance.0,
            min_track_width_nm: rules.min_track_width.0,
            min_via_diameter_nm: rules.min_via_diameter.0,
            min_via_drill_nm: rules.min_via_drill.0,
            min_annular_ring_nm: rules.min_annular_ring.0,
            edge_clearance_nm: rules.edge_clearance.0,
            track_width_nm: rules.track_width.0,
            via_diameter_nm: rules.via_diameter.0,
            via_drill_nm: rules.via_drill.0,
        }
    }
}

impl From<BoardDesignRules> for DesignRules {
    /// The core form of the rules the UI sent.
    fn from(rules: BoardDesignRules) -> DesignRules {
        DesignRules {
            clearance: Nm(rules.clearance_nm),
            min_track_width: Nm(rules.min_track_width_nm),
            min_via_diameter: Nm(rules.min_via_diameter_nm),
            min_via_drill: Nm(rules.min_via_drill_nm),
            min_annular_ring: Nm(rules.min_annular_ring_nm),
            edge_clearance: Nm(rules.edge_clearance_nm),
            track_width: Nm(rules.track_width_nm),
            via_diameter: Nm(rules.via_diameter_nm),
            via_drill: Nm(rules.via_drill_nm),
        }
    }
}

/// One straight piece of a finished route.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoutePiece {
    pub start: Xy,
    pub end: Xy,
    pub layer: String,
}

/// A finished interactive route: its connected pieces in drawing order, and a via at each
/// point where it changes layer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrackRoute {
    pub net: Option<String>,
    #[ts(type = "number")]
    pub width_nm: i64,
    #[ts(type = "number")]
    pub via_diameter_nm: i64,
    #[ts(type = "number")]
    pub via_drill_nm: i64,
    pub pieces: Vec<RoutePiece>,
    pub vias: Vec<Xy>,
}

impl From<TrackRoute> for RouteRequest {
    /// The core form of the route the UI sent.
    fn from(route: TrackRoute) -> RouteRequest {
        let segments = route
            .pieces
            .into_iter()
            .map(|piece| RouteSegment {
                start: point(piece.start),
                end: point(piece.end),
                layer: piece.layer,
            })
            .collect();
        RouteRequest {
            net: route.net,
            width: Nm(route.width_nm),
            via_diameter: Nm(route.via_diameter_nm),
            via_drill: Nm(route.via_drill_nm),
            segments,
            vias: route.vias.into_iter().map(point).collect(),
        }
    }
}

/// A point the UI sent.
fn point(Xy(x, y): Xy) -> Point {
    Point::new(Nm(x), Nm(y))
}

/// Every track on the board, in file order.
pub(crate) fn board_tracks(board: &Board) -> Vec<BoardTrack> {
    board.tracks().iter().map(BoardTrack::from).collect()
}

/// Every via on the board, in file order.
pub(crate) fn board_vias(board: &Board) -> Vec<BoardVia> {
    board.vias().iter().map(BoardVia::from).collect()
}

/// Every zone on the board, in file order.
pub(crate) fn board_zones(board: &Board) -> Vec<BoardZone> {
    board.zones().iter().map(BoardZone::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_serialize_and_deserialize_in_nanometers() {
        let board = Board::parse(
            "(kicad_pcb (version 20260206) \
             (segment (start 0 0) (end 1 1) (width 0.25) (layer \"B.Cu\") (net \"A\") \
             (uuid \"00000000-0000-4000-8000-000000000001\")) \
             (via (at 1 1) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"A\") \
             (uuid \"00000000-0000-4000-8000-000000000002\")))",
        )
        .unwrap();
        let tracks = serde_json::to_value(board_tracks(&board)).unwrap();
        let end = serde_json::json!([1_000_000, 1_000_000]);
        assert_eq!(tracks[0]["end"], end);
        assert_eq!(tracks[0]["widthNm"], 250_000);
        let vias = serde_json::to_value(board_vias(&board)).unwrap();
        assert_eq!(vias[0]["diameterNm"], 600_000);
        assert_eq!(vias[0]["layers"], serde_json::json!(["F.Cu", "B.Cu"]));

        let payload = serde_json::json!({
            "net": "A",
            "widthNm": 200_000,
            "viaDiameterNm": 600_000,
            "viaDrillNm": 300_000,
            "pieces": [{"start": [0, 0], "end": [0, 1_000_000], "layer": "F.Cu"}],
            "vias": [[0, 1_000_000]]
        });
        let route: TrackRoute = serde_json::from_value(payload).unwrap();
        let request = RouteRequest::from(route);
        assert_eq!(request.segments[0].end, Point::new(Nm(0), Nm(1_000_000)));
        assert_eq!(request.vias.len(), 1);
        let rules = BoardDesignRules::from(DesignRules::default());
        assert_eq!(DesignRules::from(rules), DesignRules::default());
    }

    #[test]
    fn zones_serialize_their_settings_and_read_back_edits() {
        let board = Board::parse(
            "(kicad_pcb (version 20260206) \
             (zone (net \"GND\") (layer \"F.Cu\") \
             (uuid \"00000000-0000-4000-8000-000000000003\") (hatch edge 0.5) (priority 2) (connect_pads yes (clearance 0.3)) \
             (min_thickness 0.25) (fill (thermal_gap 0.5) (thermal_bridge_width 0.4)) \
             (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10)))))",
        )
        .unwrap();
        let zones = serde_json::to_value(board_zones(&board)).unwrap();
        assert_eq!(zones[0]["connection"], "solid");
        assert_eq!(zones[0]["clearanceNm"], 300_000);
        assert_eq!(zones[0]["thermalSpokeNm"], 400_000);
        assert_eq!(zones[0]["priority"], 2);

        let payload = serde_json::json!({
            "net": null,
            "name": "",
            "layer": "B.Cu",
            "priority": 0,
            "connection": "thermalThroughHoleOnly",
            "clearanceNm": 500_000,
            "minThicknessNm": 250_000,
            "thermalGapNm": 500_000,
            "thermalSpokeNm": 500_000,
            "keepout": true
        });
        let properties: ZoneProperties = serde_json::from_value(payload).unwrap();
        let settings = ZoneSettings::from(properties);
        assert_eq!(settings.name, None);
        assert_eq!(
            settings.connection,
            PadConnection::ThermalThroughHoleOnly
        );
        assert!(settings.keepout);
    }

    #[test]
    fn drc_violations_get_stable_ids_and_severities() {
        let track = Uuid::from_u128(1);
        let footprint = Uuid::from_u128(2);
        let violation = |rule, items: Vec<DrcItem>| tron_core::DrcViolation {
            rule,
            message: "Unrouted connection on net A, 1 mm long".to_owned(),
            position: Point::new(Nm(1), Nm(2)),
            layer: None,
            items,
        };
        let pad = DrcItem::Pad {
            footprint,
            number: "1".to_owned(),
        };
        let violations = drc_violations(vec![
            violation(DrcRule::Short, vec![pad, DrcItem::Track(track)]),
            violation(DrcRule::Unconnected, Vec::new()),
            violation(DrcRule::Unconnected, Vec::new()),
        ]);
        let short = &violations[0];
        assert_eq!(short.id, format!("short:pad:{footprint}:1|track:{track}"));
        assert_eq!(short.severity, ErcSeverity::Error);
        assert_eq!(short.uuids, [footprint, track]);
        assert_eq!(violations[1].severity, ErcSeverity::Warning);
        assert_ne!(violations[1].id, violations[2].id);
        let json = serde_json::to_value(short).unwrap();
        assert_eq!(json["position"], serde_json::json!([1, 2]));
        assert_eq!(json["rule"], "short");
    }
}
