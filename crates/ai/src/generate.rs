//! Circuit generation: the model writes a circuit in the language of [`crate::dsl`], and
//! Tron compiles it, checks its electrical rules, and simulates it against its assertions.
//! A failed attempt goes back to the model with what failed, until a circuit passes or the
//! attempts run out. Only a circuit that passes everything is returned.

use std::collections::HashSet;

use tokio_util::sync::CancellationToken;
use tron_core::{CoreError, Project};
use tron_sim::EngineError;
use uuid::Uuid;

use crate::check::{self, AssertionResult, Simulated, Simulator};
use crate::circuit::{Circuit, CompileError, PartLibrary, compile};
use crate::client::{ChatRequest, Client, Message};
use crate::dsl;
use crate::error::AiError;

/// How many attempts a generation makes unless the user sets another number.
pub const DEFAULT_ATTEMPTS: u32 = 3;
/// The most attempts a generation may make.
pub const MAX_ATTEMPTS: u32 = 10;
/// The longest prompt accepted, in characters.
pub const MAX_PROMPT_CHARS: usize = 4000;
/// How much of a failure log goes back to the model, in characters.
const MAX_LOG_CHARS: usize = 6000;

/// What the model is told about the circuit language.
const SYSTEM_PROMPT: &str = "\
You design electronic circuits for Tron, a schematic editor. Reply with one circuit in a \
```tron fenced block, written in the language below, and nothing else that matters: only \
the block is read.

Statements, one per line. # starts a comment.
  part <ref> <type> <value...>
    <ref> is letters then a number, such as R1, C2, V1, U1.
    <type> is R, C, or L with one value (10k, 100n, 4.7u), or V or I (an independent \
voltage or current source) with a waveform:
      dc <level>
      sin <offset> <amplitude> <frequency>
      pulse <v1> <v2> [<delay> <rise> <fall> <width> <period>]
    optionally followed by ac <magnitude>.
    <type> can also be a KiCad library symbol as <lib>:<name>, such as Device:LED, with \
free text as its value. Only R, C, L, V, and I parts simulate, and every circuit is \
simulated, so use those unless the request needs another part.
  net <name> <ref>.<pin> <ref>.<pin> ...
    Joins pins. Pins are named by number (R1.1) or by pin name (U1.IN). List every pin \
of a net on one line. Name ground GND. A net named after a KiCad power symbol, such as \
GND, +5V, or VCC, gets that symbol. A net named like a label or power symbol in the open \
design connects to it.
  analysis op
  analysis tran <step> <stop>
    One analysis: the DC operating point, or a transient from 0 to <stop>.
  assert [final|min|max|avg|rms|pp] V(<net>) [at <time>] ~ <value> tol <tolerance>
  assert ... >= <value>
  assert ... <= <value>
    Checks a result. V(<net>) is the net's voltage to ground; I(<ref>) is the current \
into the + pin (pin 1) of voltage source <ref>, so a source delivering power reads \
negative. An operating point has one value, so use no statistic and no at there. Write \
at least one assertion that proves the circuit does what was asked.

Values use SPICE suffixes: f p n u m k meg g t, such as 1.5k or 100n.
Source pin 1 is +, pin 2 is -. Resistor, capacitor, and inductor pins are 1 and 2.
Leave unused pins out; they get no-connect flags.

Example, a 5 V to 2.5 V divider:
```tron
part V1 V dc 5
part R1 R 10k
part R2 R 10k
net VIN V1.1 R1.1
net OUT R1.2 R2.1
net GND V1.2 R2.2
analysis op
assert V(OUT) ~ 2.5 tol 0.05
```";

/// The stage an attempt is in, or how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Requesting,
    Compiling,
    CheckingErc,
    Simulating,
    Failed,
    Passed,
}

/// One finished attempt and its log: what failed, or the results that passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    pub number: u32,
    /// [`Phase::Passed`], or the stage that failed.
    pub phase: Phase,
    pub log: String,
}

/// A step of a generation, as it is reported while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress<'a> {
    pub attempt: u32,
    pub max_attempts: u32,
    pub phase: Phase,
    pub message: &'a str,
}

/// What the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request<'a> {
    pub model: &'a str,
    pub prompt: &'a str,
    /// The open design, as [`crate::describe`] writes it.
    pub design: &'a str,
    /// Clamped to `1..=MAX_ATTEMPTS`.
    pub max_attempts: u32,
}

/// A circuit that passed every check.
#[derive(Debug, Clone)]
pub struct Generated {
    pub circuit: Circuit,
    /// The circuit on its own, as it was simulated, for a preview.
    pub preview: Project,
    pub results: Vec<AssertionResult>,
    /// Every attempt, the passing one last.
    pub attempts: Vec<Attempt>,
}

/// Why a generation returned no circuit.
#[derive(Debug)]
pub enum GenerateError<E> {
    /// The request failed or was cancelled.
    Ai(AiError),
    /// The component library could not be read.
    Library(E),
    /// ngspice could not run.
    Engine(EngineError),
    /// The open design could not be checked.
    Core(CoreError),
    /// No attempt passed. The last one is last.
    Exhausted(Vec<Attempt>),
}

/// How one attempt's checks ended.
enum Outcome {
    /// The circuit passed; its log lists the results.
    Passed(Box<(Generated, String)>),
    Failed(Phase, String),
}

/// What a generation works with: the endpoint, the open design, the library its parts
/// come from, and the simulator that checks them.
pub struct Generator<'a, L> {
    pub client: &'a Client,
    pub base: &'a Project,
    pub library: &'a mut L,
    pub simulator: &'a Simulator,
}

impl<L: PartLibrary> Generator<'_, L> {
    /// Asks for a circuit and checks each reply, sending failures back, until one passes
    /// or `request.max_attempts` have failed. `progress` hears each step. `fresh` makes the
    /// UUIDs of the checked copies.
    pub async fn generate(
        &mut self,
        request: &Request<'_>,
        fresh: &mut impl FnMut() -> Uuid,
        cancel: &CancellationToken,
        mut progress: impl FnMut(Progress<'_>),
    ) -> Result<Generated, GenerateError<L::Error>> {
        let max_attempts = request.max_attempts.clamp(1, MAX_ATTEMPTS);
        let known = check::base_errors(self.base).map_err(GenerateError::Core)?;
        let mut messages = vec![
            Message::system(SYSTEM_PROMPT),
            Message::user(first_message(request)),
        ];
        let mut attempts = Vec::new();
        for number in 1..=max_attempts {
            let mut report = |phase: Phase, message: &str| {
                progress(Progress {
                    attempt: number,
                    max_attempts,
                    phase,
                    message,
                });
            };
            report(Phase::Requesting, "Asking the model for a circuit.");
            let chat = ChatRequest {
                model: request.model.to_owned(),
                messages: messages.clone(),
                response_format: None,
            };
            let reply = self.client.complete(&chat, cancel).await;
            let reply = reply.map_err(GenerateError::Ai)?;
            let outcome = self
                .check(&reply, &known, fresh, cancel, &mut report)
                .await?;
            match outcome {
                Outcome::Passed(passed) => {
                    let (mut generated, log) = *passed;
                    report(Phase::Passed, "The circuit passed every check.");
                    attempts.push(Attempt {
                        number,
                        phase: Phase::Passed,
                        log,
                    });
                    generated.attempts = attempts;
                    return Ok(generated);
                }
                Outcome::Failed(phase, log) => {
                    let log = clip(&log);
                    report(Phase::Failed, &log);
                    messages.push(Message::assistant(reply));
                    messages.push(Message::user(retry_message(&log)));
                    attempts.push(Attempt { number, phase, log });
                }
            }
        }
        Err(GenerateError::Exhausted(attempts))
    }

    /// Compiles `reply`, checks the electrical rules of the design with it merged in, and
    /// simulates it on its own. `known` holds the ids of the design's own ERC errors.
    async fn check(
        &mut self,
        reply: &str,
        known: &HashSet<String>,
        fresh: &mut impl FnMut() -> Uuid,
        cancel: &CancellationToken,
        report: &mut impl FnMut(Phase, &str),
    ) -> Result<Outcome, GenerateError<L::Error>> {
        report(Phase::Compiling, "Compiling the circuit.");
        let program = match dsl::parse(dsl::extract(reply)) {
            Ok(program) => program,
            Err(error) => {
                let log = format!("The circuit could not be read: {error}");
                return Ok(Outcome::Failed(Phase::Compiling, log));
            }
        };
        let circuit = match compile(&program, self.base.schematic(), &mut *self.library) {
            Ok(circuit) => circuit,
            Err(CompileError::Rejected(problems)) => {
                let log = listed("The circuit could not be built:", &problems);
                return Ok(Outcome::Failed(Phase::Compiling, log));
            }
            Err(CompileError::Library(error)) => return Err(GenerateError::Library(error)),
        };
        cancelled(cancel)?;

        report(Phase::CheckingErc, "Checking the electrical rules.");
        let problems = match check::erc_problems(self.base, known, &circuit, fresh) {
            Ok(problems) => problems,
            Err(error) => {
                let log = format!("The circuit could not be added to the schematic: {error}");
                return Ok(Outcome::Failed(Phase::CheckingErc, log));
            }
        };
        if !problems.is_empty() {
            let log = listed("The electrical rules check found new errors:", &problems);
            return Ok(Outcome::Failed(Phase::CheckingErc, log));
        }
        cancelled(cancel)?;

        report(Phase::Simulating, "Simulating the circuit.");
        let preview = match check::standalone(self.base, &circuit, fresh) {
            Ok(preview) => preview,
            Err(error) => {
                let log = format!("The circuit could not be laid out: {error}");
                return Ok(Outcome::Failed(Phase::Simulating, log));
            }
        };
        let simulated = check::simulate(&program, &circuit, &preview, self.simulator, cancel);
        let results = match simulated.await {
            Ok(Simulated::Measured(results)) => results,
            Ok(Simulated::Failed(reason)) => return Ok(Outcome::Failed(Phase::Simulating, reason)),
            Err(EngineError::Cancelled) => return Err(GenerateError::Ai(AiError::Cancelled)),
            Err(error) => return Err(GenerateError::Engine(error)),
        };
        let lines: Vec<String> = results.iter().map(result_line).collect();
        if results.iter().any(|result| !result.passed) {
            let log = listed("The simulation results fail assertions:", &lines);
            return Ok(Outcome::Failed(Phase::Simulating, log));
        }
        let mut log = listed("No new ERC errors, and every assertion held:", &lines);
        for (written, placed) in &circuit.renamed {
            log.push('\n');
            log.push_str(&renamed_note(written, placed));
        }
        let generated = Generated {
            circuit,
            preview,
            results,
            attempts: Vec::new(),
        };
        Ok(Outcome::Passed(Box::new((generated, log))))
    }
}

/// The first user message: the request and the design it is merged into.
fn first_message(request: &Request<'_>) -> String {
    let prompt: String = request.prompt.chars().take(MAX_PROMPT_CHARS).collect();
    format!(
        "Design this circuit:\n{prompt}\n\nIt is merged into the open design below. A net \
         named like one of the design's labels or power symbols connects to it.\n\n{}",
        request.design
    )
}

/// The message that sends a failed attempt back.
fn retry_message(log: &str) -> String {
    format!(
        "That circuit failed its checks:\n{log}\n\nFix every problem and reply with the whole \
         corrected circuit in one ```tron block."
    )
}

/// The note that a part was renumbered because the design already used its reference.
fn renamed_note(written: &str, placed: &str) -> String {
    format!("{written} is placed as {placed}, since the design already has a {written}.")
}

/// `heading` followed by each of `lines` as a list item.
fn listed(heading: &str, lines: &[String]) -> String {
    let mut text = heading.to_owned();
    for line in lines {
        text.push_str("\n- ");
        text.push_str(line);
    }
    text
}

/// One assertion result for a log: `PASS V(OUT) ~ 2.5 tol 0.05 (measured 2.5 V)`.
fn result_line(result: &AssertionResult) -> String {
    let verdict = if result.passed { "PASS" } else { "FAIL" };
    let measured = number(result.measured);
    format!(
        "{verdict} {} (measured {measured} {})",
        result.text, result.unit
    )
}

/// A measured value with enough digits to compare against a tolerance.
fn number(value: f64) -> String {
    let magnitude = value.abs();
    if magnitude == 0.0 || (1e-3..1e6).contains(&magnitude) {
        let text = format!("{value:.6}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        text.to_owned()
    } else {
        format!("{value:.4e}")
    }
}

/// `log` cut to [`MAX_LOG_CHARS`].
fn clip(log: &str) -> String {
    if log.chars().count() <= MAX_LOG_CHARS {
        return log.to_owned();
    }
    let mut text: String = log.chars().take(MAX_LOG_CHARS).collect();
    text.push_str("\n(The rest of the log was cut.)");
    text
}

/// Errors when the user cancelled.
fn cancelled<E>(cancel: &CancellationToken) -> Result<(), GenerateError<E>> {
    if cancel.is_cancelled() {
        Err(GenerateError::Ai(AiError::Cancelled))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_values_read_plainly() {
        assert_eq!(number(2.5), "2.5");
        assert_eq!(number(-3.0e-4), "-3.0000e-4");
        assert_eq!(number(0.0), "0");
        assert_eq!(number(1234.5), "1234.5");
    }

    #[test]
    fn long_logs_are_cut() {
        let long = "x".repeat(MAX_LOG_CHARS + 10);
        let cut = clip(&long);
        assert!(cut.starts_with(&"x".repeat(MAX_LOG_CHARS)));
        assert!(cut.ends_with("(The rest of the log was cut.)"));
        assert_eq!(clip("short"), "short");
    }

    #[test]
    fn the_first_message_carries_the_prompt_and_the_design() {
        let request = Request {
            model: "m",
            prompt: "A 1 kHz low-pass filter.",
            design: "Project: amp",
            max_attempts: 3,
        };
        let message = first_message(&request);
        assert!(message.starts_with("Design this circuit:\nA 1 kHz low-pass filter."));
        assert!(message.ends_with("Project: amp"));
        assert!(SYSTEM_PROMPT.contains("```tron"));
    }
}
