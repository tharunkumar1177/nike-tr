//! The checks a compiled circuit must pass before it is offered: the electrical rules on
//! the design with the circuit merged in, then a simulation of the circuit on its own
//! against the program's assertions. ngspice runs on its own thread, so a long analysis
//! never blocks the caller, and a cancel stops only the run this module started.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tron_core::{CoreError, Project, Session, Severity};
use tron_sim::{Converged, Deck, Engine, EngineError, GROUND, Plot, Transient};
use uuid::Uuid;

use crate::circuit::{Circuit, apply};
use crate::dsl::{Analysis, Assertion, Probe, Program, Statistic};

/// The most rule violations one check reports, so the log stays readable.
const MAX_VIOLATIONS: usize = 20;

/// Where ngspice and its code models are, as the simulation panel loads them. Both must
/// match what the rest of the app uses, since ngspice loads once per process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Simulator {
    pub ngspice: PathBuf,
    pub code_models: Option<PathBuf>,
}

/// One assertion and what the simulation measured for it.
#[derive(Debug, Clone, PartialEq)]
pub struct AssertionResult {
    /// The assertion as written, after `assert`.
    pub text: String,
    pub measured: f64,
    /// `V` or `A`.
    pub unit: &'static str,
    pub passed: bool,
}

/// What simulating a circuit found.
#[derive(Debug, Clone, PartialEq)]
pub enum Simulated {
    /// Every assertion was measured; some may have failed.
    Measured(Vec<AssertionResult>),
    /// The circuit could not be simulated or measured, for the reason given.
    Failed(String),
}

/// The ids of the errors the electrical rules check already reports on `base`, so that only
/// the errors a circuit adds count against it.
pub fn base_errors(base: &Project) -> Result<HashSet<String>, CoreError> {
    let violations = Session::new(base.clone()).erc()?;
    let errors = violations
        .into_iter()
        .filter(|violation| violation.severity == Severity::Error);
    Ok(errors.map(|violation| violation.id).collect())
}

/// The electrical rules errors `circuit` adds to `base`, one line each, checked with the
/// project's own rule settings. Warnings don't count. `known` holds the ids of the errors
/// `base` already has.
pub fn erc_problems(
    base: &Project,
    known: &HashSet<String>,
    circuit: &Circuit,
    fresh: &mut impl FnMut() -> Uuid,
) -> Result<Vec<String>, CoreError> {
    let mut merged = Session::new(base.clone());
    apply(circuit, &mut merged, fresh)?;
    let mut problems = Vec::new();
    for violation in merged.erc()? {
        if violation.severity != Severity::Error || known.contains(&violation.id) {
            continue;
        }
        let line = if violation.items.is_empty() {
            violation.message.to_owned()
        } else {
            format!("{}: {}", violation.message, violation.items.join("; "))
        };
        problems.push(line);
        if problems.len() == MAX_VIOLATIONS {
            break;
        }
    }
    Ok(problems)
}

/// A project holding only `circuit`, laid out where it would merge. It is simulated and
/// previewed, and never saved.
pub fn standalone(
    base: &Project,
    circuit: &Circuit,
    fresh: &mut impl FnMut() -> Uuid,
) -> Result<Project, CoreError> {
    let project = Project::new(base.dir().to_path_buf(), base.name(), fresh())?;
    let mut session = Session::new(project);
    apply(circuit, &mut session, fresh)?;
    Ok(session.project().clone())
}

/// Simulates `alone`, the circuit compiled from `program` on its own, and measures every
/// assertion. A circuit ngspice rejects or can't solve is [`Simulated::Failed`]; the error
/// is for an engine that can't run at all, or a cancel.
pub async fn simulate(
    program: &Program,
    circuit: &Circuit,
    alone: &Project,
    simulator: &Simulator,
    cancel: &CancellationToken,
) -> Result<Simulated, EngineError> {
    let analysis = match program.analysis {
        Analysis::OperatingPoint => tron_sim::Analysis::OperatingPoint,
        Analysis::Transient { step, stop } => tron_sim::Analysis::Transient(Transient {
            step,
            stop,
            start: 0.0,
            max_step: Some(step),
            initial_conditions: false,
        }),
    };
    let deck = match tron_sim::deck(alone.schematic(), Some(&analysis)) {
        Ok(deck) => deck,
        Err(error) => {
            let reason = format!("The circuit can't be simulated: {error}");
            return Ok(Simulated::Failed(reason));
        }
    };
    let converged = match run(simulator, deck.clone(), cancel).await {
        Ok(converged) => converged,
        Err(error) if recoverable(&error) => return Ok(Simulated::Failed(error.to_string())),
        Err(error) => return Err(error),
    };
    let measure = Measure {
        program,
        circuit,
        deck: &deck,
        plot: &converged.plot,
    };
    let mut results = Vec::with_capacity(program.assertions.len());
    for assertion in &program.assertions {
        match measure.result(assertion) {
            Ok(result) => results.push(result),
            Err(reason) => return Ok(Simulated::Failed(reason)),
        }
    }
    Ok(Simulated::Measured(results))
}

/// Whether a run failed because of the circuit, which the model can correct, rather than
/// because ngspice can't run.
fn recoverable(error: &EngineError) -> bool {
    matches!(
        error,
        EngineError::Circuit(_) | EngineError::Analysis(_) | EngineError::Convergence(_)
    )
}

/// Runs `deck` on a thread of its own and waits for it. A cancel stops the run if it has
/// started, and returns at once either way.
async fn run(
    simulator: &Simulator,
    deck: Deck,
    cancel: &CancellationToken,
) -> Result<Converged, EngineError> {
    let stop = Arc::new(AtomicBool::new(false));
    let running = Arc::new(Mutex::new(false));
    let (sender, receiver) = oneshot::channel();
    let thread = {
        let (stop, running) = (Arc::clone(&stop), Arc::clone(&running));
        let (path, models) = (simulator.ngspice.clone(), simulator.code_models.clone());
        move || {
            let result = run_locked(&path, models.as_deref(), &deck, &stop, &running);
            // The receiver is gone only when the caller was cancelled and stopped waiting.
            let _ = sender.send(result);
        }
    };
    std::thread::spawn(thread);
    tokio::select! {
        result = receiver => result.unwrap_or(Err(EngineError::Exited)),
        () = cancel.cancelled() => {
            stop.store(true, Ordering::SeqCst);
            halt_if_running(&running);
            Err(EngineError::Cancelled)
        }
    }
}

/// Locks the engine and runs `deck`, with `running` set while this run owns ngspice.
fn run_locked(
    path: &Path,
    models: Option<&Path>,
    deck: &Deck,
    stop: &AtomicBool,
    running: &Mutex<bool>,
) -> Result<Converged, EngineError> {
    let mut engine = Engine::lock(path, models)?;
    if stop.load(Ordering::SeqCst) {
        return Err(EngineError::Cancelled);
    }
    *running.lock().unwrap_or_else(PoisonError::into_inner) = true;
    let result = engine.run_convergent(deck, stop, |_| {});
    // Cleared before the engine is unlocked, so a late cancel can't halt another run.
    *running.lock().unwrap_or_else(PoisonError::into_inner) = false;
    result
}

/// Halts ngspice if the run `running` tracks holds it.
fn halt_if_running(running: &Mutex<bool>) {
    let running = running.lock().unwrap_or_else(PoisonError::into_inner);
    if *running {
        Engine::halt();
    }
}

/// What an assertion is measured against.
struct Measure<'a> {
    program: &'a Program,
    circuit: &'a Circuit,
    deck: &'a Deck,
    plot: &'a Plot,
}

impl Measure<'_> {
    /// The measured value of `assertion`, and whether it passes. Fails when the probe
    /// names something the simulation has no result for.
    fn result(&self, assertion: &Assertion) -> Result<AssertionResult, String> {
        let (vector, unit) = match &assertion.probe {
            Probe::Voltage(net) => (self.node(net)?, "V"),
            Probe::Current(reference) => (Some(self.branch(reference)?), "A"),
        };
        let measured = match vector {
            Some(vector) => self.value(&vector, assertion.statistic),
            None => Some(0.0),
        };
        let Some(measured) = measured else {
            return Err(format!(
                "assert {}: the simulation has no result for {}.",
                assertion.text, assertion.probe
            ));
        };
        Ok(AssertionResult {
            text: assertion.text.clone(),
            measured,
            unit,
            passed: assertion.comparison.passes(measured),
        })
    }

    /// The vector of the net the program calls `net`, or `None` for ground.
    fn node(&self, net: &str) -> Result<Option<String>, String> {
        let name = self.circuit.net_name(net).unwrap_or(net);
        if name == "GND" || name == GROUND {
            return Ok(None);
        }
        let found = self.deck.nodes.iter().find(|(_, of)| *of == name);
        match found {
            Some((node, _)) => Ok(Some(node.clone())),
            None => Err(format!(
                "V({net}) can't be measured: no simulated part is on the net {net}."
            )),
        }
    }

    /// The branch current vector of the voltage source the program calls `reference`.
    fn branch(&self, reference: &str) -> Result<String, String> {
        let placed = self.circuit.placed_reference(reference);
        let placed = placed.unwrap_or(reference);
        let found = self.deck.devices.iter().find(|(_, of)| *of == placed);
        match found {
            Some((device, _)) => Ok(format!("{}#branch", device.to_ascii_lowercase())),
            None => Err(format!(
                "I({reference}) can't be measured: {reference} is not simulated."
            )),
        }
    }

    /// `statistic` of the vector `name`: its one value for an operating point, or the
    /// reduction of its waveform over the whole transient.
    fn value(&self, name: &str, statistic: Statistic) -> Option<f64> {
        let Analysis::Transient { stop, .. } = self.program.analysis else {
            return self.plot.vector(name)?.first().copied();
        };
        let series = self.plot.series(name)?;
        match statistic {
            Statistic::Final => return series.y.last().copied(),
            Statistic::At(time) => return series.value_at(time),
            _ => {}
        }
        let measured = series.measure(0.0, stop)?;
        match statistic {
            Statistic::Min => Some(measured.min),
            Statistic::Max => Some(measured.max),
            Statistic::Average => Some(measured.average),
            Statistic::Rms => Some(measured.rms),
            Statistic::PeakToPeak => Some(measured.peak_to_peak),
            Statistic::Final | Statistic::At(_) => None,
        }
    }
}
