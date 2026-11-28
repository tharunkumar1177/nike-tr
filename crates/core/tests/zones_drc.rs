//! Zones and design rule checks through the session: pouring zones around copper of other
//! nets with thermal reliefs, priorities, and keepouts, editing and deleting zones with
//! undo, saving fills that read back, and the DRC that checks the result.

use std::fs;
use std::path::Path;

use tron_core::geometry::point_in_polygon;
use tron_core::{
    CoreError, DrcItem, DrcRule, DrcViolation, Nm, PadConnection, Point, Project, RouteRequest,
    RouteSegment, Session, Zone, ZoneSettings,
};
use uuid::Uuid;

const GOLDEN: &str = include_str!("golden/wiring/divider.kicad_sch");

/// A 30 by 20 mm two-layer board with the divider's two 0603 resistors 10 mm apart: `R1`
/// from `VIN` to `OUT` and `R2` from `OUT` to `GND`. The closing parenthesis is left off so
/// tests can add items.
const BOARD_HEAD: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
    (general (thickness 1.6))
    (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
    (footprint "Resistor_SMD:R_0603_1608Metric" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000001") (at 10 10)
        (property "Reference" "R1" (at 0 -1.43 0) (layer "F.SilkS"))
        (pad "1" smd roundrect (at -0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "VIN"))
        (pad "2" smd roundrect (at 0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "OUT")))
    (footprint "Resistor_SMD:R_0603_1608Metric" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000002") (at 20 10)
        (property "Reference" "R2" (at 0 -1.43 0) (layer "F.SilkS"))
        (pad "1" smd roundrect (at -0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "OUT"))
        (pad "2" smd roundrect (at 0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "GND")))
    (gr_rect (start 0 0) (end 30 20) (stroke (width 0.05) (type default)) (fill none)
        (layer "Edge.Cuts") (uuid "b0000000-0000-4000-8000-000000000001"))"#;

/// Copper that breaks one rule each: a test point with a thin annular ring, a narrow `OUT`
/// track, an `OUT` track too close to `R1`'s `VIN` pad, a `GND` track onto that pad, a
/// `GND` track near the left edge, and a small `GND` via with a small drill.
const BROKEN: &str = r#"
    (footprint "TestPoint:TestPoint_THTPad_D0.8mm_Drill0.7mm" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000003") (at 25 15)
        (property "Reference" "J1" (at 0 -1.5 0) (layer "F.SilkS"))
        (pad "1" thru_hole circle (at 0 0) (size 0.8 0.8) (drill 0.7) (layers "*.Cu" "*.Mask")))
    (segment (start 10.825 10) (end 19.175 10) (width 0.1) (layer "F.Cu") (net "OUT")
        (uuid "c0000000-0000-4000-8000-000000000001"))
    (segment (start 8.5 9.3) (end 9.5 9.3) (width 0.2) (layer "F.Cu") (net "OUT")
        (uuid "c0000000-0000-4000-8000-000000000002"))
    (segment (start 9.175 12) (end 9.175 10) (width 0.2) (layer "F.Cu") (net "GND")
        (uuid "c0000000-0000-4000-8000-000000000003"))
    (segment (start 0.2 18) (end 5 18) (width 0.2) (layer "B.Cu") (net "GND")
        (uuid "c0000000-0000-4000-8000-000000000004"))
    (via (at 5 15) (size 0.4) (drill 0.1) (layers "F.Cu" "B.Cu") (net "GND")
        (uuid "c0000000-0000-4000-8000-000000000005"))"#;

/// Hands out predictable UUIDs.
fn counter() -> impl FnMut() -> Uuid {
    let mut next = 0xd000_0000_0000_4000_8000_0000_0000_0000u128;
    move || {
        next += 1;
        Uuid::from_u128(next)
    }
}

/// Opens the golden divider in `parent/bench` with the board and `extra` items.
fn session(parent: &Path, extra: &str) -> Session {
    let dir = parent.join("bench");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("divider.kicad_sch"), GOLDEN).unwrap();
    let board = format!("{BOARD_HEAD}{extra}\n)");
    fs::write(dir.join("divider.kicad_pcb"), board).unwrap();
    Session::new(Project::load(&dir).unwrap())
}

/// A point in millimeters.
fn mm(x: f64, y: f64) -> Point {
    Point::new(Nm::from_mm(x).unwrap(), Nm::from_mm(y).unwrap())
}

/// The corners of the rectangle from `(x0, y0)` to `(x1, y1)` in millimeters.
fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![mm(x0, y0), mm(x1, y0), mm(x1, y1), mm(x0, y1)]
}

/// A copper zone of `net` on `F.Cu` with thermal reliefs and KiCad's default sizes.
fn zone(net: &str, priority: u32) -> ZoneSettings {
    ZoneSettings {
        net: Some(net.to_owned()),
        name: None,
        layer: "F.Cu".to_owned(),
        priority,
        connection: PadConnection::Thermal,
        clearance: Nm(500_000),
        min_thickness: Nm(250_000),
        thermal_gap: Nm(500_000),
        thermal_spoke: Nm(500_000),
        keepout: false,
    }
}

/// A keepout area on `F.Cu`.
fn keepout() -> ZoneSettings {
    ZoneSettings {
        net: None,
        keepout: true,
        ..zone("GND", 0)
    }
}

/// Whether a fill of `zone` covers `point`.
fn covered(zone: &Zone, point: Point) -> bool {
    zone.fills
        .iter()
        .any(|fill| point_in_polygon(point, &fill.points))
}

/// The rules `violations` break, in order.
fn rules(violations: &[DrcViolation]) -> Vec<DrcRule> {
    violations.iter().map(|violation| violation.rule).collect()
}

/// The messages of the violations of `rule`.
fn messages(violations: &[DrcViolation], rule: DrcRule) -> Vec<&str> {
    violations
        .iter()
        .filter(|violation| violation.rule == rule)
        .map(|violation| violation.message.as_str())
        .collect()
}

/// The message of an `InvalidEdit` error.
fn invalid_edit<T: std::fmt::Debug>(result: Result<T, CoreError>) -> String {
    match result {
        Err(CoreError::InvalidEdit(message)) => message,
        other => panic!("expected an invalid edit, got {other:?}"),
    }
}

#[test]
fn a_ground_zone_pours_with_thermal_reliefs_and_saves() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path(), "");
    let mut fresh = counter();
    let ground = zone("GND", 0);
    let outline = rect(1.0, 1.0, 29.0, 19.0);
    session.add_zone(&ground, &outline, &mut fresh).unwrap();
    assert_eq!(session.undo_label(), Some("Add Zone"));
    let zones = session.project().board().zones();
    assert_eq!(zones.len(), 1);
    assert_eq!(zones[0].outline, outline);
    assert_eq!(zones[0].net.as_deref(), Some("GND"));
    assert!(zones[0].fills.is_empty());

    assert!(session.fill_zones().any());
    assert_eq!(session.undo_label(), Some("Fill All Zones"));
    assert!(!session.fill_zones().any());
    let filled = session.project().board().zones().remove(0);
    assert!(!filled.fills.is_empty());
    assert!(filled.fills.iter().all(|fill| fill.layer == "F.Cu"));
    assert!(covered(&filled, mm(25.0, 5.0)));
    assert!(covered(&filled, mm(21.475, 10.0)));
    assert!(!covered(&filled, mm(21.475, 10.4)));
    assert!(!covered(&filled, mm(9.175, 10.0)));
    assert!(!covered(&filled, mm(10.825, 10.0)));
    let violations = session.drc();
    let broken = rules(&violations);
    assert_eq!(broken, [DrcRule::Unconnected], "{violations:#?}");

    session.save().unwrap();
    let reopened = Project::load(&temp.path().join("bench")).unwrap();
    assert_eq!(reopened.board().zones(), [filled.clone()]);
    let path = temp.path().join("bench/divider.kicad_pcb");
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains("(filled_polygon"), "{text}");

    assert!(session.unfill_zones().any());
    assert_eq!(session.undo_label(), Some("Unfill All Zones"));
    assert!(session.project().board().zones()[0].fills.is_empty());
    assert!(!session.unfill_zones().any());
    session.undo().unwrap();
    assert_eq!(session.project().board().zones(), [filled]);
}

#[test]
fn a_higher_priority_zone_fills_first_and_zones_edit_and_delete() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path(), "");
    let mut fresh = counter();
    let ground = zone("GND", 0);
    let supply = zone("VIN", 1);
    let whole = rect(1.0, 1.0, 29.0, 19.0);
    let left = rect(1.0, 1.0, 14.0, 19.0);
    session.add_zone(&ground, &whole, &mut fresh).unwrap();
    session.add_zone(&supply, &left, &mut fresh).unwrap();
    assert!(session.fill_zones().any());
    let zones = session.project().board().zones();
    assert!(covered(&zones[1], mm(5.0, 5.0)));
    assert!(!covered(&zones[0], mm(5.0, 5.0)));
    assert!(covered(&zones[0], mm(25.0, 5.0)));
    let violations = session.drc();
    let broken = rules(&violations);
    assert_eq!(broken, [DrcRule::Unconnected], "{violations:#?}");

    let wider = ZoneSettings {
        clearance: Nm(1_000_000),
        ..ground.clone()
    };
    let uuid = zones[0].uuid;
    assert!(session.edit_zone(uuid, &wider).unwrap().any());
    assert_eq!(session.undo_label(), Some("Edit Zone"));
    let edited = session.project().board().zones().remove(0);
    assert_eq!(edited.clearance, Nm(1_000_000));
    assert!(edited.fills.is_empty());
    assert!(!session.edit_zone(uuid, &wider).unwrap().any());

    session.delete_routes(&[uuid]).unwrap();
    assert_eq!(session.undo_label(), Some("Delete Zone"));
    assert_eq!(session.project().board().zones().len(), 1);
    session.undo().unwrap();
    assert_eq!(session.project().board().zones().len(), 2);
}

#[test]
fn zones_that_break_the_rules_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path(), "");
    let outline = rect(1.0, 1.0, 29.0, 19.0);
    let two = outline[..2].to_vec();
    let crossed = vec![mm(1.0, 1.0), mm(5.0, 5.0), mm(5.0, 1.0), mm(1.0, 5.0)];
    let mut inner = zone("GND", 0);
    inner.layer = "In1.Cu".to_owned();
    let mut thin = zone("GND", 0);
    thin.thermal_spoke = Nm::ZERO;
    let cases = [
        (zone("NOPE", 0), outline.clone(), "no net named NOPE"),
        (zone("GND", 1_001), outline.clone(), "at most 1000"),
        (inner, outline.clone(), "no In1.Cu layer"),
        (thin, outline.clone(), "thermal spoke width"),
        (zone("GND", 0), two, "at least three corners"),
        (zone("GND", 0), crossed, "must not cross itself"),
    ];
    for (settings, corners, expected) in cases {
        let message = invalid_edit(session.add_zone(&settings, &corners, &mut counter()));
        assert!(message.contains(expected), "{message}");
    }
    let missing = Uuid::from_u128(7);
    let message = invalid_edit(session.edit_zone(missing, &zone("GND", 0)));
    assert!(message.contains("no longer on the board"), "{message}");
    assert!(!session.can_undo());
}

#[test]
fn keepouts_clear_the_fill_and_flag_tracks_inside() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path(), "");
    let mut fresh = counter();
    let ground = zone("GND", 0);
    let area = keepout();
    let whole = rect(1.0, 1.0, 29.0, 19.0);
    let blocked = rect(14.0, 9.0, 16.0, 11.0);
    session.add_zone(&ground, &whole, &mut fresh).unwrap();
    session.add_zone(&area, &blocked, &mut fresh).unwrap();
    let sizes = session.design_rules();
    let request = RouteRequest {
        net: Some("OUT".to_owned()),
        width: sizes.track_width,
        via_diameter: sizes.via_diameter,
        via_drill: sizes.via_drill,
        segments: vec![RouteSegment {
            start: mm(10.825, 10.0),
            end: mm(19.175, 10.0),
            layer: "F.Cu".to_owned(),
        }],
        vias: Vec::new(),
    };
    session.route_track(&request, &mut fresh).unwrap();
    assert!(session.fill_zones().any());
    let zones = session.project().board().zones();
    assert!(zones[1].fills.is_empty());
    assert!(!covered(&zones[0], mm(14.5, 9.2)));
    assert!(covered(&zones[0], mm(14.5, 8.5)));

    let violations = session.drc();
    let broken = rules(&violations);
    assert_eq!(broken, [DrcRule::Keepout], "{violations:#?}");
    let track = session.project().board().tracks()[0].uuid;
    let expected = "Track on F.Cu (OUT) is inside a keepout area";
    assert_eq!(violations[0].message, expected);
    assert_eq!(violations[0].layer.as_deref(), Some("F.Cu"));
    let items = [DrcItem::Track(track), DrcItem::Zone(zones[1].uuid)];
    assert_eq!(violations[0].items, items);
}

#[test]
fn drc_reports_each_broken_rule() {
    let temp = tempfile::tempdir().unwrap();
    let session = session(temp.path(), BROKEN);
    let violations = session.drc();
    let cases = [
        (
            DrcRule::Short,
            "Short between Pad R1-1 (VIN) and Track on F.Cu (GND)",
        ),
        (
            DrcRule::Clearance,
            "Clearance 0.125 mm between Pad R1-1 (VIN) and Track on F.Cu (OUT); needs 0.2 mm",
        ),
        (
            DrcRule::EdgeClearance,
            "Track on B.Cu (GND) is 0.1 mm from the board edge; needs 0.5 mm",
        ),
        (
            DrcRule::TrackWidth,
            "Track on F.Cu (OUT) width is 0.1 mm; needs 0.2 mm",
        ),
        (
            DrcRule::ViaDiameter,
            "Via (GND) diameter is 0.4 mm; needs 0.5 mm",
        ),
        (
            DrcRule::HoleSize,
            "Via (GND) hole is 0.1 mm; needs 0.3 mm",
        ),
        (
            DrcRule::AnnularRing,
            "Pad J1-1 (no net) annular ring is 0.05 mm; needs 0.1 mm",
        ),
    ];
    for (rule, expected) in cases {
        assert_eq!(messages(&violations, rule), [expected], "{violations:#?}");
    }
    assert!(messages(&violations, DrcRule::Keepout).is_empty());

    let short = violations
        .iter()
        .find(|violation| violation.rule == DrcRule::Short)
        .unwrap();
    let resistor = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001);
    let track = Uuid::from_u128(0xc000_0000_0000_4000_8000_0000_0000_0003);
    let pad = DrcItem::Pad {
        footprint: resistor,
        number: "1".to_owned(),
    };
    assert_eq!(short.items, [pad, DrcItem::Track(track)]);
    assert_eq!(short.layer.as_deref(), Some("F.Cu"));
}
