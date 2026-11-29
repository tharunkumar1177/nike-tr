//! KiCad-format symbol definitions for the generation tests, served the way the component
//! library serves them, and the circuits the tests compile.

#![allow(dead_code)]

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;

use tron_ai::PartLibrary;
use tron_core::sexpr::{self, SExpr};
use tron_core::{Project, Session};
use uuid::Uuid;

const FONT: &str = "(effects (font (size 1.27 1.27)))";

/// A 5 V to 2.5 V divider, as the model is asked to write it.
pub const DIVIDER: &str = "\
part V1 V dc 5
part R1 R 10k
part R2 R 10k
net VIN V1.1 R1.1
net OUT R1.2 R2.1
net GND V1.2 R2.2
analysis op
assert V(OUT) ~ 2.5 tol 0.05
";

/// A 1.27 mm pin whose connection is at `(x, y)` in the Y-up library space, pointing at
/// `angle` degrees toward the body.
fn pin(electrical: &str, (x, y): (f64, f64), angle: u32, name: &str, number: &str) -> String {
    format!(
        "(pin {electrical} line (at {x} {y} {angle}) (length 1.27) \
         (name \"{name}\" {FONT}) (number \"{number}\" {FONT}))"
    )
}

/// A hidden zero-length pin at the origin, as power symbols have.
fn power_pin(electrical: &str, name: &str) -> String {
    format!(
        "(pin {electrical} line (at 0 0 90) (length 0) (hide yes) \
         (name \"{name}\" {FONT}) (number \"1\" {FONT}))"
    )
}

/// A definition named `name` with `reference` as its prefix and `units` as its drawings.
fn symbol(name: &str, reference: &str, flags: &str, units: &[String]) -> String {
    format!(
        "(symbol \"{name}\" {flags}(exclude_from_sim no) (in_bom yes) (on_board yes) \
         (property \"Reference\" \"{reference}\" (at 2.032 0 90) {FONT}) \
         (property \"Value\" \"{name}\" (at 0 0 90) {FONT}) {})",
        units.join(" ")
    )
}

/// A two-pin part with pin 1 on top, `half` from the origin, as KiCad's `Device` and
/// `Simulation_SPICE` libraries draw them.
fn two_pin(name: &str, reference: &str, half: f64, names: [&str; 2]) -> String {
    let unit = format!(
        "(symbol \"{name}_1_1\" {} {})",
        pin("passive", (0.0, half), 270, names[0], "1"),
        pin("passive", (0.0, -half), 90, names[1], "2")
    );
    symbol(name, reference, "", &[unit])
}

/// A power symbol whose one pin drives or reads the net named `name`.
fn power(name: &str, reference: &str, electrical: &str) -> String {
    let unit = format!("(symbol \"{name}_0_1\" {})", power_pin(electrical, name));
    symbol(name, reference, "(power) ", &[unit])
}

/// A dual op-amp drawn as three units.
fn dual_op_amp() -> String {
    let unit = |number: u32, pins: [&str; 3]| {
        format!(
            "(symbol \"LM358_{number}_1\" {} {} {})",
            pin("input", (-7.62, 2.54), 0, "+", pins[0]),
            pin("input", (-7.62, -2.54), 0, "-", pins[1]),
            pin("output", (7.62, 0.0), 180, "~", pins[2])
        )
    };
    let supply = format!(
        "(symbol \"LM358_3_1\" {} {})",
        pin("power_in", (-2.54, 7.62), 270, "V+", "8"),
        pin("power_in", (-2.54, -7.62), 90, "V-", "4")
    );
    let units = [unit(1, ["3", "2", "1"]), unit(2, ["5", "6", "7"]), supply];
    symbol("LM358", "U", "", &units)
}

/// A single inverter gate with its supply pins.
fn inverter() -> String {
    let unit = format!(
        "(symbol \"74LVC1G04_1_1\" {} {} {} {})",
        pin("input", (-7.62, 0.0), 0, "A", "2"),
        pin("output", (7.62, 0.0), 180, "Y", "4"),
        pin("power_in", (0.0, 5.08), 270, "VCC", "5"),
        pin("power_in", (0.0, -5.08), 90, "GND", "3")
    );
    symbol("74LVC1G04", "U", "", &[unit])
}

/// Every definition the tests use, by library ID.
fn definitions() -> HashMap<String, String> {
    let entries = [
        ("Device:R", two_pin("R", "R", 3.81, ["~", "~"])),
        ("Device:C", two_pin("C", "C", 3.81, ["~", "~"])),
        ("Device:LED", two_pin("LED", "D", 3.81, ["K", "A"])),
        (
            "Simulation_SPICE:VDC",
            two_pin("VDC", "V", 5.08, ["~", "~"]),
        ),
        (
            "Simulation_SPICE:VSIN",
            two_pin("VSIN", "V", 5.08, ["~", "~"]),
        ),
        ("power:GND", power("GND", "#PWR", "power_in")),
        ("power:+5V", power("+5V", "#PWR", "power_in")),
        ("power:PWR_FLAG", power("PWR_FLAG", "#FLG", "power_out")),
        ("Amplifier_Operational:LM358", dual_op_amp()),
        ("74xGxx:74LVC1G04", inverter()),
    ];
    let pairs = entries.into_iter().map(|(id, text)| (id.to_owned(), text));
    pairs.collect()
}

/// The fixed library: each definition parsed on every lookup, as the index does.
pub struct Library {
    sources: HashMap<String, String>,
    /// Every library ID looked up, in order.
    pub lookups: Vec<String>,
}

impl PartLibrary for Library {
    type Error = Infallible;

    /// The definition of `lib_id`, if the library has it.
    fn symbol(&mut self, lib_id: &str) -> Result<Option<SExpr>, Infallible> {
        self.lookups.push(lib_id.to_owned());
        let source = self.sources.get(lib_id);
        Ok(source.map(|text| sexpr::parse(text).unwrap()))
    }
}

/// The library with every test definition.
pub fn library() -> Library {
    Library {
        sources: definitions(),
        lookups: Vec::new(),
    }
}

/// A blank project in memory.
pub fn blank_project() -> Project {
    Project::new(PathBuf::from("generated"), "generated", Uuid::from_u128(1)).unwrap()
}

/// A session on a blank project.
pub fn blank_session() -> Session {
    Session::new(blank_project())
}

/// A source of distinct UUIDs.
pub fn uuids() -> impl FnMut() -> Uuid {
    let mut serial = 1_000u128;
    move || {
        serial += 1;
        Uuid::from_u128(serial)
    }
}

/// Where the ngspice shared library is. CI downloads it and sets `TRON_NGSPICE`.
pub fn ngspice() -> PathBuf {
    std::env::var_os("TRON_NGSPICE")
        .map(PathBuf::from)
        .expect("TRON_NGSPICE must name the ngspice shared library")
}
