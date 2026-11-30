//! Specctra session (`.ses`) reading: the routes freerouting returns for a design.
//!
//! Only the `routes` scope matters: the vias of `library_out`, and the wires and vias of
//! each net in `network_out`. Placement and pin swaps are ignored, since every footprint
//! was exported as fixed. Numbers are exact decimals in units of the session's
//! resolution; they are rounded to the nanometer, and the Y axis is turned back down.

use std::fmt;

use tron_core::{Nm, Point};

/// The largest session file read, in bytes.
pub const MAX_SESSION_BYTES: usize = 256 * 1024 * 1024;
/// How deeply scopes may nest.
const MAX_DEPTH: usize = 64;
/// The most digits of a number's whole part.
const MAX_WHOLE_DIGITS: usize = 12;
/// The fraction digits kept before rounding to the nanometer.
const FRACTION_DIGITS: usize = 9;
/// Ten to the power of [`FRACTION_DIGITS`].
const FRACTION_SCALE: i128 = 1_000_000_000;

/// Why a session file couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SesError(pub String);

impl SesError {
    /// The error for `reason`, which completes "The autorouter's result couldn't be read:".
    fn new(reason: &str) -> SesError {
        SesError(reason.to_owned())
    }
}

impl fmt::Display for SesError {
    /// The reason, for the user.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "The autorouter's result couldn't be read: {}", self.0)
    }
}

impl std::error::Error for SesError {}

/// The routes of a session file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFile {
    /// The via padstacks the routes use.
    pub padstacks: Vec<SesPadstack>,
    /// The routed nets.
    pub nets: Vec<SesNet>,
}

/// A via padstack of `library_out`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SesPadstack {
    pub name: String,
    /// The largest circle's diameter, when its shapes are circles.
    pub diameter: Option<Nm>,
    /// The layers it has shapes on, as written.
    pub layers: Vec<String>,
}

/// The wires and vias of one net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SesNet {
    pub name: String,
    pub wires: Vec<SesWire>,
    pub vias: Vec<SesVia>,
}

/// A wire: a path of straight segments on one layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SesWire {
    pub layer: String,
    pub width: Nm,
    pub points: Vec<Point>,
}

/// A via of a net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SesVia {
    pub padstack: String,
    pub position: Point,
}

/// A parsed scope or word.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Atom(String),
    List(Vec<Node>),
}

impl Node {
    /// The word, when this is one.
    fn atom(&self) -> Option<&str> {
        match self {
            Node::Atom(text) => Some(text),
            Node::List(_) => None,
        }
    }

    /// The items, when this is a scope.
    fn items(&self) -> &[Node] {
        match self {
            Node::List(items) => items,
            Node::Atom(_) => &[],
        }
    }

    /// The scope's first word.
    fn head(&self) -> Option<&str> {
        self.items().first().and_then(Node::atom)
    }

    /// The scope's child scopes named `name`.
    fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.items()
            .iter()
            .filter(move |node| node.head() == Some(name))
    }

    /// The scope's first child scope named `name`.
    fn child(&self, name: &str) -> Option<&Node> {
        self.items().iter().find(|node| node.head() == Some(name))
    }
}

/// Splits `text` into scopes and words. A double quote right after `string_quote` is the
/// quote character itself, not the start of a string.
fn tree(text: &str) -> Result<Node, SesError> {
    let error = SesError::new;
    let mut stack: Vec<Vec<Node>> = Vec::new();
    let mut root = None;
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        match c {
            '(' => {
                if root.is_some() {
                    return Err(error("it has text after the session."));
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(error("its scopes nest too deeply."));
                }
                stack.push(Vec::new());
            }
            ')' => {
                let items = stack.pop().ok_or_else(|| error("a scope closes twice."))?;
                match stack.last_mut() {
                    Some(parent) => parent.push(Node::List(items)),
                    None => root = Some(Node::List(items)),
                }
            }
            c if c.is_whitespace() => {}
            _ => {
                let Some(scope) = stack.last_mut() else {
                    return Err(error("it isn't a session."));
                };
                let after_quote_rule = scope.len() == 1 && scope[0].atom() == Some("string_quote");
                let word = if c == '"' && !after_quote_rule {
                    let mut word = String::new();
                    loop {
                        match chars.next() {
                            Some((_, '"')) => break,
                            Some((_, c)) => word.push(c),
                            None => return Err(error("a name is never closed.")),
                        }
                    }
                    word
                } else {
                    let mut end = start + c.len_utf8();
                    while let Some(&(index, next)) = chars.peek() {
                        if next.is_whitespace() || next == '(' || next == ')' {
                            break;
                        }
                        end = index + next.len_utf8();
                        chars.next();
                    }
                    text[start..end].to_owned()
                };
                scope.push(Node::Atom(word));
            }
        }
    }
    if !stack.is_empty() {
        return Err(error("it ends before its scopes close."));
    }
    root.ok_or_else(|| error("it is empty."))
}

/// How session numbers become nanometers.
#[derive(Debug, Clone, Copy)]
struct Scale {
    /// Nanometers per unit.
    unit: i128,
    /// Steps per unit.
    resolution: i128,
}

impl Scale {
    /// The scale of a `(resolution UNIT N)` scope.
    fn of(node: &Node) -> Result<Scale, SesError> {
        let items = node.items();
        let unit = items.get(1).and_then(Node::atom).unwrap_or("");
        let unit = match unit.to_ascii_lowercase().as_str() {
            "um" => 1_000,
            "mm" => 1_000_000,
            "mil" => 25_400,
            "inch" => 25_400_000,
            _ => return Err(SesError::new("its unit isn't one Tron knows.")),
        };
        let resolution = items
            .get(2)
            .and_then(Node::atom)
            .and_then(|text| text.parse::<i128>().ok())
            .filter(|resolution| (1..=1_000_000).contains(resolution))
            .ok_or_else(|| SesError::new("its resolution isn't a positive whole number."))?;
        Ok(Scale { unit, resolution })
    }

    /// `text` in nanometers, rounded half away from zero.
    fn length(&self, text: &str) -> Result<Nm, SesError> {
        let bad = || SesError(format!("\"{text}\" isn't a number."));
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let decimal = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if (whole.is_empty() && fraction.is_empty())
            || whole.len() > MAX_WHOLE_DIGITS
            || !decimal(whole)
            || !decimal(fraction)
        {
            return Err(bad());
        }
        let mut mantissa: i128 = whole.parse().unwrap_or(0);
        let fraction = fraction.as_bytes();
        for index in 0..FRACTION_DIGITS {
            let digit = fraction.get(index).copied().unwrap_or(b'0') - b'0';
            mantissa = mantissa * 10 + i128::from(digit);
        }
        let round_up = fraction.get(FRACTION_DIGITS).copied().unwrap_or(b'0') >= b'5';
        if round_up {
            mantissa += 1;
        }
        let denominator = self.resolution * FRACTION_SCALE;
        let scaled = (mantissa * self.unit * 2 + denominator) / (2 * denominator);
        let nm = i64::try_from(scaled).map_err(|_| bad())?;
        Ok(Nm(if negative { -nm } else { nm }))
    }

    /// The point at `x` and `y`, with the Y axis turned back down.
    fn point(&self, x: &str, y: &str) -> Result<Point, SesError> {
        Ok(Point::new(self.length(x)?, Nm(-self.length(y)?.0)))
    }
}

/// Reads the routes of the session file `text`.
pub fn parse(text: &str) -> Result<SessionFile, SesError> {
    if text.len() > MAX_SESSION_BYTES {
        return Err(SesError::new("it is too large."));
    }
    let root = tree(text)?;
    if root.head() != Some("session") {
        return Err(SesError::new("it isn't a session."));
    }
    let routes = root
        .child("routes")
        .ok_or_else(|| SesError::new("it has no routes."))?;
    let scale = routes
        .child("resolution")
        .ok_or_else(|| SesError::new("its routes have no resolution."))
        .and_then(Scale::of)?;
    let padstacks = routes
        .children("library_out")
        .flat_map(|library| library.children("padstack"))
        .map(|padstack| read_padstack(padstack, scale))
        .collect::<Result<_, _>>()?;
    let nets = routes
        .children("network_out")
        .flat_map(|network| network.children("net"))
        .map(|net| read_net(net, scale))
        .collect::<Result<_, _>>()?;
    Ok(SessionFile { padstacks, nets })
}

/// The name a scope gives after its head.
fn name(node: &Node, what: &str) -> Result<String, SesError> {
    node.items()
        .get(1)
        .and_then(Node::atom)
        .map(str::to_owned)
        .ok_or_else(|| SesError(format!("a {what} has no name.")))
}

/// A `(padstack NAME (shape (circle LAYER DIAMETER ...)) ...)` scope.
fn read_padstack(node: &Node, scale: Scale) -> Result<SesPadstack, SesError> {
    let name = name(node, "via")?;
    let mut layers = Vec::new();
    let mut diameter: Option<Nm> = None;
    let mut circular = true;
    for shape in node.children("shape") {
        let Some(form) = shape.items().get(1) else {
            continue;
        };
        let items = form.items();
        if let Some(layer) = items.get(1).and_then(Node::atom) {
            layers.push(layer.to_owned());
        }
        match (form.head(), items.get(2).and_then(Node::atom)) {
            (Some("circle"), Some(size)) => {
                let size = scale.length(size)?;
                diameter = Some(diameter.map_or(size, |largest| largest.max(size)));
            }
            _ => circular = false,
        }
    }
    Ok(SesPadstack {
        name,
        diameter: diameter.filter(|_| circular),
        layers,
    })
}

/// A `(net NAME (wire (path ...)) (via NAME X Y) ...)` scope.
fn read_net(node: &Node, scale: Scale) -> Result<SesNet, SesError> {
    let name = name(node, "net")?;
    let mut wires = Vec::new();
    for path in node.children("wire").filter_map(|wire| wire.child("path")) {
        let words: Option<Vec<&str>> = path.items()[1..].iter().map(Node::atom).collect();
        let words = words.ok_or_else(|| SesError::new("a wire's path is malformed."))?;
        let [layer, width, coordinates @ ..] = words.as_slice() else {
            return Err(SesError::new("a wire has no layer or width."));
        };
        let (pairs, odd) = coordinates.as_chunks::<2>();
        if coordinates.len() < 4 || !odd.is_empty() {
            return Err(SesError::new("a wire's path has an odd point."));
        }
        let points = pairs
            .iter()
            .map(|&[x, y]| scale.point(x, y))
            .collect::<Result<_, _>>()?;
        wires.push(SesWire {
            layer: (*layer).to_owned(),
            width: scale.length(width)?,
            points,
        });
    }
    let mut vias = Vec::new();
    for via in node.children("via") {
        let items = via.items();
        let word = |index: usize| items.get(index).and_then(Node::atom);
        let (Some(padstack), Some(x), Some(y)) = (word(1), word(2), word(3)) else {
            return Err(SesError::new("a via has no padstack or position."));
        };
        vias.push(SesVia {
            padstack: padstack.to_owned(),
            position: scale.point(x, y)?,
        });
    }
    Ok(SesNet { name, wires, vias })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = r#"
(session "board.ses"
  (base_design "board.dsn")
  (placement
    (resolution um 10)
    (component Image1
      (place R1 0 0 front 0)))
  (was_is)
  (routes
    (resolution um 10)
    (parser
      (host_cad "Tron")
      (host_version "0.1.0")
      (string_quote ")
      (space_in_quoted_tokens on))
    (library_out
      (padstack "Via[0-1]_800:400_um"
        (shape (circle F.Cu 8000 0 0))
        (shape (circle B.Cu 8000 0 0))
        (attach off)))
    (network_out
      (net "/OUT A"
        (wire
          (path F.Cu 2500
            100000 -50000
            125000.500000000000000000000000 -50000))
        (wire
          (path B.Cu 2500
            0 0
            0 -10000)
          (type protect))
        (via "Via[0-1]_800:400_um" 125000 -50000))
      (net GND
        (wire (polygon F.Cu 0 0 0 10 0 10 10))))))
"#;

    #[test]
    fn routes_become_nanometers_with_y_down() {
        let session = parse(SESSION).unwrap();
        assert_eq!(
            session.padstacks,
            [SesPadstack {
                name: "Via[0-1]_800:400_um".to_owned(),
                diameter: Some(Nm(800_000)),
                layers: vec!["F.Cu".to_owned(), "B.Cu".to_owned()],
            }]
        );
        let net = &session.nets[0];
        assert_eq!(net.name, "/OUT A");
        assert_eq!(net.wires.len(), 2);
        assert_eq!(net.wires[0].layer, "F.Cu");
        assert_eq!(net.wires[0].width, Nm(250_000));
        assert_eq!(
            net.wires[0].points,
            [
                Point::new(Nm(10_000_000), Nm(5_000_000)),
                Point::new(Nm(12_500_050), Nm(5_000_000)),
            ]
        );
        assert_eq!(
            net.vias,
            [SesVia {
                padstack: "Via[0-1]_800:400_um".to_owned(),
                position: Point::new(Nm(12_500_000), Nm(5_000_000)),
            }]
        );
        assert_eq!(session.nets[1].name, "GND");
        assert!(session.nets[1].wires.is_empty());
    }

    #[test]
    fn numbers_round_to_the_nanometer() {
        let scale = Scale {
            unit: 1_000,
            resolution: 10,
        };
        assert_eq!(scale.length("1").unwrap(), Nm(100));
        assert_eq!(scale.length("-1").unwrap(), Nm(-100));
        assert_eq!(scale.length("0.004").unwrap(), Nm(0));
        assert_eq!(scale.length("0.005").unwrap(), Nm(1));
        assert_eq!(scale.length("-0.005").unwrap(), Nm(-1));
        assert_eq!(scale.length("3.33333333333333333333").unwrap(), Nm(333));
        assert_eq!(scale.length(".5").unwrap(), Nm(50));
        for bad in ["", "-", ".", "1e3", "1.2.3", "0x10", "1234567890123"] {
            assert!(scale.length(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn malformed_sessions_fail() {
        for bad in [
            "",
            "(session",
            "(session))",
            "(pcb (routes (resolution um 10)))",
            "(session (routes))",
            "(session (routes (resolution parsec 10)))",
            "(session (routes (resolution um 10) (network_out (net \"A))))",
            "(session (routes (resolution um 10) (network_out (net A (wire (path L 1 0 0 1))))))",
            "(session (routes (resolution um 10) (network_out (net A (via V 1)))))",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        let deep = format!("{}{}", "(".repeat(MAX_DEPTH + 1), ")".repeat(MAX_DEPTH + 1));
        assert!(parse(&deep).is_err());
    }
}
