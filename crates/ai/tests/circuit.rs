//! Compiling generated circuits into schematic items, merging them as one undo step, and
//! checking that the merged schematic passes the electrical rules and builds a SPICE deck.

mod common;

use common::{DIVIDER, blank_session, library, uuids};
use tron_ai::circuit::{CompileError, compile};
use tron_ai::dsl::parse;
use tron_ai::{Circuit, MERGE_LABEL, apply};
use tron_core::{Nm, Point, Session, Severity};
use tron_sim::{Analysis, deck};

/// A point from nanometers.
fn nm(x: i64, y: i64) -> Point {
    Point::new(Nm(x), Nm(y))
}

/// `text` compiled against the schematic of `session`.
fn compiled(text: &str, session: &Session) -> Circuit {
    let program = parse(text).unwrap();
    let schematic = session.project().schematic();
    match compile(&program, schematic, &mut library()) {
        Ok(circuit) => circuit,
        Err(error) => panic!("{error:?}"),
    }
}

/// The problems compiling `text` on a blank sheet reports.
fn rejected(text: &str) -> Vec<String> {
    let program = parse(text).unwrap();
    let session = blank_session();
    let schematic = session.project().schematic();
    match compile(&program, schematic, &mut library()) {
        Err(CompileError::Rejected(problems)) => problems,
        other => panic!("expected problems, got {other:?}"),
    }
}

/// The errors the electrical rules check reports on `session`, with the items they name.
fn erc_errors(session: &Session) -> Vec<String> {
    let violations = session.erc().unwrap();
    let errors = violations
        .into_iter()
        .filter(|violation| violation.severity == Severity::Error);
    errors
        .map(|violation| format!("{} {:?}", violation.message, violation.items))
        .collect()
}

/// The value of field `name` in a planned symbol's fields.
fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let found = fields.iter().find(|(key, _)| key == name);
    found.map(|(_, value)| value.as_str())
}

#[test]
fn a_divider_compiles_to_symbols_wires_labels_and_power() {
    let circuit = compiled(DIVIDER, &blank_session());
    let lib_ids: Vec<&str> = circuit
        .symbols
        .iter()
        .map(|symbol| symbol.lib_id.as_str())
        .collect();
    let expected = [
        "Simulation_SPICE:VDC",
        "Device:R",
        "Device:R",
        "power:GND",
        "power:PWR_FLAG",
    ];
    assert_eq!(lib_ids, expected);

    let source = &circuit.symbols[0];
    assert_eq!(source.position, nm(35_560_000, 40_640_000));
    assert_eq!(field(&source.fields, "Reference"), Some("V1"));
    assert_eq!(field(&source.fields, "Value"), Some("DC 5"));
    assert_eq!(field(&source.fields, "Sim.Device"), Some("V"));
    assert_eq!(field(&source.fields, "Sim.Type"), Some("DC"));
    assert_eq!(field(&source.fields, "Sim.Pins"), Some("1=+ 2=-"));
    assert_eq!(field(&source.fields, "Sim.Params"), Some("dc=5"));
    let resistor = &circuit.symbols[1].fields;
    assert_eq!(field(resistor, "Value"), Some("10k"));
    assert_eq!(field(resistor, "Sim.Device"), None);
    let ground = &circuit.symbols[3].fields;
    assert_eq!(field(ground, "Reference"), Some("#PWR1"));
    let flag = &circuit.symbols[4].fields;
    assert_eq!(field(flag, "Reference"), Some("#FLG1"));

    // Pin 1 of V1 is on top, so its wire leaves upward to a label reading up.
    let top = nm(35_560_000, 35_560_000);
    let stub = nm(35_560_000, 33_020_000);
    assert_eq!(circuit.wires[0], [top, stub]);
    assert_eq!(circuit.labels[0].text, "VIN");
    assert_eq!(circuit.labels[0].position, stub);
    assert_eq!(circuit.labels[0].rotation_steps, 1);
    assert_eq!(circuit.labels[1].rotation_steps, 3);

    // A wire and label on each of the six pins, and two wires and a label for GND.
    assert_eq!(circuit.labels.len(), 7);
    assert_eq!(circuit.wires.len(), 8);
    assert!(circuit.no_connects.is_empty());
    let nets: Vec<(&str, &str)> = circuit
        .nets
        .iter()
        .map(|(written, netlist)| (written.as_str(), netlist.as_str()))
        .collect();
    let expected = [("VIN", "/VIN"), ("OUT", "/OUT"), ("GND", "GND")];
    assert_eq!(nets, expected);
    assert!(circuit.renamed.is_empty());
}

#[test]
fn a_merged_circuit_is_one_undo_step_that_passes_erc_and_simulates() {
    let mut session = blank_session();
    let circuit = compiled(DIVIDER, &session);
    apply(&circuit, &mut session, &mut uuids()).unwrap();
    assert_eq!(session.undo_label(), Some(MERGE_LABEL));

    let errors = erc_errors(&session);
    assert!(errors.is_empty(), "{errors:?}");

    let schematic = session.project().schematic();
    let symbols = schematic.symbols();
    let references: Vec<&str> = symbols.iter().map(|symbol| symbol.reference()).collect();
    assert_eq!(references, ["V1", "R1", "R2", "#PWR1", "#FLG1"]);
    assert_eq!(symbols[0].property("Sim.Params"), Some("dc=5"));
    let deck = deck(schematic, Some(&Analysis::OperatingPoint)).unwrap();
    let nets: Vec<&str> = deck.nodes.values().map(String::as_str).collect();
    assert_eq!(nets, ["/OUT", "/VIN"]);

    session.undo().unwrap();
    assert!(session.project().schematic().symbols().is_empty());
    assert!(session.project().schematic().wires().is_empty());
}

#[test]
fn a_second_circuit_goes_to_the_right_with_new_references_and_joins_by_name() {
    let mut session = blank_session();
    let mut fresh = uuids();
    let first = compiled(DIVIDER, &session);
    apply(&first, &mut session, &mut fresh).unwrap();
    let second = compiled(DIVIDER, &session);

    let renamed: Vec<(&str, &str)> = second
        .renamed
        .iter()
        .map(|(written, placed)| (written.as_str(), placed.as_str()))
        .collect();
    assert_eq!(renamed, [("V1", "V2"), ("R1", "R3"), ("R2", "R4")]);
    assert_eq!(second.placed_reference("r2"), Some("R4"));
    // GND already has a driver in the design, so the second circuit adds no PWR_FLAG.
    let lib_ids: Vec<&str> = second
        .symbols
        .iter()
        .map(|symbol| symbol.lib_id.as_str())
        .collect();
    assert_eq!(lib_ids.last(), Some(&"power:GND"));
    let power = second.symbols.last().unwrap();
    assert_eq!(field(&power.fields, "Reference"), Some("#PWR2"));
    let first_right = first.wires.iter().flatten().map(|point| point.x).max();
    let second_left = second.wires.iter().flatten().map(|point| point.x).min();
    assert!(second_left > first_right);

    apply(&second, &mut session, &mut fresh).unwrap();
    let errors = erc_errors(&session);
    assert!(errors.is_empty(), "{errors:?}");
    let schematic = session.project().schematic();
    let deck = deck(schematic, Some(&Analysis::OperatingPoint)).unwrap();
    assert_eq!(deck.devices.len(), 6);
    let nets: Vec<&str> = deck.nodes.values().map(String::as_str).collect();
    assert_eq!(nets, ["/OUT", "/VIN"]);
}

#[test]
fn named_pins_connect_and_unused_pins_get_no_connect_flags() {
    let text = "\
part V1 V dc 5
part R1 R 330
part D1 Device:LED red
part D2 Device:LED green
net VIN V1.1 R1.1
net LED R1.2 D1.A
net GND V1.2 D1.K D2.1
analysis op
assert V(LED) >= 1
";
    let circuit = compiled(text, &blank_session());
    let led = &circuit.symbols[2];
    assert_eq!(led.lib_id, "Device:LED");
    assert_eq!(field(&led.fields, "Value"), Some("red"));
    // D2 pin 2 is the only pin on no net.
    assert_eq!(circuit.no_connects.len(), 1);
    let labels: Vec<&str> = circuit
        .labels
        .iter()
        .map(|label| label.text.as_str())
        .collect();
    assert_eq!(labels.iter().filter(|text| **text == "LED").count(), 2);

    let mut session = blank_session();
    apply(&circuit, &mut session, &mut uuids()).unwrap();
    let errors = erc_errors(&session);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn library_problems_name_their_line() {
    let text = "\
part R1 R 1k
part U1 Device:Missing
part U2 Amplifier_Operational:LM358
net A R1.1 R1.3
net GND R1.2
analysis op
assert V(A) >= 0
";
    let problems = rejected(text);
    assert_eq!(problems.len(), 3, "{problems:?}");
    let missing = "line 2: The component library has no symbol Device:Missing.";
    assert!(problems[0].starts_with(missing), "{problems:?}");
    let units = "line 3: Amplifier_Operational:LM358 has 3 units. Use a part with a single unit.";
    assert_eq!(problems[1], units);
    let pin = "line 4, column 12: R1 has no pin 3. Its pins are 1, 2.";
    assert_eq!(problems[2], pin);
}

#[test]
fn a_pin_named_twice_on_different_nets_is_a_problem() {
    let text = "\
part V1 V dc 5
part D1 Device:LED red
net A V1.1 D1.A
net K V1.2 D1.1
net B D1.K
analysis op
assert V(A) >= 0
";
    let problems = rejected(text);
    let expected = "line 5, column 7: D1.K is pin 1, which is already on the net K.";
    assert_eq!(problems, [expected]);
    let power = rejected(&text.replace("Device:LED red", "power:GND"));
    assert!(power[0].contains("is a power symbol"), "{power:?}");
}
