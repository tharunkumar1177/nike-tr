//! Fabrication output of real boards: golden files for a small board whose every number can
//! be checked by hand, and a read-back of every Gerber layer through the independent
//! `gerber-parser` crate, which must yield the geometry the board holds.

use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, Cursor, Read};
use std::path::Path;

use gerber_types::{Command, Coordinates, DCode, FunctionCode, GCode, Operation};
use tron_core::copper::{PadKind, board_pads};
use tron_core::{
    Board, Nm, PadConnection, Point, Project, RouteRequest, RouteSegment, Session, ZoneSettings,
};
use tron_fab::gerber::{Aperture, Object, shape_objects};
use tron_fab::layers::{gerber_layer, plottable_layers};
use tron_fab::{FabError, FabFile, FabOptions, Timestamp, bundle, bundle_name, export};
use uuid::Uuid;

const DIVIDER: &str = include_str!("../../core/tests/golden/wiring/divider.kicad_sch");

/// A 30 by 20 mm two-layer board: the divider's resistors `R1` and `R2` joined by a track,
/// a through-hole test point `J1`, a ground via, a mounting hole `H1` left out of the part
/// lists, a capacitor `C1` on the back turned half a turn, and a silkscreen line.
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
        (fp_line (start -0.237 -0.5225) (end 0.237 -0.5225) (stroke (width 0.12) (type solid))
            (layer "F.SilkS"))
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

/// The start of every Gerber file of the golden board, up to its aperture list, with the
/// file function left as `FUNCTION`.
const GERBER_HEADER: &str = "%TF.GenerationSoftware,Tron,Tron,1.2.3*%
%TF.CreationDate,2026-11-29T00:00:00+00:00*%
%TF.SameCoordinates,Original*%
%TF.FileFunction,FUNCTION*%
%TF.FilePolarity,Positive*%
%FSLAX46Y46*%
G04 Gerber Fmt 4.6, Leading zero omitted, Abs format (unit mm)*
G04 Created by Tron 1.2.3*
%MOMM*%
%LPD*%
G01*
G04 APERTURE LIST*
";

/// The start of both drill files of the golden board, with the file function left as
/// `FUNCTION`.
const DRILL_HEADER: &str = "M48
; DRILL file {Tron 1.2.3} date 2026-11-29T00:00:00+00:00
; FORMAT={-:-/ absolute / metric / decimal}
; #@! TF.CreationDate,2026-11-29T00:00:00+00:00
; #@! TF.GenerationSoftware,Tron,Tron,1.2.3
; #@! TF.FileFunction,FUNCTION
FMAT,2
METRIC
";

/// The moment every test file is dated.
const CREATED: Timestamp = Timestamp {
    year: 2026,
    month: 11,
    day: 29,
    hour: 0,
    minute: 0,
    second: 0,
};

/// Export options for `layers` and every other file, written as Tron 1.2.3.
fn options(layers: &[&str]) -> FabOptions {
    FabOptions {
        layers: layers.iter().map(|layer| (*layer).to_owned()).collect(),
        drill: true,
        bom: true,
        placement: true,
        version: "1.2.3".to_owned(),
        created: CREATED,
    }
}

/// The golden board.
fn board() -> Board {
    Board::parse(BOARD).unwrap()
}

/// The package of the golden board with `layers` and every other file.
fn exported(layers: &[&str]) -> Vec<FabFile> {
    export(&board(), "bench", &options(layers)).unwrap()
}

/// The contents of the file `name` among `files`.
fn file<'a>(files: &'a [FabFile], name: &str) -> &'a str {
    match files.iter().find(|file| file.name == name) {
        Some(file) => &file.contents,
        None => {
            let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
            panic!("no file {name} among {names:?}")
        }
    }
}

/// The lines of a closed path from `D02` at its first corner around to it again with `D01`.
fn closed_path(corners: &[(i64, i64)]) -> String {
    let mut text = String::new();
    let first = corners[0];
    for (index, (x, y)) in corners.iter().chain([&first]).enumerate() {
        let operation = if index == 0 { "D02" } else { "D01" };
        text.push_str(&format!("X{x}Y{y}{operation}*\n"));
    }
    text
}

/// The lines of a 0603 resistor pad centered at `(x, y)` Gerber nanometers: its core
/// rectangle as a region, then its rounding as a stroke, with the stroke's aperture `D12`
/// selected first when `select` is set.
fn resistor_pad(x: i64, y: i64, select: bool) -> String {
    let (hw, hh) = (200_000, 275_000);
    let corners = [
        (x - hw, y + hh),
        (x + hw, y + hh),
        (x + hw, y - hh),
        (x - hw, y - hh),
    ];
    let mut text = String::from("%TA.AperFunction,SMDPad,CuDef*%\nG36*\n");
    text.push_str(&closed_path(&corners));
    text.push_str("G37*\n%TD*%\n");
    if select {
        text.push_str("D12*\n");
    }
    text.push_str(&closed_path(&corners));
    text
}

#[test]
fn front_copper_matches_the_golden_file() {
    let files = exported(&["F.Cu"]);
    let apertures = "%TA.AperFunction,Conductor*%
%ADD10C,0.250000*%
%TD*%
%TA.AperFunction,ViaPad*%
%ADD11C,0.600000*%
%TD*%
%TA.AperFunction,SMDPad,CuDef*%
%ADD12C,0.400000*%
%TD*%
%TA.AperFunction,ComponentPad*%
%ADD13C,1.600000*%
%TD*%
G04 APERTURE END LIST*
D10*
X10825000Y-10000000D02*
X19175000Y-10000000D01*
D11*
X15000000Y-15000000D03*
";
    let mut expected = GERBER_HEADER.replace("FUNCTION", "Copper,L1,Top");
    expected.push_str(apertures);
    expected.push_str(&resistor_pad(9_175_000, -10_000_000, true));
    expected.push_str(&resistor_pad(10_825_000, -10_000_000, false));
    expected.push_str(&resistor_pad(19_175_000, -10_000_000, false));
    expected.push_str(&resistor_pad(20_825_000, -10_000_000, false));
    expected.push_str("D13*\nX25000000Y-15000000D03*\nM02*\n");
    assert_eq!(file(&files, "bench-F_Cu.gtl"), expected);
}

#[test]
fn the_board_profile_matches_the_golden_file() {
    let files = exported(&["Edge.Cuts"]);
    let body = "%TA.AperFunction,Profile*%
%ADD10C,0.050000*%
%TD*%
G04 APERTURE END LIST*
D10*
X0Y0D02*
X30000000Y0D01*
X30000000Y-20000000D01*
X0Y-20000000D01*
X0Y0D01*
M02*
";
    let mut expected = GERBER_HEADER.replace("FUNCTION", "Profile,NP");
    expected.push_str(body);
    assert_eq!(file(&files, "bench-Edge_Cuts.gm1"), expected);
}

#[test]
fn drill_files_match_the_golden_files() {
    let files = exported(&[]);
    let mut plated = DRILL_HEADER.replace("FUNCTION", "Plated,1,2,PTH");
    plated.push_str("T1C0.3\nT2C0.8\n%\nG90\nG05\nT1\nX15.0Y-15.0\nT2\nX25.0Y-15.0\nM30\n");
    assert_eq!(file(&files, "bench-PTH.drl"), plated);
    let mut non_plated = DRILL_HEADER.replace("FUNCTION", "NonPlated,1,2,NPTH");
    non_plated.push_str("T1C3.2\n%\nG90\nG05\nT1\nX5.0Y-5.0\nM30\n");
    assert_eq!(file(&files, "bench-NPTH.drl"), non_plated);
}

#[test]
fn part_lists_match_the_golden_files() {
    let files = exported(&[]);
    let bom = r#"Reference,Value,Footprint,Quantity
"C1","100n","Capacitor_SMD:C_0603_1608Metric",1
"J1","TP","TestPoint:TestPoint_THTPad_D1.6mm_Drill0.8mm",1
"R1,R2","10k","Resistor_SMD:R_0603_1608Metric",2
"#;
    assert_eq!(file(&files, "bench-bom.csv"), bom);
    let top = r#"Ref,Val,Package,PosX,PosY,Rot,Side
"J1","TP","TestPoint_THTPad_D1.6mm_Drill0.8mm",25.000000,-15.000000,0.0,top
"R1","10k","R_0603_1608Metric",10.000000,-10.000000,0.0,top
"R2","10k","R_0603_1608Metric",20.000000,-10.000000,0.0,top
"#;
    assert_eq!(file(&files, "bench-top-pos.csv"), top);
    let bottom = r#"Ref,Val,Package,PosX,PosY,Rot,Side
"C1","100n","C_0603_1608Metric",15.000000,-5.000000,180.0,bottom
"#;
    assert_eq!(file(&files, "bench-bottom-pos.csv"), bottom);
}

#[test]
fn every_layer_is_written_once_in_stack_order() {
    let board = board();
    let layers = plottable_layers(&board);
    let names: Vec<&str> = layers.iter().map(String::as_str).collect();
    let files = export(&board, "bench", &options(&names)).unwrap();
    let written: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
    let expected = [
        "bench-F_Cu.gtl",
        "bench-B_Cu.gbl",
        "bench-F_Mask.gts",
        "bench-B_Mask.gbs",
        "bench-F_Paste.gtp",
        "bench-B_Paste.gbp",
        "bench-F_Silkscreen.gto",
        "bench-B_Silkscreen.gbo",
        "bench-Edge_Cuts.gm1",
        "bench-PTH.drl",
        "bench-NPTH.drl",
        "bench-bom.csv",
        "bench-top-pos.csv",
        "bench-bottom-pos.csv",
    ];
    assert_eq!(written, expected);
    let mask = file(&files, "bench-F_Mask.gts");
    assert!(mask.contains("%TF.FilePolarity,Negative*%"), "{mask}");
}

#[test]
fn bad_selections_are_refused() {
    let board = board();
    let unknown = export(&board, "bench", &options(&["In1.Cu"]));
    assert_eq!(unknown, Err(FabError::UnknownLayer("In1.Cu".to_owned())));
    let nothing = FabOptions {
        drill: false,
        bom: false,
        placement: false,
        ..options(&[])
    };
    let error = export(&board, "bench", &nothing);
    assert_eq!(error, Err(FabError::NothingSelected));
}

#[test]
fn the_bundle_holds_every_file() {
    let files = exported(&["F.Cu", "Edge.Cuts"]);
    let bytes = bundle(&files, CREATED).unwrap();
    assert_eq!(bundle(&files, CREATED).unwrap(), bytes);
    assert_eq!(bundle_name("bench"), "bench-fab.zip");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), files.len());
    for expected in &files {
        let mut entry = archive.by_name(&expected.name).unwrap();
        let mut contents = String::new();
        entry.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, expected.contents);
    }
}

/// Nanometers from millimeters read back as a float. Format 4.6 holds whole nanometers,
/// so rounding recovers the written integer exactly.
fn nm(mm: f64) -> Nm {
    Nm((mm * 1_000_000.0).round() as i64)
}

/// The aperture `gerber-parser` read, in nanometers.
fn read_aperture(aperture: &gerber_types::Aperture) -> Aperture {
    match aperture {
        gerber_types::Aperture::Circle(circle) => Aperture::Circle(nm(circle.diameter)),
        gerber_types::Aperture::Rectangle(rect) => Aperture::Rectangle(nm(rect.x), nm(rect.y)),
        gerber_types::Aperture::Obround(rect) => Aperture::Obround(nm(rect.x), nm(rect.y)),
        other => panic!("unexpected aperture {other:?}"),
    }
}

/// Rebuilds the objects of a Gerber file, in board coordinates, from the commands
/// `gerber-parser` read: flashes, strokes as polylines, and regions without their closing
/// point.
struct Reader {
    apertures: HashMap<i32, Aperture>,
    aperture: Option<Aperture>,
    position: Point,
    region: Option<Vec<Point>>,
    stroke: Vec<Point>,
    objects: Vec<Object>,
}

impl Reader {
    /// A reader of a file with the aperture dictionary `apertures`.
    fn new(apertures: HashMap<i32, Aperture>) -> Reader {
        Reader {
            apertures,
            aperture: None,
            position: Point::ORIGIN,
            region: None,
            stroke: Vec::new(),
            objects: Vec::new(),
        }
    }

    /// Ends the stroke being drawn, keeping it when it has a segment.
    fn finish_stroke(&mut self) {
        let path = std::mem::take(&mut self.stroke);
        if path.len() < 2 {
            return;
        }
        let Some(Aperture::Circle(diameter)) = self.aperture else {
            panic!("a stroke drawn without a round aperture");
        };
        self.objects.push(Object::Stroke { diameter, path });
    }

    /// Moves to the point `coordinates` name, keeping the current X or Y when one is left
    /// out, and returns it.
    fn move_to(&mut self, coordinates: Option<Coordinates>) -> Point {
        if let Some(coordinates) = coordinates {
            if let Some(x) = coordinates.x {
                self.position.x = nm(f64::from(x));
            }
            if let Some(y) = coordinates.y {
                self.position.y = -nm(f64::from(y));
            }
        }
        self.position
    }

    /// Applies one command. Attributes and other commands that draw nothing are skipped.
    fn apply(&mut self, command: Command) {
        match command {
            Command::FunctionCode(FunctionCode::DCode(DCode::SelectAperture(code))) => {
                self.finish_stroke();
                self.aperture = Some(self.apertures[&code]);
            }
            Command::FunctionCode(FunctionCode::GCode(GCode::RegionMode(true))) => {
                self.finish_stroke();
                self.region = Some(Vec::new());
            }
            Command::FunctionCode(FunctionCode::GCode(GCode::RegionMode(false))) => {
                let mut points = self.region.take().expect("a region end without a start");
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                self.objects.push(Object::Region { points });
            }
            Command::FunctionCode(FunctionCode::DCode(DCode::Operation(operation))) => {
                self.operate(operation);
            }
            _ => {}
        }
    }

    /// Applies one move, draw, or flash.
    fn operate(&mut self, operation: Operation) {
        match operation {
            Operation::Move(coordinates) => {
                let point = self.move_to(coordinates);
                match self.region.as_mut() {
                    Some(points) => points.push(point),
                    None => {
                        self.finish_stroke();
                        self.stroke.push(point);
                    }
                }
            }
            Operation::Interpolate(coordinates, _) => {
                let point = self.move_to(coordinates);
                match self.region.as_mut() {
                    Some(points) => points.push(point),
                    None => self.stroke.push(point),
                }
            }
            Operation::Flash(coordinates) => {
                self.finish_stroke();
                let at = self.move_to(coordinates);
                let aperture = self.aperture.expect("a flash without an aperture");
                self.objects.push(Object::Flash { aperture, at });
            }
        }
    }
}

/// The objects of the Gerber file `text` as `gerber-parser` reads it. Fails when the parser
/// reports any error.
fn read_back(text: &str) -> Vec<Object> {
    let doc = match gerber_parser::parse(BufReader::new(text.as_bytes())) {
        Ok(doc) => doc,
        Err((_, error)) => panic!("gerber-parser failed: {error:?}\n{text}"),
    };
    let mut errors = Vec::new();
    for error in doc.errors() {
        errors.push(format!("{error:?}"));
    }
    assert!(errors.is_empty(), "{errors:#?}\n{text}");
    let mut apertures = HashMap::new();
    for (code, aperture) in &doc.apertures {
        apertures.insert(*code, read_aperture(aperture));
    }
    let mut reader = Reader::new(apertures);
    for command in doc.into_commands() {
        reader.apply(command);
    }
    reader.finish_stroke();
    reader.objects
}

/// Reads every plotted layer of `board` back and compares it with the objects the writer
/// was given for it.
fn assert_layers_read_back(board: &Board) {
    let pads = board_pads(board);
    let layers = plottable_layers(board);
    let names: Vec<&str> = layers.iter().map(String::as_str).collect();
    let files = export(board, "bench", &options(&names)).unwrap();
    for layer in &layers {
        let (file_name, plot) = gerber_layer(board, "bench", &pads, layer).unwrap();
        let written: Vec<Object> = plot.items.into_iter().map(|item| item.object).collect();
        let read = read_back(file(&files, &file_name));
        assert_eq!(read, written, "{file_name} reads back differently");
    }
}

#[test]
fn every_layer_of_the_golden_board_reads_back() {
    assert_layers_read_back(&board());
}

/// Hands out predictable UUIDs.
fn counter() -> impl FnMut() -> Uuid {
    let mut next = 0xd000_0000_0000_4000_8000_0000_0000_0000u128;
    move || {
        next += 1;
        Uuid::from_u128(next)
    }
}

/// A point in millimeters.
fn mm(x: f64, y: f64) -> Point {
    Point::new(Nm::from_mm(x).unwrap(), Nm::from_mm(y).unwrap())
}

/// The golden board saved beside the divider schematic in `parent/bench` and opened.
fn session(parent: &Path) -> Session {
    let dir = parent.join("bench");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("divider.kicad_sch"), DIVIDER).unwrap();
    fs::write(dir.join("divider.kicad_pcb"), BOARD).unwrap();
    Session::new(Project::load(&dir).unwrap())
}

#[test]
fn a_routed_and_poured_board_reads_back_as_its_copper() {
    let temp = tempfile::tempdir().unwrap();
    let mut session = session(temp.path());
    let mut fresh = counter();
    let ground = ZoneSettings {
        net: Some("GND".to_owned()),
        name: None,
        layer: "B.Cu".to_owned(),
        priority: 0,
        connection: PadConnection::Thermal,
        clearance: Nm(500_000),
        min_thickness: Nm(250_000),
        thermal_gap: Nm(500_000),
        thermal_spoke: Nm(500_000),
        keepout: false,
    };
    let (left, top, right, bottom) = (1.0, 1.0, 29.0, 19.0);
    let outline = vec![
        mm(left, top),
        mm(right, top),
        mm(right, bottom),
        mm(left, bottom),
    ];
    session.add_zone(&ground, &outline, &mut fresh).unwrap();
    let request = RouteRequest {
        net: Some("GND".to_owned()),
        width: Nm(300_000),
        via_diameter: Nm(600_000),
        via_drill: Nm(300_000),
        segments: vec![RouteSegment {
            start: mm(20.825, 10.0),
            end: mm(20.825, 13.0),
            layer: "F.Cu".to_owned(),
        }],
        vias: Vec::new(),
    };
    session.route_track(&request, &mut fresh).unwrap();
    assert!(session.fill_zones().any());
    let board = session.project().board();
    let zone = board.zones().remove(0);
    assert!(!zone.fills.is_empty());

    assert_layers_read_back(board);
    let pads = board_pads(board);
    let mut expected = Vec::new();
    for fill in &zone.fills {
        expected.push(Object::Region {
            points: fill.points.clone(),
        });
    }
    for via in board.vias() {
        expected.push(Object::Flash {
            aperture: Aperture::Circle(via.size),
            at: via.position,
        });
    }
    for pad in pads.iter().filter(|pad| pad.layers.contains("B.Cu")) {
        if matches!(pad.kind, PadKind::NonPlated) && pad.drill == Some(pad.size) {
            continue;
        }
        expected.extend(shape_objects(&pad.shape));
    }
    let (_, back) = gerber_layer(board, "bench", &pads, "B.Cu").unwrap();
    let written: Vec<Object> = back.items.into_iter().map(|item| item.object).collect();
    assert_eq!(written, expected);
}
