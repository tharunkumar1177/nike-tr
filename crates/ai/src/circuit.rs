//! Turns a parsed circuit into schematic items. Each part becomes its library symbol on a
//! grid to the right of the existing design, each connected pin gets a short wire and a
//! label named after its net, unused pins get no-connect flags, and each power net gets its
//! power symbol. The model writes no geometry: every position is computed here.

use std::collections::{HashMap, HashSet};

use tron_core::kicad::Schematic;
use tron_core::sexpr::SExpr;
use tron_core::symbol::{definition_pin_numbers, is_power_symbol, unit_pins};
use tron_core::{
    Changes, CoreError, FieldEdit, LabelKind, Nm, Pin, Placement, Point, Session, Xy, unit_count,
};
use uuid::Uuid;

use crate::dsl::{Part, PartKind, Program, Source, Waveform};

/// The undo label of a merged circuit.
pub const MERGE_LABEL: &str = "Merge Generated Circuit";
/// The schematic grid: 100 mils.
const GRID: i64 = 2_540_000;
/// The gap between the existing design and the generated circuit.
const MARGIN: i64 = 10 * GRID;
/// How wide a row of parts grows before the next row starts.
const ROW_WIDTH: i64 = 80 * GRID;
/// About how wide one character of a label is at KiCad's default text size.
const CHAR_WIDTH: i64 = 1_270_000;
const SIM_PINS: &str = "1=+ 2=-";
const PWR_FLAG: &str = "power:PWR_FLAG";
const PULSE_KEYS: [&str; 7] = ["y1", "y2", "td", "tr", "tf", "tw", "per"];
/// The most problems one compile reports, so the log stays readable.
const MAX_PROBLEMS: usize = 20;
/// How many pins a "no such pin" message lists.
const MAX_LISTED_PINS: usize = 16;

/// Where symbol definitions come from: the component library, or a fixed set in tests.
pub trait PartLibrary {
    type Error;

    /// The flattened definition of `lib_id` (`<lib>:<name>`), or `None` when the library
    /// has no such symbol.
    fn symbol(&mut self, lib_id: &str) -> Result<Option<SExpr>, Self::Error>;
}

/// A symbol to place, with the fields it gets once placed.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedSymbol {
    pub lib_id: String,
    pub definition: SExpr,
    /// The symbol origin, unrotated and unmirrored.
    pub position: Point,
    /// Reference and Value first, then any simulation fields. A field the symbol lacks is
    /// added hidden.
    pub fields: Vec<(String, String)>,
}

/// A local label to place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedLabel {
    pub text: String,
    pub position: Point,
    /// Quarter turns counterclockwise: 0 reads to the right, 1 up, 2 left, 3 down.
    pub rotation_steps: i32,
}

/// A compiled circuit: everything to add to a schematic, in the order it is added.
#[derive(Debug, Clone, PartialEq)]
pub struct Circuit {
    pub symbols: Vec<PlannedSymbol>,
    pub wires: Vec<[Point; 2]>,
    pub labels: Vec<PlannedLabel>,
    pub no_connects: Vec<Point>,
    /// Each part as the program names it, and the reference it is placed with.
    pub references: Vec<(String, String)>,
    /// Each part whose reference the design already used, and its new reference.
    pub renamed: Vec<(String, String)>,
    /// Each net of the program, and the name the netlist gives it: `/OUT` for a net joined
    /// by local labels, the net itself for a power net such as `GND`.
    pub nets: Vec<(String, String)>,
}

impl Circuit {
    /// The reference the part the program calls `reference` is placed with.
    pub fn placed_reference(&self, reference: &str) -> Option<&str> {
        self.references
            .iter()
            .find(|(written, _)| written.eq_ignore_ascii_case(reference))
            .map(|(_, placed)| placed.as_str())
    }

    /// The netlist name of the program's net `name`.
    pub fn net_name(&self, name: &str) -> Option<&str> {
        let found = self.nets.iter().find(|(written, _)| written == name);
        found.map(|(_, netlist)| netlist.as_str())
    }
}

/// Why a circuit did not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError<E> {
    /// The circuit uses symbols or pins the library doesn't have. Each entry is one
    /// problem, naming its line, for the model to correct.
    Rejected(Vec<String>),
    /// The library could not be read.
    Library(E),
}

/// A part with its definition and its pins in the Y-down symbol space.
struct Resolved<'a> {
    part: &'a Part,
    lib_id: String,
    definition: SExpr,
    pins: Vec<(Pin, bool)>,
}

/// A power net's symbol, and the point its pin connects at relative to its origin.
struct PowerSymbol {
    lib_id: String,
    definition: SExpr,
    pin: Xy,
}

/// A box in nanometers.
#[derive(Debug, Clone, Copy)]
struct Extent {
    min_x: i64,
    min_y: i64,
    max_x: i64,
    max_y: i64,
}

impl Extent {
    /// The box around one point.
    fn at(x: i64, y: i64) -> Extent {
        Extent {
            min_x: x,
            min_y: y,
            max_x: x,
            max_y: y,
        }
    }

    /// Grows the box to hold `(x, y)`.
    fn include(&mut self, x: i64, y: i64) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }
}

/// Where the next cell of the layout goes: cells fill rows left to right, and a row that
/// would grow past [`ROW_WIDTH`] starts a new one below.
struct Cursor {
    left: i64,
    x: i64,
    y: i64,
    row_height: i64,
}

impl Cursor {
    /// The top-left corner of the next cell `width` wide and `height` tall.
    fn cell(&mut self, width: i64, height: i64) -> (i64, i64) {
        if self.x > self.left && self.x + width > self.left + ROW_WIDTH {
            self.new_row();
        }
        let corner = (self.x, self.y);
        self.x += width + GRID;
        self.row_height = self.row_height.max(height);
        corner
    }

    /// Moves to the start of the next row, unless the current one is empty.
    fn new_row(&mut self) {
        if self.x > self.left {
            self.x = self.left;
            self.y += self.row_height + GRID;
            self.row_height = 0;
        }
    }
}

/// Resolves every part of `program` in `library` and lays the circuit out to the right of
/// what `base` already holds. Part references the design already uses are renumbered, and
/// a net named after a power symbol, such as `GND`, gets that symbol.
pub fn compile<L: PartLibrary>(
    program: &Program,
    base: &Schematic,
    library: &mut L,
) -> Result<Circuit, CompileError<L::Error>> {
    let mut problems = Vec::new();
    let mut resolved: Vec<Option<Resolved<'_>>> = Vec::with_capacity(program.parts.len());
    for part in &program.parts {
        let lib_id = lib_id(&part.kind);
        let Some(definition) = library.symbol(&lib_id).map_err(CompileError::Library)? else {
            problems.push(format!("line {}: {}", part.line, missing_symbol(&lib_id)));
            resolved.push(None);
            continue;
        };
        match usable_pins(&lib_id, &definition) {
            Ok(pins) => resolved.push(Some(Resolved {
                part,
                lib_id,
                definition,
                pins,
            })),
            Err(problem) => {
                problems.push(format!("line {}: {problem}", part.line));
                resolved.push(None);
            }
        }
    }

    // Which pins of each part join which net.
    let mut joined: Vec<Vec<(usize, &str)>> = vec![Vec::new(); program.parts.len()];
    let mut owners: HashMap<(usize, usize), &str> = HashMap::new();
    for net in &program.nets {
        for pin_ref in &net.pins {
            let found = program
                .parts
                .iter()
                .position(|part| part.reference.eq_ignore_ascii_case(&pin_ref.reference));
            let Some(index) = found else {
                continue;
            };
            let Some(part) = &resolved[index] else {
                continue;
            };
            let matches = find_pins(&part.pins, &pin_ref.pin);
            if matches.is_empty() {
                let pins = pin_list(&part.pins);
                problems.push(format!(
                    "line {}, column {}: {} has no pin {}. Its pins are {pins}.",
                    pin_ref.line, pin_ref.column, part.part.reference, pin_ref.pin
                ));
                continue;
            }
            for pin in matches {
                match owners.insert((index, pin), &net.name) {
                    None => joined[index].push((pin, net.name.as_str())),
                    Some(other) if other == net.name => {}
                    Some(other) => {
                        let number = &part.pins[pin].0.number;
                        problems.push(format!(
                            "line {}, column {}: {pin_ref} is pin {number}, which is already \
                             on the net {other}.",
                            pin_ref.line, pin_ref.column
                        ));
                    }
                }
            }
        }
    }
    if !problems.is_empty() {
        problems.truncate(MAX_PROBLEMS);
        return Err(CompileError::Rejected(problems));
    }

    let mut power = HashMap::new();
    for net in &program.nets {
        let lib_id = format!("power:{}", net.name);
        let found = library.symbol(&lib_id).map_err(CompileError::Library)?;
        if let Some(definition) = found
            && is_power_symbol(&definition)
        {
            let pin = power_pin(&definition);
            let symbol = PowerSymbol {
                lib_id,
                definition,
                pin,
            };
            power.insert(net.name.as_str(), symbol);
        }
    }
    let base_power = base_power_nets(base);
    let needs_flag = power.keys().any(|net| !base_power.contains(*net));
    let flag_symbol = if needs_flag {
        let found = library.symbol(PWR_FLAG).map_err(CompileError::Library)?;
        found.map(|definition| PowerSymbol {
            lib_id: PWR_FLAG.to_owned(),
            pin: power_pin(&definition),
            definition,
        })
    } else {
        None
    };

    let mut taken = HashSet::new();
    for symbol in base.symbols() {
        taken.insert(symbol.reference().to_ascii_uppercase());
    }
    let in_base = taken.clone();
    for part in &program.parts {
        taken.insert(part.reference.to_ascii_uppercase());
    }

    let (left, top) = start(base);
    let mut cursor = Cursor {
        left,
        x: left,
        y: top,
        row_height: 0,
    };
    let mut circuit = Circuit {
        symbols: Vec::new(),
        wires: Vec::new(),
        labels: Vec::new(),
        no_connects: Vec::new(),
        references: Vec::new(),
        renamed: Vec::new(),
        nets: Vec::new(),
    };
    for (index, part) in resolved.into_iter().flatten().enumerate() {
        let written = &part.part.reference;
        let reference = if in_base.contains(&written.to_ascii_uppercase()) {
            let renumbered = next_reference(reference_prefix(written), &mut taken);
            circuit.renamed.push((written.clone(), renumbered.clone()));
            renumbered
        } else {
            written.clone()
        };
        circuit
            .references
            .push((written.clone(), reference.clone()));
        place_part(&mut circuit, &mut cursor, &part, &joined[index], reference);
    }

    cursor.new_row();
    for net in &program.nets {
        let Some(symbol) = power.get(net.name.as_str()) else {
            circuit
                .nets
                .push((net.name.clone(), format!("/{}", net.name)));
            continue;
        };
        circuit.nets.push((net.name.clone(), net.name.clone()));
        let flag = flag_symbol
            .as_ref()
            .filter(|_| !base_power.contains(&net.name));
        let power_reference = next_reference("#PWR", &mut taken);
        let flag_reference = flag.map(|_| next_reference("#FLG", &mut taken));
        let references = (power_reference, flag_reference);
        place_power(
            &mut circuit,
            &mut cursor,
            &net.name,
            symbol,
            flag,
            references,
        );
    }
    Ok(circuit)
}

/// Adds `circuit` to `session` as one undo step named [`MERGE_LABEL`]. Nothing is added if
/// any item fails.
pub fn apply(
    circuit: &Circuit,
    session: &mut Session,
    fresh: &mut impl FnMut() -> Uuid,
) -> Result<Changes, CoreError> {
    session.batch(MERGE_LABEL, |session| {
        for symbol in &circuit.symbols {
            let uuid = fresh();
            let pin_numbers = definition_pin_numbers(&symbol.definition);
            let pin_uuids: Vec<Uuid> = pin_numbers.iter().map(|_| fresh()).collect();
            let placement = Placement {
                lib_id: &symbol.lib_id,
                position: symbol.position,
                rotation_steps: 0,
                mirror: None,
                uuid,
                pin_uuids: &pin_uuids,
            };
            session.place_symbol(&symbol.definition, placement)?;
            let mut fields = session.symbol_fields(uuid)?;
            for (name, value) in &symbol.fields {
                match fields.iter_mut().find(|field| field.name == *name) {
                    Some(field) => field.value.clone_from(value),
                    None => fields.push(FieldEdit {
                        name: name.clone(),
                        value: value.clone(),
                        visible: false,
                    }),
                }
            }
            session.edit_symbol_fields(uuid, &fields)?;
        }
        for [start, end] in &circuit.wires {
            session.draw_wire(&[*start, *end], fresh)?;
        }
        for label in &circuit.labels {
            let (text, position) = (&label.text, label.position);
            let steps = label.rotation_steps;
            session.place_label(LabelKind::Local, text, position, steps, fresh)?;
        }
        for point in &circuit.no_connects {
            session.place_no_connect(*point, fresh)?;
        }
        Ok(())
    })
}

/// The library symbol a part type uses.
fn lib_id(kind: &PartKind) -> String {
    match kind {
        PartKind::Resistor(_) => "Device:R".to_owned(),
        PartKind::Capacitor(_) => "Device:C".to_owned(),
        PartKind::Inductor(_) => "Device:L".to_owned(),
        PartKind::VoltageSource(source) => format!("Simulation_SPICE:V{}", shape(source)),
        PartKind::CurrentSource(source) => format!("Simulation_SPICE:I{}", shape(source)),
        PartKind::Symbol { lib, name } => format!("{lib}:{name}"),
    }
}

/// The KiCad name of a source's waveform, which also ends its symbol's name.
fn shape(source: &Source) -> &'static str {
    match source.waveform {
        Waveform::Dc(_) => "DC",
        Waveform::Sin { .. } => "SIN",
        Waveform::Pulse(_) => "PULSE",
    }
}

/// The problem with a symbol the library doesn't have.
fn missing_symbol(lib_id: &str) -> String {
    format!(
        "The component library has no symbol {lib_id}. Use a symbol from KiCad's libraries, \
         such as Device:LED or Amplifier_Operational:LM358."
    )
}

/// The pins of a definition a generated circuit can use: a single-unit part that is not a
/// power symbol.
fn usable_pins(lib_id: &str, definition: &SExpr) -> Result<Vec<(Pin, bool)>, String> {
    if is_power_symbol(definition) {
        return Err(format!(
            "{lib_id} is a power symbol. Name a net after it instead, such as net GND."
        ));
    }
    let units = unit_count(definition);
    if units > 1 {
        return Err(format!(
            "{lib_id} has {units} units. Use a part with a single unit."
        ));
    }
    match unit_pins(definition, 1) {
        Ok(pins) => Ok(pins),
        Err(error) => Err(format!("{lib_id} could not be read: {error}")),
    }
}

/// The indices of the pins `wanted` names: by number, or else by name.
fn find_pins(pins: &[(Pin, bool)], wanted: &str) -> Vec<usize> {
    let by_number: Vec<usize> = (0..pins.len())
        .filter(|&index| pins[index].0.number == wanted)
        .collect();
    if !by_number.is_empty() {
        return by_number;
    }
    (0..pins.len())
        .filter(|&index| pins[index].0.name == wanted)
        .collect()
}

/// The pins of a part for a message: `1, 2` or `1 (IN), 2 (OUT)`.
fn pin_list(pins: &[(Pin, bool)]) -> String {
    let mut listed: Vec<String> = Vec::new();
    for (pin, _) in pins {
        let named = !pin.name.is_empty() && pin.name != "~";
        let text = if named {
            format!("{} ({})", pin.number, pin.name)
        } else {
            pin.number.clone()
        };
        if !listed.contains(&text) {
            listed.push(text);
        }
    }
    if listed.len() > MAX_LISTED_PINS {
        let more = listed.len() - MAX_LISTED_PINS;
        listed.truncate(MAX_LISTED_PINS);
        listed.push(format!("and {more} more"));
    }
    listed.join(", ")
}

/// Where a power symbol's pin connects, relative to its origin.
fn power_pin(definition: &SExpr) -> Xy {
    let pins = unit_pins(definition, 1).unwrap_or_default();
    pins.first().map_or(Xy(0, 0), |(pin, _)| pin.connection)
}

/// The nets the design's power symbols already drive, by value.
fn base_power_nets(base: &Schematic) -> HashSet<String> {
    let mut nets = HashSet::new();
    for symbol in base.symbols() {
        if let Some(definition) = base.lib_symbol(&symbol.lib_id)
            && is_power_symbol(definition)
        {
            nets.insert(symbol.property("Value").unwrap_or_default().to_owned());
        }
    }
    nets
}

/// The top-left corner of the generated circuit: [`MARGIN`] to the right of everything on
/// the sheet, level with its top, or at [`MARGIN`] on an empty sheet.
fn start(base: &Schematic) -> (i64, i64) {
    let mut extent: Option<Extent> = None;
    let mut include = |point: Point, text: &str| {
        let (x, y) = (point.x.0, point.y.0);
        let found = extent.get_or_insert(Extent::at(x, y));
        found.include(x, y);
        found.include(x + label_width(text), y);
    };
    for symbol in base.symbols() {
        include(symbol.position, "");
        for property in &symbol.properties {
            if !property.hidden {
                include(property.position, &property.value);
            }
        }
        let Some(definition) = base.lib_symbol(&symbol.lib_id) else {
            continue;
        };
        for pin in symbol.pin_connections(definition).unwrap_or_default() {
            include(pin.position, "");
        }
    }
    for wire in base.wires() {
        include(wire.start, "");
        include(wire.end, "");
    }
    for label in base.labels() {
        include(label.position, &label.text);
    }
    for flag in base.no_connects() {
        include(flag.position, "");
    }
    match extent {
        Some(extent) => (
            snap_up(extent.max_x + MARGIN),
            snap_up(extent.min_y.max(MARGIN)),
        ),
        None => (MARGIN, MARGIN),
    }
}

/// `value` rounded up to the grid.
fn snap_up(value: i64) -> i64 {
    (value + GRID - 1).div_euclid(GRID) * GRID
}

/// A point from nanometer coordinates.
fn at(x: i64, y: i64) -> Point {
    Point::new(Nm(x), Nm(y))
}

/// The letters a reference starts with: `R` for `R12`.
fn reference_prefix(reference: &str) -> &str {
    let letters = reference
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .count();
    &reference[..letters]
}

/// The lowest-numbered reference with `prefix` that is not in `taken`, which then takes it.
fn next_reference(prefix: &str, taken: &mut HashSet<String>) -> String {
    let mut number = 1u32;
    loop {
        let candidate = format!("{prefix}{number}");
        if taken.insert(candidate.to_ascii_uppercase()) {
            return candidate;
        }
        number += 1;
    }
}

/// The length of a label, in nanometers.
fn label_width(text: &str) -> i64 {
    CHAR_WIDTH * i64::try_from(text.chars().count()).unwrap_or(0)
}

/// The direction a wire leaves a pin, away from the symbol body: one of `(±1, 0)` and
/// `(0, ±1)`, with Y down.
fn outward(pin: &Pin) -> (i64, i64) {
    let Xy(x, y) = pin.connection;
    let Xy(body_x, body_y) = pin.body;
    let (dx, dy) = match (x - body_x, y - body_y) {
        (0, 0) => (x, y),
        delta => delta,
    };
    if dx == 0 && dy == 0 {
        (1, 0)
    } else if dx.abs() >= dy.abs() {
        (dx.signum(), 0)
    } else {
        (0, dy.signum())
    }
}

/// The label rotation that reads away from a pin leaving in `direction`.
fn label_steps(direction: (i64, i64)) -> i32 {
    match direction {
        (1, _) => 0,
        (_, -1) => 1,
        (-1, _) => 2,
        _ => 3,
    }
}

/// Lays out one part in the next cell: the symbol, a wire and label on each joined pin,
/// and a no-connect flag on each other visible pin.
fn place_part(
    circuit: &mut Circuit,
    cursor: &mut Cursor,
    part: &Resolved<'_>,
    joined: &[(usize, &str)],
    reference: String,
) {
    let mut extent = Extent::at(0, 0);
    for (pin, _) in &part.pins {
        extent.include(pin.connection.0, pin.connection.1);
        extent.include(pin.body.0, pin.body.1);
    }
    let longest = joined.iter().map(|(_, net)| label_width(net)).max();
    let pad = 2 * GRID + longest.unwrap_or(0);
    let width = extent.max_x - extent.min_x + 2 * pad;
    let height = extent.max_y - extent.min_y + 2 * pad;
    let (left, top) = cursor.cell(width, height);
    let origin_x = snap_up(left + pad - extent.min_x);
    let origin_y = snap_up(top + pad - extent.min_y);

    for (index, (pin, hidden)) in part.pins.iter().enumerate() {
        let Xy(x, y) = pin.connection;
        let end = at(origin_x + x, origin_y + y);
        let net = joined.iter().find(|(pin_index, _)| *pin_index == index);
        match net {
            Some((_, net)) => {
                let (dx, dy) = outward(pin);
                let stub = at(origin_x + x + dx * GRID, origin_y + y + dy * GRID);
                circuit.wires.push([end, stub]);
                circuit.labels.push(PlannedLabel {
                    text: (*net).to_owned(),
                    position: stub,
                    rotation_steps: label_steps((dx, dy)),
                });
            }
            None if !hidden && !circuit.no_connects.contains(&end) => {
                circuit.no_connects.push(end);
            }
            None => {}
        }
    }
    circuit.symbols.push(PlannedSymbol {
        lib_id: part.lib_id.clone(),
        definition: part.definition.clone(),
        position: at(origin_x, origin_y),
        fields: part_fields(part.part, reference),
    });
}

/// Lays out one power net in the next cell: its power symbol, a wire to a label that joins
/// the pins on the net, and a `PWR_FLAG` on the wire when the net needs a driver.
fn place_power(
    circuit: &mut Circuit,
    cursor: &mut Cursor,
    net: &str,
    symbol: &PowerSymbol,
    flag: Option<&PowerSymbol>,
    (reference, flag_reference): (String, Option<String>),
) {
    let width = 6 * GRID + label_width(net);
    let (left, top) = cursor.cell(width, 8 * GRID);
    let (pin_x, pin_y) = (left + 2 * GRID, top + 4 * GRID);
    let pin = at(pin_x, pin_y);
    let middle = at(pin_x + GRID, pin_y);
    let end = at(pin_x + 2 * GRID, pin_y);
    circuit.symbols.push(PlannedSymbol {
        lib_id: symbol.lib_id.clone(),
        definition: symbol.definition.clone(),
        position: at(pin_x - symbol.pin.0, pin_y - symbol.pin.1),
        fields: vec![field("Reference", &reference), field("Value", net)],
    });
    circuit.wires.push([pin, middle]);
    circuit.wires.push([middle, end]);
    circuit.labels.push(PlannedLabel {
        text: net.to_owned(),
        position: end,
        rotation_steps: 0,
    });
    if let (Some(flag), Some(flag_reference)) = (flag, flag_reference) {
        let reference_field = field("Reference", &flag_reference);
        let fields = vec![reference_field, field("Value", "PWR_FLAG")];
        circuit.symbols.push(PlannedSymbol {
            lib_id: flag.lib_id.clone(),
            definition: flag.definition.clone(),
            position: at(pin_x + GRID - flag.pin.0, pin_y - flag.pin.1),
            fields,
        });
    }
}

/// A field name and value.
fn field(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

/// The fields a part gets: its reference, its value, and what it needs to simulate.
fn part_fields(part: &Part, reference: String) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let letter = match &part.kind {
        PartKind::Resistor(_) => "R",
        PartKind::Capacitor(_) => "C",
        PartKind::Inductor(_) => "L",
        PartKind::VoltageSource(_) => "V",
        PartKind::CurrentSource(_) => "I",
        PartKind::Symbol { .. } => "",
    };
    let inferred = !letter.is_empty() && reference.starts_with(letter);
    fields.push(("Reference".to_owned(), reference));
    match &part.kind {
        PartKind::VoltageSource(_) | PartKind::CurrentSource(_) => {
            fields.extend(source_fields(letter, &part.value));
        }
        PartKind::Symbol { .. } if part.value.is_empty() => {}
        _ => fields.push(field("Value", &part.value)),
    }
    let passive = matches!(
        part.kind,
        PartKind::Resistor(_) | PartKind::Capacitor(_) | PartKind::Inductor(_)
    );
    if passive && !inferred {
        fields.push(field("Sim.Device", letter));
    }
    fields
}

/// The Value and simulation fields of a source written as `dc 5`, `sin 0 1 1k`, or
/// `pulse 0 5 1u`, each optionally followed by `ac <magnitude>`.
fn source_fields(device: &str, value: &str) -> Vec<(String, String)> {
    let words: Vec<&str> = value.split_whitespace().collect();
    let (body, ac) = match words.as_slice() {
        [head @ .., word, ac] if word.eq_ignore_ascii_case("ac") => (head, Some(*ac)),
        all => (all, None),
    };
    let Some((shape, numbers)) = body.split_first() else {
        return Vec::new();
    };
    let kind = shape.to_ascii_uppercase();
    let keys: &[&str] = match kind.as_str() {
        "DC" => &["dc"],
        "SIN" => &["dc", "ampl", "f"],
        _ => &PULSE_KEYS,
    };
    let mut params: Vec<String> = keys
        .iter()
        .zip(numbers)
        .map(|(key, number)| format!("{key}={number}"))
        .collect();
    let joined = numbers.join(" ");
    let mut display = if kind == "DC" {
        format!("DC {joined}")
    } else {
        format!("{kind}({joined})")
    };
    if let Some(magnitude) = ac {
        params.push(format!("ac={magnitude}"));
        display = format!("{display} AC {magnitude}");
    }
    vec![
        field("Value", &display),
        field("Sim.Device", device),
        field("Sim.Type", &kind),
        field("Sim.Pins", SIM_PINS),
        field("Sim.Params", &params.join(" ")),
    ]
}
