//! Autorouting of a real board: its Specctra design, a session read back into the board,
//! and a run of real freerouting. CI downloads the pinned command-line build and sets
//! `TRON_FREEROUTING` to it.

use std::fs;
use std::path::{Path, PathBuf};

use tron_autoroute::{Phase, Settings, export, parse, phase_of, routing, run};
use tron_core::{DrcRule, DrcViolation, Project, Session, Track};
use uuid::Uuid;

const DIVIDER: &str = include_str!("../../core/tests/golden/wiring/divider.kicad_sch");

/// A 30 by 20 mm two-layer board: the divider's resistors `R1` and `R2` joined by a
/// track, a through-hole test point `J1`, a ground via, a mounting hole `H1`, and a
/// capacitor `C1` on the back turned half a turn. `C1` and the ground pads are unrouted.
const BOARD: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
    (general (thickness 1.6))
    (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user)
        (13 "F.Paste" user) (15 "B.Paste" user) (5 "F.SilkS" user "F.Silkscreen")
        (7 "B.SilkS" user "B.Silkscreen") (25 "Edge.Cuts" user))
    (footprint "Resistor_SMD:R_0603_1608Metric" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000001") (at 10 10)
        (property "Reference" "R1" (at 0 -1.43 0) (layer "F.SilkS"))
        (property "Value" "10k" (at 0 1.43 0) (layer "F.Fab"))
        (attr smd)
        (pad "1" smd roundrect (at -0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "VIN"))
        (pad "2" smd roundrect (at 0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "OUT")))
    (footprint "Resistor_SMD:R_0603_1608Metric" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000002") (at 20 10)
        (property "Reference" "R2" (at 0 -1.43 0) (layer "F.SilkS"))
        (property "Value" "10k" (at 0 1.43 0) (layer "F.Fab"))
        (attr smd)
        (pad "1" smd roundrect (at -0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "OUT"))
        (pad "2" smd roundrect (at 0.825 0) (size 0.8 0.95) (layers "F.Cu" "F.Mask" "F.Paste")
            (roundrect_rratio 0.25) (net "GND")))
    (footprint "TestPoint:TestPoint_THTPad_D1.6mm_Drill0.8mm" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000003") (at 25 15)
        (property "Reference" "J1" (at 0 -1.5 0) (layer "F.SilkS"))
        (property "Value" "TP" (at 0 1.5 0) (layer "F.Fab"))
        (pad "1" thru_hole circle (at 0 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask")
            (net "GND")))
    (footprint "MountingHole:MountingHole_3.2mm_M3" (layer "F.Cu")
        (uuid "a0000000-0000-4000-8000-000000000004") (at 5 5)
        (property "Reference" "H1" (at 0 -4 0) (layer "F.SilkS"))
        (property "Value" "MountingHole" (at 0 4 0) (layer "F.Fab"))
        (attr exclude_from_pos_files exclude_from_bom)
        (pad "" np_thru_hole circle (at 0 0) (size 3.2 3.2) (drill 3.2) (layers "*.Cu" "*.Mask")))
    (footprint "Capacitor_SMD:C_0603_1608Metric" (layer "B.Cu")
        (uuid "a0000000-0000-4000-8000-000000000005") (at 15 5 180)
        (property "Reference" "C1" (at 0 1.43 180) (layer "B.SilkS"))
        (property "Value" "100n" (at 0 -1.43 180) (layer "B.Fab"))
        (attr smd)
        (pad "1" smd roundrect (at -0.775 0 180) (size 0.9 0.95) (layers "B.Cu" "B.Mask" "B.Paste")
            (roundrect_rratio 0.25) (net "OUT"))
        (pad "2" smd roundrect (at 0.775 0 180) (size 0.9 0.95) (layers "B.Cu" "B.Mask" "B.Paste")
            (roundrect_rratio 0.25) (net "GND")))
    (gr_rect (start 0 0) (end 30 20) (stroke (width 0.05) (type default)) (fill none)
        (layer "Edge.Cuts") (uuid "b0000000-0000-4000-8000-000000000001"))
    (segment (start 10.825 10) (end 19.175 10) (width 0.25) (layer "F.Cu") (net "OUT")
        (uuid "c0000000-0000-4000-8000-000000000001"))
    (via (at 15 15) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "GND")
        (uuid "c0000000-0000-4000-8000-000000000002")))"#;

/// The track and via already on the board.
const PRE_ROUTES: [u128; 2] = [
    0xc000_0000_0000_4000_8000_0000_0000_0001,
    0xc000_0000_0000_4000_8000_0000_0000_0002,
];

/// A session in freerouting's form that returns the board's track and via and joins
/// `R2` pad 2 to `J1` with a 45° track, leaving `C1` and the ground via unrouted.
const PARTIAL_SESSION: &str = r#"(session "board.ses"
  (base_design "board.dsn")
  (placement
    (resolution um 10)
    (component Image3
      (place R2 0 0 front 0)))
  (was_is)
  (routes
    (resolution um 10)
    (parser
      (string_quote ")
      (space_in_quoted_tokens on)
      (host_cad "Tron")
      (host_version "0.1.0"))
    (library_out
      (padstack "Via[0-1]_600:300_um"
        (shape (circle F.Cu 6000 0 0))
        (shape (circle B.Cu 6000 0 0))
        (attach off)))
    (network_out
      (net OUT
        (wire
          (path F.Cu 2500
            108250 -100000
            191750 -100000)
          (type protect)))
      (net GND
        (wire
          (path F.Cu 2500
            208250.000000000000000000000000 -100000
            250000 -141750
            250000 -150000))
        (via "Via[0-1]_600:300_um" 150000 -150000
          (type protect))))))
"#;

/// The board saved beside the divider schematic in `parent/bench` and opened.
fn session(parent: &Path) -> Session {
    let dir = parent.join("bench");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("divider.kicad_sch"), DIVIDER).unwrap();
    fs::write(dir.join("divider.kicad_pcb"), BOARD).unwrap();
    Session::new(Project::load(&dir).unwrap())
}

/// The UUIDs of the board's tracks and vias.
fn route_uuids(session: &Session) -> Vec<Uuid> {
    let board = session.project().board();
    let mut uuids: Vec<Uuid> = board.tracks().iter().map(|track| track.uuid).collect();
    uuids.extend(board.vias().iter().map(|via| via.uuid));
    uuids
}

#[test]
fn the_design_holds_the_board_its_pre_routes_and_its_rules() {
    let temp = tempfile::tempdir().unwrap();
    let session = session(temp.path());
    let rules = session.design_rules();
    let export = export(session.project().board(), &rules).unwrap();
    for expected in [
        "(pcb \"tron\"",
        "(resolution um 10)",
        "(layer F.Cu (type signal) (property (index 0)))",
        "(layer B.Cu (type signal) (property (index 1)))",
        "(boundary",
        "(place R1 0 0 front 0)",
        " R2-2",
        " C1-1",
        "(wire (path F.Cu 250 10825 -10000 19175 -10000) (net \"OUT\") (type protect))",
        "(via \"Via[0-1]_600:300_um\" 15000 -15000 (net \"GND\") (type protect))",
        "(via_at_smd off)",
    ] {
        let text = &export.text;
        assert!(text.contains(expected), "{expected} in\n{text}");
    }
    assert_eq!(export.protected, PRE_ROUTES.map(Uuid::from_u128));
    assert_eq!(export.nets.get("OUT").map(String::as_str), Some("OUT"));
    assert_eq!(export.copper, ["F.Cu", "B.Cu"]);
}

#[test]
fn a_partial_session_adds_its_routes_and_leaves_the_rest_unrouted() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path());
    let rules = session.design_rules();
    let board = session.project().board();
    let export = export(board, &rules).unwrap();
    let partial = parse(PARTIAL_SESSION).unwrap();
    let routes = routing(board, &export, &partial, &mut Uuid::new_v4).unwrap();
    assert_eq!(routes.tracks.len(), 2);
    assert!(routes.vias.is_empty());
    let ground = |track: &Track| track.net.as_deref() == Some("GND") && track.layer == "F.Cu";
    assert!(routes.tracks.iter().all(ground));

    let before = route_uuids(&session);
    session.apply_routing(&routes.tracks, &routes.vias).unwrap();
    let after = route_uuids(&session);
    assert_eq!(after.len(), before.len() + 2);
    assert!(before.iter().all(|uuid| after.contains(uuid)));
    let violations = session.drc();
    assert!(!violations.is_empty());
    let unconnected = |violation: &DrcViolation| violation.rule == DrcRule::Unconnected;
    assert!(violations.iter().all(unconnected), "{violations:#?}");
}

#[test]
fn applied_routes_are_one_undo_step() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path());
    let rules = session.design_rules();
    let board = session.project().board();
    let export = export(board, &rules).unwrap();
    let partial = parse(PARTIAL_SESSION).unwrap();
    let routes = routing(board, &export, &partial, &mut Uuid::new_v4).unwrap();
    let before = route_uuids(&session);
    session.apply_routing(&routes.tracks, &routes.vias).unwrap();
    let after = route_uuids(&session);
    assert_eq!(session.undo_label(), Some("Apply Autorouting"));
    session.undo().unwrap();
    assert_eq!(route_uuids(&session), before);
    session.redo().unwrap();
    assert_eq!(route_uuids(&session), after);
}

#[test]
fn a_session_that_drops_a_pre_route_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let session = session(temp.path());
    let rules = session.design_rules();
    let board = session.project().board();
    let export = export(board, &rules).unwrap();
    let without_track = PARTIAL_SESSION.replace("191750 -100000", "108250 -100000");
    let without_via = PARTIAL_SESSION.replace("150000 -150000", "160000 -150000");
    for text in [without_track, without_via] {
        let dropped = parse(&text).map_err(|error| error.to_string());
        let dropped = dropped.and_then(|dropped| {
            routing(board, &export, &dropped, &mut Uuid::new_v4).map(|_| ())
        });
        assert!(dropped.is_err(), "{text}");
    }
}

#[test]
fn freerouting_routes_the_reference_board_cleanly() {
    let exe = std::env::var_os("TRON_FREEROUTING")
        .map(PathBuf::from)
        .expect("TRON_FREEROUTING must name the freerouting command-line build");
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path());
    let rules = session.design_rules();
    let export = export(session.project().board(), &rules).unwrap();
    let settings = Settings {
        max_passes: 20,
        max_threads: 2,
        timeout_minutes: 5,
    };
    let mut lines = Vec::new();
    let mut on_line = |line: &str| lines.push(line.to_owned());
    let work = temp.path().join("work");
    let outcome = run(
        &exe,
        &work,
        &export.text,
        &settings,
        &rules,
        &|| false,
        &mut on_line,
    );
    let outcome = outcome.unwrap_or_else(|error| panic!("{error}: {error:?}"));
    let log = lines.join("\n");
    assert!(!outcome.timed_out, "{log}");
    let phases: Vec<Option<Phase>> = lines.iter().map(|line| phase_of(line)).collect();
    assert!(phases.contains(&Some(Phase::Routing)), "{log}");

    let board = session.project().board();
    let routes = routing(board, &export, &outcome.session, &mut Uuid::new_v4);
    let routes = routes.unwrap_or_else(|error| panic!("{error}\n{log}"));
    assert!(!routes.tracks.is_empty(), "{log}");
    session.apply_routing(&routes.tracks, &routes.vias).unwrap();
    let violations = session.drc();
    assert!(violations.is_empty(), "{violations:#?}\n{log}");
    let uuids = route_uuids(&session);
    for uuid in PRE_ROUTES {
        assert!(uuids.contains(&Uuid::from_u128(uuid)));
    }
}
