//! The circuit language the model writes: one statement per line naming parts, the nets
//! that join their pins, the analysis to run, and the assertions the results must meet.
//! Parsing checks everything that needs no library, and every error names its line and
//! column so the model can correct it.

use std::collections::{HashMap, HashSet};
use std::fmt;

use tron_sim::parse_value;

/// The most parts, nets, and assertions one circuit may have.
pub const MAX_PARTS: usize = 60;
pub const MAX_NETS: usize = 120;
pub const MAX_ASSERTIONS: usize = 20;
/// The longest net name, in characters.
pub const MAX_NET_CHARS: usize = 64;
/// The longest free-text value of a library part, in characters.
const MAX_VALUE_CHARS: usize = 64;
/// The most transient points an analysis may ask for, so a run stays short.
const MAX_TRANSIENT_POINTS: f64 = 1_000_000.0;
const FENCE: &str = "```";
const PART_TYPES: &str =
    "Use R, C, L, V, I, or a library symbol as <lib>:<name>, such as Device:R.";
const WAVEFORMS: &str = "Use dc, sin, or pulse.";
const ONE_VALUE: &str = "An operating point has one value; drop the statistic or at <time>, \
                         or use analysis tran.";

/// A parse error at a line and column, both counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DslError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for DslError {
    /// The error as the attempt log shows it: `line 3, column 6: ...`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for DslError {}

/// What a part is: one of the simulated kinds, or any library symbol by `<lib>:<name>`.
#[derive(Debug, Clone, PartialEq)]
pub enum PartKind {
    Resistor(f64),
    Capacitor(f64),
    Inductor(f64),
    VoltageSource(Source),
    CurrentSource(Source),
    /// A library symbol; it simulates only if its reference prefix names an R, C, L, V,
    /// or I device and its value is a number.
    Symbol {
        lib: String,
        name: String,
    },
}

/// The waveform of an independent source.
#[derive(Debug, Clone, PartialEq)]
pub enum Waveform {
    Dc(f64),
    Sin {
        offset: f64,
        amplitude: f64,
        frequency: f64,
    },
    /// `y1`, `y2`, then the optional delay, rise, fall, width, and period, in order.
    Pulse(Vec<f64>),
}

/// An independent source: its waveform and its AC magnitude, if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub waveform: Waveform,
    pub ac: Option<f64>,
}

/// One `part` line.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub line: usize,
    pub reference: String,
    pub kind: PartKind,
    /// The value as written, which becomes the symbol's `Value` field.
    pub value: String,
}

/// One pin a net joins: a part reference and a pin number or name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRef {
    pub line: usize,
    pub column: usize,
    pub reference: String,
    pub pin: String,
}

impl fmt::Display for PinRef {
    /// The pin as written: `R1.2`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.reference, self.pin)
    }
}

/// One `net` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    pub line: usize,
    pub name: String,
    pub pins: Vec<PinRef>,
}

/// The analysis the assertions are checked against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Analysis {
    OperatingPoint,
    Transient { step: f64, stop: f64 },
}

/// What an assertion measures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// The voltage of a net against ground.
    Voltage(String),
    /// The current through a voltage source, by reference.
    Current(String),
}

impl fmt::Display for Probe {
    /// The probe as written: `V(OUT)` or `I(V1)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Probe::Voltage(net) => write!(f, "V({net})"),
            Probe::Current(reference) => write!(f, "I({reference})"),
        }
    }
}

/// How a transient waveform is reduced to one number. An operating point has one value,
/// which every statistic but `At` reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Statistic {
    Final,
    Min,
    Max,
    Average,
    Rms,
    PeakToPeak,
    At(f64),
}

/// The test an assertion's measured value must pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Comparison {
    /// Within `tolerance` of `target`.
    Near {
        target: f64,
        tolerance: f64,
    },
    AtLeast(f64),
    AtMost(f64),
}

impl Comparison {
    /// Whether `value` passes.
    pub fn passes(self, value: f64) -> bool {
        match self {
            Comparison::Near { target, tolerance } => (value - target).abs() <= tolerance,
            Comparison::AtLeast(bound) => value >= bound,
            Comparison::AtMost(bound) => value <= bound,
        }
    }
}

/// One `assert` line.
#[derive(Debug, Clone, PartialEq)]
pub struct Assertion {
    pub line: usize,
    /// The line after `assert`, as written, for logs and the results list.
    pub text: String,
    pub probe: Probe,
    pub statistic: Statistic,
    pub comparison: Comparison,
}

/// A parsed circuit.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub parts: Vec<Part>,
    pub nets: Vec<Net>,
    pub analysis: Analysis,
    pub assertions: Vec<Assertion>,
}

impl Program {
    /// The part with `reference`, ignoring case.
    pub fn part(&self, reference: &str) -> Option<&Part> {
        find_part(&self.parts, reference)
    }
}

/// The circuit text in a model's reply: the first ` ```tron ` block, or else the first
/// fenced block, or else the whole reply.
pub fn extract(reply: &str) -> &str {
    let tagged = fenced(reply, |info| info.eq_ignore_ascii_case("tron"));
    tagged.or_else(|| fenced(reply, |_| true)).unwrap_or(reply)
}

/// The body of the first fenced block whose info string `accept` takes.
fn fenced(reply: &str, accept: impl Fn(&str) -> bool) -> Option<&str> {
    let mut rest = reply;
    while let Some(start) = rest.find(FENCE) {
        let after = &rest[start + FENCE.len()..];
        let info_end = after.find('\n')?;
        let info = after[..info_end].trim();
        let body = &after[info_end + 1..];
        let Some(end) = body.find(FENCE) else {
            return accept(info).then_some(body);
        };
        if accept(info) {
            return Some(&body[..end]);
        }
        rest = &body[end + FENCE.len()..];
    }
    None
}

/// A whitespace-separated word with its 1-based column.
#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    column: usize,
}

/// The words of `line`, with columns counted in characters.
fn tokens(line: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut start = None;
    for (column, (index, character)) in line.char_indices().enumerate() {
        match (character.is_whitespace(), start) {
            (false, None) => start = Some((index, column + 1)),
            (true, Some((from, at))) => {
                out.push(Token {
                    text: &line[from..index],
                    column: at,
                });
                start = None;
            }
            _ => {}
        }
    }
    if let Some((from, at)) = start {
        out.push(Token {
            text: &line[from..],
            column: at,
        });
    }
    out
}

/// Builds the program line by line.
struct Parser {
    line: usize,
    parts: Vec<Part>,
    nets: Vec<Net>,
    analysis: Option<(usize, Analysis)>,
    assertions: Vec<Assertion>,
}

/// Parses a whole circuit. Fails at the first error.
pub fn parse(text: &str) -> Result<Program, DslError> {
    let mut parser = Parser {
        line: 0,
        parts: Vec::new(),
        nets: Vec::new(),
        analysis: None,
        assertions: Vec::new(),
    };
    for (index, raw) in text.lines().enumerate() {
        parser.line = index + 1;
        let code = raw.split('#').next().unwrap_or_default();
        let words = tokens(code);
        let Some((keyword, rest)) = words.split_first() else {
            continue;
        };
        match keyword.text.to_ascii_lowercase().as_str() {
            "part" => parser.part(*keyword, rest)?,
            "net" => parser.net(*keyword, rest)?,
            "analysis" => parser.analysis(*keyword, rest)?,
            "assert" => parser.assertion(code, *keyword, rest)?,
            _ => {
                let message = format!(
                    "\"{}\" is not a statement. Lines start with part, net, analysis, or \
                     assert.",
                    keyword.text
                );
                return Err(parser.error(keyword.column, message));
            }
        }
    }
    parser.finish()
}

impl Parser {
    /// An error at `column` of the current line.
    fn error(&self, column: usize, message: impl Into<String>) -> DslError {
        DslError {
            line: self.line,
            column,
            message: message.into(),
        }
    }

    /// The error for a statement that ends before a word it needs.
    fn missing(&self, after: Token<'_>, what: &str) -> DslError {
        let column = after.column + after.text.chars().count();
        self.error(column, format!("Expected {what} after \"{}\".", after.text))
    }

    /// The number `token` writes, such as `10k` or `1.5u`.
    fn number(&self, token: Token<'_>) -> Result<f64, DslError> {
        match parse_value(token.text) {
            Ok(value) => Ok(value),
            Err(reason) => Err(self.error(token.column, reason)),
        }
    }

    /// The number `token` writes, which must be above zero.
    fn positive(&self, token: Token<'_>, what: &str) -> Result<f64, DslError> {
        let value = self.number(token)?;
        if value <= 0.0 {
            return Err(self.error(token.column, format!("The {what} must be above zero.")));
        }
        Ok(value)
    }

    /// `part <reference> <kind> <value...>`.
    fn part(&mut self, keyword: Token<'_>, rest: &[Token<'_>]) -> Result<(), DslError> {
        let Some((reference, rest)) = rest.split_first() else {
            return Err(self.missing(keyword, "a reference such as R1"));
        };
        if let Err(reason) = check_reference(reference.text) {
            return Err(self.error(reference.column, reason));
        }
        if let Some(earlier) = find_part(&self.parts, reference.text) {
            let message = format!(
                "{} is already declared on line {}.",
                reference.text, earlier.line
            );
            return Err(self.error(reference.column, message));
        }
        if self.parts.len() == MAX_PARTS {
            let message = format!("A circuit can have at most {MAX_PARTS} parts.");
            return Err(self.error(keyword.column, message));
        }
        let Some((kind, values)) = rest.split_first() else {
            return Err(self.missing(*reference, "a part type: R, C, L, V, I, or <lib>:<name>"));
        };
        let value = values
            .iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
            .join(" ");
        let kind = match kind.text {
            "R" | "C" | "L" => {
                let [magnitude] = values else {
                    let message = format!("A {} part takes one value, such as 10k.", kind.text);
                    return Err(self.error(kind.column, message));
                };
                let magnitude = self.positive(*magnitude, "value")?;
                match kind.text {
                    "R" => PartKind::Resistor(magnitude),
                    "C" => PartKind::Capacitor(magnitude),
                    _ => PartKind::Inductor(magnitude),
                }
            }
            "V" => PartKind::VoltageSource(self.source(*kind, values)?),
            "I" => PartKind::CurrentSource(self.source(*kind, values)?),
            text => {
                let Some((lib, name)) = split_lib_id(text) else {
                    let message = format!("\"{text}\" is not a part type. {PART_TYPES}");
                    return Err(self.error(kind.column, message));
                };
                if value.chars().count() > MAX_VALUE_CHARS {
                    let message = format!("A value has at most {MAX_VALUE_CHARS} characters.");
                    return Err(self.error(kind.column, message));
                }
                PartKind::Symbol {
                    lib: lib.to_owned(),
                    name: name.to_owned(),
                }
            }
        };
        self.parts.push(Part {
            line: self.line,
            reference: reference.text.to_owned(),
            kind,
            value,
        });
        Ok(())
    }

    /// A source's waveform words: `dc <v>`, `sin <offset> <amplitude> <frequency>`, or
    /// `pulse <v1> <v2> [<delay> <rise> <fall> <width> <period>]`, then `ac <magnitude>`.
    fn source(&self, kind: Token<'_>, values: &[Token<'_>]) -> Result<Source, DslError> {
        let Some((shape, rest)) = values.split_first() else {
            return Err(self.missing(kind, "dc, sin, or pulse"));
        };
        let (rest, ac) = match rest {
            [head @ .., word, magnitude] if word.text.eq_ignore_ascii_case("ac") => {
                (head, Some(self.number(*magnitude)?))
            }
            _ => (rest, None),
        };
        let numbers: Vec<f64> = rest
            .iter()
            .map(|token| self.number(*token))
            .collect::<Result<_, _>>()?;
        let shape_name = shape.text.to_ascii_lowercase();
        let waveform = match (shape_name.as_str(), numbers.as_slice()) {
            ("dc", [level]) => Waveform::Dc(*level),
            ("sin", [offset, amplitude, frequency]) => {
                if *frequency <= 0.0 {
                    let column = rest[2].column;
                    return Err(self.error(column, "The frequency must be above zero."));
                }
                Waveform::Sin {
                    offset: *offset,
                    amplitude: *amplitude,
                    frequency: *frequency,
                }
            }
            ("pulse", values) if (2..=7).contains(&values.len()) => {
                Waveform::Pulse(values.to_vec())
            }
            ("dc", _) => {
                return Err(self.error(shape.column, "dc takes one level, such as dc 5."));
            }
            ("sin", _) => {
                let message = "sin takes an offset, an amplitude, and a frequency, such as \
                               sin 0 1 1k.";
                return Err(self.error(shape.column, message));
            }
            ("pulse", _) => {
                let message = "pulse takes two levels, then optionally the delay, rise, fall, \
                               width, and period.";
                return Err(self.error(shape.column, message));
            }
            (text, _) => {
                let message = format!("\"{text}\" is not a source waveform. {WAVEFORMS}");
                return Err(self.error(shape.column, message));
            }
        };
        Ok(Source { waveform, ac })
    }

    /// `net <name> <reference>.<pin> ...`.
    fn net(&mut self, keyword: Token<'_>, rest: &[Token<'_>]) -> Result<(), DslError> {
        let Some((name, pins)) = rest.split_first() else {
            return Err(self.missing(keyword, "a net name"));
        };
        if let Err(reason) = check_net_name(name.text) {
            return Err(self.error(name.column, reason));
        }
        if let Some(earlier) = self.nets.iter().find(|net| net.name == name.text) {
            let message = format!(
                "The net {} is already declared on line {}. List all its pins on one line.",
                name.text, earlier.line
            );
            return Err(self.error(name.column, message));
        }
        if self.nets.len() == MAX_NETS {
            let message = format!("A circuit can have at most {MAX_NETS} nets.");
            return Err(self.error(keyword.column, message));
        }
        if pins.is_empty() {
            return Err(self.missing(*name, "the pins it joins, such as R1.2"));
        }
        let mut refs = Vec::with_capacity(pins.len());
        for token in pins {
            let Some((reference, pin)) = token.text.split_once('.') else {
                let message = format!(
                    "\"{}\" is not a pin. Write <reference>.<pin>, such as R1.2.",
                    token.text
                );
                return Err(self.error(token.column, message));
            };
            if reference.is_empty() || pin.is_empty() {
                let message = format!("\"{}\" needs a reference and a pin.", token.text);
                return Err(self.error(token.column, message));
            }
            refs.push(PinRef {
                line: self.line,
                column: token.column,
                reference: reference.to_owned(),
                pin: pin.to_owned(),
            });
        }
        self.nets.push(Net {
            line: self.line,
            name: name.text.to_owned(),
            pins: refs,
        });
        Ok(())
    }

    /// `analysis op` or `analysis tran <step> <stop>`.
    fn analysis(&mut self, keyword: Token<'_>, rest: &[Token<'_>]) -> Result<(), DslError> {
        if let Some((line, _)) = self.analysis {
            let message = format!("The analysis is already set on line {line}.");
            return Err(self.error(keyword.column, message));
        }
        let analysis = match rest {
            [kind] if kind.text.eq_ignore_ascii_case("op") => Analysis::OperatingPoint,
            [kind, step, stop] if kind.text.eq_ignore_ascii_case("tran") => {
                let step_value = self.positive(*step, "time step")?;
                let stop_value = self.positive(*stop, "stop time")?;
                if stop_value <= step_value {
                    let message = "The stop time must be longer than the time step.";
                    return Err(self.error(stop.column, message));
                }
                if stop_value / step_value > MAX_TRANSIENT_POINTS {
                    let message = "That is over a million time steps. Use a longer step.";
                    return Err(self.error(step.column, message));
                }
                Analysis::Transient {
                    step: step_value,
                    stop: stop_value,
                }
            }
            _ => {
                let message = "Write analysis op, or analysis tran <step> <stop>.";
                return Err(self.error(keyword.column, message));
            }
        };
        self.analysis = Some((self.line, analysis));
        Ok(())
    }

    /// `assert [statistic] V(<net>)|I(<reference>) [at <time>] <~|>=|<=> <value> [tol <t>]`.
    fn assertion(
        &mut self,
        code: &str,
        keyword: Token<'_>,
        rest: &[Token<'_>],
    ) -> Result<(), DslError> {
        if self.assertions.len() == MAX_ASSERTIONS {
            let message = format!("A circuit can have at most {MAX_ASSERTIONS} assertions.");
            return Err(self.error(keyword.column, message));
        }
        let usage = "Write assert [final|min|max|avg|rms|pp] V(<net>) or I(<source>) \
                     [at <time>], then ~, >=, or <=, a value, and for ~ a tol.";
        let (statistic, rest) = match rest.split_first() {
            Some((word, tail)) => match statistic(word.text) {
                Some(statistic) => (Some(statistic), tail),
                None => (None, rest),
            },
            None => return Err(self.error(keyword.column, usage)),
        };
        let Some((probe_token, rest)) = rest.split_first() else {
            return Err(self.error(keyword.column, usage));
        };
        let Some(probe) = probe(probe_token.text) else {
            let message = format!(
                "\"{}\" is not a measurement. Use V(<net>) or I(<voltage source>).",
                probe_token.text
            );
            return Err(self.error(probe_token.column, message));
        };
        let (statistic, rest) = match rest {
            [word, time, tail @ ..] if word.text.eq_ignore_ascii_case("at") => {
                if statistic.is_some() {
                    let message = "Use either a statistic or at <time>, not both.";
                    return Err(self.error(word.column, message));
                }
                let at = self.number(*time)?;
                if at < 0.0 {
                    return Err(self.error(time.column, "The time can't be negative."));
                }
                (Statistic::At(at), tail)
            }
            _ => (statistic.unwrap_or(Statistic::Final), rest),
        };
        let comparison = match rest {
            [op, target, word, tolerance]
                if op.text == "~" && word.text.eq_ignore_ascii_case("tol") =>
            {
                let target = self.number(*target)?;
                let tolerance_value = self.number(*tolerance)?;
                if tolerance_value <= 0.0 {
                    let message = "The tolerance must be above zero.";
                    return Err(self.error(tolerance.column, message));
                }
                Comparison::Near {
                    target,
                    tolerance: tolerance_value,
                }
            }
            [op, target] if op.text == ">=" => Comparison::AtLeast(self.number(*target)?),
            [op, target] if op.text == "<=" => Comparison::AtMost(self.number(*target)?),
            [op, ..] if op.text == "~" => {
                let message = "~ needs a tolerance: ~ <value> tol <tolerance>.";
                return Err(self.error(op.column, message));
            }
            [op, ..] => return Err(self.error(op.column, usage)),
            [] => return Err(self.missing(*probe_token, "~, >=, or <=")),
        };
        let start = keyword.column + keyword.text.chars().count();
        let text: String = code.chars().skip(start - 1).collect();
        self.assertions.push(Assertion {
            line: self.line,
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            probe,
            statistic,
            comparison,
        });
        Ok(())
    }

    /// Checks what spans lines, then returns the program.
    fn finish(self) -> Result<Program, DslError> {
        let last = self.line.max(1);
        let at_end = |message: &str| DslError {
            line: last,
            column: 1,
            message: message.to_owned(),
        };
        if self.parts.is_empty() {
            return Err(at_end(
                "The circuit has no parts. Declare them with part lines.",
            ));
        }
        let Some((_, analysis)) = self.analysis else {
            return Err(at_end(
                "The circuit has no analysis. Add analysis op or analysis tran <step> <stop>.",
            ));
        };
        if self.assertions.is_empty() {
            return Err(at_end(
                "The circuit has no assertions. Add at least one assert line so it can be \
                 checked.",
            ));
        }
        let mut used: HashMap<(String, String), &str> = HashMap::new();
        for net in &self.nets {
            for pin in &net.pins {
                let Some(part) = find_part(&self.parts, &pin.reference) else {
                    return Err(DslError {
                        line: pin.line,
                        column: pin.column,
                        message: format!("{} is not a declared part.", pin.reference),
                    });
                };
                let key = (part.reference.clone(), pin.pin.clone());
                if let Some(earlier) = used.insert(key, &net.name) {
                    return Err(DslError {
                        line: pin.line,
                        column: pin.column,
                        message: format!(
                            "{pin} is already on the net {earlier}. A pin joins one net."
                        ),
                    });
                }
            }
        }
        let names: HashSet<&str> = self.nets.iter().map(|net| net.name.as_str()).collect();
        for assertion in &self.assertions {
            let at_line = |message: &str| DslError {
                line: assertion.line,
                column: 1,
                message: message.to_owned(),
            };
            match &assertion.probe {
                Probe::Voltage(net) if net != "GND" && !names.contains(net.as_str()) => {
                    return Err(at_line(&format!("{net} is not a declared net.")));
                }
                Probe::Current(reference) => match find_part(&self.parts, reference) {
                    Some(part) if matches!(part.kind, PartKind::VoltageSource(_)) => {}
                    Some(_) => {
                        return Err(at_line(&format!(
                            "I({reference}) needs a voltage source; the simulator reports \
                             current only through V parts."
                        )));
                    }
                    None => {
                        return Err(at_line(&format!("{reference} is not a declared part.")));
                    }
                },
                Probe::Voltage(_) => {}
            }
            let timed = !matches!(assertion.statistic, Statistic::Final);
            if analysis == Analysis::OperatingPoint && timed {
                return Err(at_line(ONE_VALUE));
            }
            let late = match (assertion.statistic, analysis) {
                (Statistic::At(at), Analysis::Transient { stop, .. }) => at > stop,
                _ => false,
            };
            if late {
                return Err(at_line("The time is after the analysis stops."));
            }
        }
        Ok(Program {
            parts: self.parts,
            nets: self.nets,
            analysis,
            assertions: self.assertions,
        })
    }
}

/// The part in `parts` with `reference`, ignoring case.
fn find_part<'a>(parts: &'a [Part], reference: &str) -> Option<&'a Part> {
    parts
        .iter()
        .find(|part| part.reference.eq_ignore_ascii_case(reference))
}

/// The statistic a word names, if any.
fn statistic(word: &str) -> Option<Statistic> {
    match word.to_ascii_lowercase().as_str() {
        "final" => Some(Statistic::Final),
        "min" => Some(Statistic::Min),
        "max" => Some(Statistic::Max),
        "avg" => Some(Statistic::Average),
        "rms" => Some(Statistic::Rms),
        "pp" => Some(Statistic::PeakToPeak),
        _ => None,
    }
}

/// The probe `V(<net>)` or `I(<reference>)` names, if `text` is one.
fn probe(text: &str) -> Option<Probe> {
    let (kind, inner) = text.split_once('(')?;
    let inner = inner.strip_suffix(')')?;
    if inner.is_empty() || inner.contains(['(', ')']) {
        return None;
    }
    match kind {
        "V" | "v" => Some(Probe::Voltage(inner.to_owned())),
        "I" | "i" => Some(Probe::Current(inner.to_owned())),
        _ => None,
    }
}

/// Errors unless `text` is letters followed by a number, such as `R1` or `SW12`.
fn check_reference(text: &str) -> Result<(), String> {
    let letters = text.chars().take_while(char::is_ascii_alphabetic).count();
    let digits = &text[letters..];
    let valid = (1..=8).contains(&letters)
        && (1..=4).contains(&digits.len())
        && digits.chars().all(|c| c.is_ascii_digit())
        && !digits.starts_with('0');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "\"{text}\" is not a reference. Use letters then a number, such as R1 or C12."
        ))
    }
}

/// Errors unless `text` can name a net: at most [`MAX_NET_CHARS`] letters, digits, and
/// `_ + - .`, and not `0`, which is how SPICE names ground.
fn check_net_name(text: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "_+-.".contains(c);
    if text.chars().count() > MAX_NET_CHARS {
        return Err(format!(
            "A net name can be at most {MAX_NET_CHARS} characters."
        ));
    }
    if text == "0" {
        return Err("Name the ground net GND, not 0.".to_owned());
    }
    if !text.chars().all(allowed) {
        return Err(format!(
            "\"{text}\" is not a net name. Use letters, digits, and _ + - . only."
        ));
    }
    Ok(())
}

/// The library and symbol of a `<lib>:<name>` part type.
fn split_lib_id(text: &str) -> Option<(&str, &str)> {
    let (lib, name) = text.split_once(':')?;
    let valid = |part: &str| !part.is_empty() && !part.contains([':', '"', '(', ')']);
    (valid(lib) && valid(name)).then_some((lib, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIVIDER: &str = "\
# A 5 V to 2.5 V divider.
part V1 V dc 5
part R1 R 10k
part R2 R 10k
net VIN V1.1 R1.1
net OUT R1.2 R2.1
net GND V1.2 R2.2
analysis op
assert V(OUT) ~ 2.5 tol 0.05
";

    /// `DIVIDER` with `from` replaced by `to`.
    fn divider_with(from: &str, to: &str) -> String {
        assert!(DIVIDER.contains(from), "{from}");
        DIVIDER.replace(from, to)
    }

    /// Asserts that `text` fails at `line` and `column` with a message containing `part`.
    fn fails_at(text: &str, line: usize, column: usize, part: &str) {
        let error = parse(text).unwrap_err();
        assert_eq!((error.line, error.column), (line, column), "{error}");
        assert!(error.message.contains(part), "{error}");
    }

    /// Asserts that `DIVIDER` with `from` replaced by `to` fails at `line` and `column`
    /// with a message containing `part`.
    fn edit_fails_at(from: &str, to: &str, (line, column): (usize, usize), part: &str) {
        fails_at(&divider_with(from, to), line, column, part);
    }

    #[test]
    fn a_valid_divider_parses_into_parts_nets_and_an_assertion() {
        let program = parse(DIVIDER).unwrap();
        assert_eq!(program.parts.len(), 3);
        let source = &program.parts[0];
        assert_eq!(source.reference, "V1");
        assert_eq!(source.line, 2);
        assert_eq!(source.value, "dc 5");
        let PartKind::VoltageSource(Source { waveform, ac }) = &source.kind else {
            panic!("expected a voltage source");
        };
        assert_eq!(*waveform, Waveform::Dc(5.0));
        assert_eq!(*ac, None);
        assert_eq!(program.parts[1].kind, PartKind::Resistor(10e3));
        assert_eq!(program.nets.len(), 3);
        let out = &program.nets[1];
        assert_eq!(out.name, "OUT");
        assert_eq!(out.pins[1].to_string(), "R2.1");
        assert_eq!(out.pins[1].column, 14);
        assert_eq!(program.analysis, Analysis::OperatingPoint);
        let assertion = &program.assertions[0];
        assert_eq!(assertion.text, "V(OUT) ~ 2.5 tol 0.05");
        assert_eq!(assertion.probe, Probe::Voltage("OUT".to_owned()));
        assert_eq!(assertion.statistic, Statistic::Final);
        let near = Comparison::Near {
            target: 2.5,
            tolerance: 0.05,
        };
        assert_eq!(assertion.comparison, near);
        assert!(near.passes(2.46) && !near.passes(2.56));
    }

    #[test]
    fn transient_sources_and_statistics_parse() {
        let text = "\
part V1 V sin 0 1 1k ac 1
part V2 V pulse 0 5 1u 1n 1n 0.5m 1m
part U1 Device:LED red
part R1 R 1k
part C1 C 100n
net IN V1.1 R1.1
net OUT R1.2 C1.1
net GND V1.2 C1.2 V2.2
net DRIVE V2.1 U1.A
analysis tran 10u 5m
assert max V(OUT) <= 1
assert V(OUT) at 2.5m >= -1
assert rms I(V1) >= 0
";
        let program = parse(text).unwrap();
        let PartKind::VoltageSource(sine) = &program.parts[0].kind else {
            panic!("expected a voltage source");
        };
        let expected = Waveform::Sin {
            offset: 0.0,
            amplitude: 1.0,
            frequency: 1e3,
        };
        assert_eq!(sine.waveform, expected);
        assert_eq!(sine.ac, Some(1.0));
        let PartKind::VoltageSource(pulse) = &program.parts[1].kind else {
            panic!("expected a voltage source");
        };
        let levels = vec![0.0, 5.0, 1e-6, 1e-9, 1e-9, 5e-4, 1e-3];
        assert_eq!(pulse.waveform, Waveform::Pulse(levels));
        let library = PartKind::Symbol {
            lib: "Device".to_owned(),
            name: "LED".to_owned(),
        };
        assert_eq!(program.parts[2].kind, library);
        assert_eq!(program.parts[2].value, "red");
        let transient = Analysis::Transient {
            step: 1e-5,
            stop: 5e-3,
        };
        assert_eq!(program.analysis, transient);
        assert_eq!(program.assertions[0].statistic, Statistic::Max);
        assert_eq!(program.assertions[0].comparison, Comparison::AtMost(1.0));
        assert_eq!(program.assertions[1].statistic, Statistic::At(2.5e-3));
        let current = Probe::Current("V1".to_owned());
        assert_eq!(program.assertions[2].probe, current);
        assert_eq!(program.part("v1").unwrap().reference, "V1");
    }

    #[test]
    fn syntax_errors_name_their_line_and_column() {
        edit_fails_at("part R2", "parts R2", (4, 1), "not a statement");
        edit_fails_at("R1 R 10k", "R1 R ten", (3, 11), "not a valid");
        let value = parse(&divider_with("R1 R 10k", "R1 R ten"));
        let text = value.unwrap_err().to_string();
        assert_eq!(text, "line 3, column 11: \"ten\" is not a valid value.");
        edit_fails_at("R2.1\n", "R2\n", (6, 14), "is not a pin");
        edit_fails_at(" tol 0.05", "", (9, 15), "needs a tolerance");
        edit_fails_at("part R2", "part R02", (4, 6), "is not a reference");
        edit_fails_at("net GND", "net 0", (7, 5), "GND");
        edit_fails_at("dc 5", "dc", (2, 11), "one level");
        edit_fails_at("dc 5", "square 5", (2, 11), "not a source waveform");
        edit_fails_at("R2 R 10k", "R2 Q 10k", (4, 9), "not a part type");
        edit_fails_at("analysis op", "analysis tran 1m 1u", (8, 18), "stop time");
        fails_at("part", 1, 5, "Expected a reference");
    }

    #[test]
    fn errors_spanning_lines_point_at_the_use() {
        edit_fails_at("R2.1\n", "R3.1\n", (6, 14), "R3 is not a declared part.");
        edit_fails_at("R2.1\n", "R1.1\n", (6, 14), "already on the net VIN");
        edit_fails_at("part R2", "part R1", (4, 6), "already declared on line 3");
        edit_fails_at("V(OUT)", "V(NOPE)", (9, 1), "NOPE is not a declared net.");
        edit_fails_at("V(OUT)", "I(R1)", (9, 1), "needs a voltage source");
        edit_fails_at("assert V", "assert max V", (9, 1), "one value");
        edit_fails_at("assert V(OUT) ~ 2.5 tol 0.05", "", (9, 1), "no assertions");
        edit_fails_at("analysis op", "", (9, 1), "no analysis");
    }

    #[test]
    fn the_circuit_is_read_from_a_fenced_block() {
        let tagged = "Here it is:\n```text\nnot this\n```\n```tron\npart R1 R 1k\n```\nDone.";
        assert_eq!(extract(tagged), "part R1 R 1k\n");
        let plain = "Sure.\n```\npart R1 R 1k\n```";
        assert_eq!(extract(plain), "part R1 R 1k\n");
        let open = "```tron\npart R1 R 1k\n";
        assert_eq!(extract(open), "part R1 R 1k\n");
        assert_eq!(extract("part R1 R 1k"), "part R1 R 1k");
    }
}
