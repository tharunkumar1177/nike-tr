//! Autorouting of a placed board through the bundled freerouting engine.
//!
//! [`dsn::export`] writes the board as a Specctra design the way KiCad's exporter does,
//! [`engine::run`] routes it in a freerouting child process that can be cancelled, and
//! [`import::routing`] reads the Specctra session it returns back into tracks and vias,
//! which [`tron_core::Session::apply_routing`] puts on the board as one undo step.

pub mod dsn;
pub mod engine;
pub mod import;
pub mod ses;

pub use dsn::{Export, ViaKind, export};
pub use engine::{EngineError, Outcome, Phase, Settings, phase_of, run};
pub use import::{Routing, routing};
pub use ses::{SesError, SessionFile, parse};
