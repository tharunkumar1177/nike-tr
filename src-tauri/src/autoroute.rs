//! Autorouting commands. One freerouting run at a time goes to a blocking worker in its
//! own working folder; its log lines reach the UI as `autoroute-progress`, and its routes
//! are added to the board as one undo step if the board didn't change meanwhile.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Emitter, Manager};
use tron_autoroute::{EngineError, Phase, Settings, phase_of};
use ts_rs::TS;
use uuid::Uuid;

use crate::error::{AppError, AppErrorKind};
use crate::ipc::AppState;
use crate::routing::{DrcViolation, drc_violations};

pub const AUTOROUTE_PROGRESS_EVENT: &str = "autoroute-progress";
/// Names the freerouting executable to run instead of the bundled one.
const FREEROUTING_ENV: &str = "TRON_FREEROUTING";
const FREEROUTING_RESOURCE: &str = "freerouting/freerouting-cli.exe";

/// The limits of one autorouting run, which are not saved with the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutorouteSettings {
    pub max_passes: u32,
    pub max_threads: u32,
    pub timeout_minutes: u32,
}

impl From<AutorouteSettings> for Settings {
    /// The engine's settings.
    fn from(settings: AutorouteSettings) -> Settings {
        Settings {
            max_passes: settings.max_passes,
            max_threads: settings.max_threads,
            timeout_minutes: settings.timeout_minutes,
        }
    }
}

/// What an autorouting run is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AutoroutePhase {
    Exporting,
    Routing,
    Optimizing,
    Saving,
    Importing,
}

impl From<Phase> for AutoroutePhase {
    /// The IPC form of `phase`.
    fn from(phase: Phase) -> AutoroutePhase {
        match phase {
            Phase::Exporting => AutoroutePhase::Exporting,
            Phase::Routing => AutoroutePhase::Routing,
            Phase::Optimizing => AutoroutePhase::Optimizing,
            Phase::Saving => AutoroutePhase::Saving,
            Phase::Importing => AutoroutePhase::Importing,
        }
    }
}

/// The phase of a run and, while the router runs, each line of its log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutorouteProgress {
    pub phase: AutoroutePhase,
    pub message: Option<String>,
}

/// A run whose routes were added to the board as one undo step. `violations` is the
/// board's design rules check afterwards, where connections still to route are warnings.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutorouteResult {
    pub timed_out: bool,
    pub elapsed_seconds: u32,
    pub tracks_added: u32,
    pub vias_added: u32,
    pub violations: Vec<DrcViolation>,
}

/// The run in progress, if any.
#[derive(Default)]
pub struct AutorouteState {
    running: Mutex<Option<Arc<AtomicBool>>>,
}

impl AutorouteState {
    /// The running run's cancel flag, even after a panic elsewhere.
    fn lock(&self) -> MutexGuard<'_, Option<Arc<AtomicBool>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A running run. Dropping it clears the record.
struct Running {
    app: AppHandle,
    cancel: Arc<AtomicBool>,
}

impl Running {
    /// Records a new run. Fails with `autorouteRunning` when one is already running.
    fn begin(app: &AppHandle) -> Result<Running, AppError> {
        let state = app.state::<AutorouteState>();
        let mut running = state.lock();
        if running.is_some() {
            return Err(AppError::new(
                AppErrorKind::AutorouteRunning,
                "Autorouting is already running.",
                None,
            ));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *running = Some(Arc::clone(&cancel));
        Ok(Running {
            app: app.clone(),
            cancel,
        })
    }
}

impl Drop for Running {
    /// Stops the router if it is still running, then forgets the run.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.app.state::<AutorouteState>().lock().take();
    }
}

/// A working folder of a run, removed with everything in it when dropped.
struct WorkDir(PathBuf);

impl Drop for WorkDir {
    /// Removes the folder; one left behind in the temporary folder does no harm.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The freerouting executable: the one `TRON_FREEROUTING` names, or else the bundled one.
fn freerouting_path(app: &AppHandle) -> Result<PathBuf, AppError> {
    let mut checked = Vec::new();
    if let Some(path) = std::env::var_os(FREEROUTING_ENV).map(PathBuf::from) {
        if path.is_file() {
            return Ok(path);
        }
        checked.push(path);
    }
    if let Ok(path) = app
        .path()
        .resolve(FREEROUTING_RESOURCE, BaseDirectory::Resource)
    {
        if path.is_file() {
            return Ok(path);
        }
        checked.push(path);
    }
    let checked: Vec<String> = checked
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    Err(AppError::new(
        AppErrorKind::AutorouteEngineNotFound,
        "The autorouter was not found.",
        (!checked.is_empty()).then(|| format!("Looked for {}.", checked.join(" and "))),
    ))
}

/// The error for a run that produced nothing to apply.
fn failed(message: impl Into<String>, detail: Option<String>) -> AppError {
    AppError::new(AppErrorKind::AutorouteFailed, message, detail)
}

/// The error for a board that changed while it was routed.
fn stale() -> AppError {
    AppError::new(
        AppErrorKind::AutorouteStale,
        "The board changed while it was being autorouted, so the result was discarded.",
        None,
    )
}

impl From<EngineError> for AppError {
    /// The error the UI shows for a run that returned no routes.
    fn from(error: EngineError) -> AppError {
        let message = error.to_string();
        match error {
            EngineError::Cancelled => {
                AppError::new(AppErrorKind::AutorouteCancelled, message, None)
            }
            EngineError::Failed { log, .. } => failed(message, (!log.is_empty()).then_some(log)),
            EngineError::Settings(_) | EngineError::Io(_) | EngineError::Spawn(_) => {
                failed(message, None)
            }
        }
    }
}

/// Tells the UI what the run is doing.
fn report(app: &AppHandle, phase: AutoroutePhase, message: Option<String>) {
    let progress = AutorouteProgress { phase, message };
    if let Err(error) = app.emit(AUTOROUTE_PROGRESS_EVENT, progress) {
        eprintln!("could not report autorouting progress: {error}");
    }
}

/// Routes the open board with the bundled freerouting within `settings`, adds its routes
/// to the board as one undo step, and checks the board's design rules. Emits
/// `autoroute-progress` as it runs. Fails with `autorouteStale`, leaving the board as it
/// is, when the board changed while it was routed.
#[tauri::command]
pub async fn start_autorouting(
    app: AppHandle,
    settings: AutorouteSettings,
) -> Result<AutorouteResult, AppError> {
    let settings = Settings::from(settings);
    settings.check().map_err(|message| failed(message, None))?;
    let exe = freerouting_path(&app)?;
    let running = Running::begin(&app)?;
    let started = Instant::now();
    report(&app, AutoroutePhase::Exporting, None);
    let state = app.state::<AppState>();
    let exported = state.with_revision(|session, revision| {
        let rules = session.design_rules();
        let export = tron_autoroute::export(session.project().board(), &rules);
        export.map(|export| (export, rules, revision))
    })?;
    let (export, rules, revision) = exported.map_err(|message| failed(message, None))?;

    let name = format!("tron-autoroute-{}", Uuid::new_v4());
    let dir = WorkDir(std::env::temp_dir().join(name));
    let emitter = app.clone();
    let cancel = Arc::clone(&running.cancel);
    let path = dir.0.clone();
    let dsn = export.text.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let mut phase = AutoroutePhase::Exporting;
        let cancelled = || cancel.load(Ordering::SeqCst);
        let mut on_line = |line: &str| {
            if let Some(next) = phase_of(line) {
                phase = next.into();
            }
            report(&emitter, phase, Some(line.to_owned()));
        };
        tron_autoroute::run(
            &exe,
            &path,
            &dsn,
            &settings,
            &rules,
            &cancelled,
            &mut on_line,
        )
    })
    .await;
    drop(dir);
    let outcome = match outcome {
        Ok(outcome) => outcome?,
        Err(error) => {
            let detail = Some(error.to_string());
            return Err(failed("The autorouter stopped unexpectedly.", detail));
        }
    };

    report(&app, AutoroutePhase::Importing, None);
    let mut fresh = Uuid::new_v4;
    let routing = state.with_revision(|session, current| {
        if current != revision {
            return Err(stale());
        }
        let board = session.project().board();
        tron_autoroute::routing(board, &export, &outcome.session, &mut fresh)
            .map_err(|message| failed(message, None))
    })??;
    state.edit_at(&app, revision, stale, |session| {
        session.apply_routing(&routing.tracks, &routing.vias)
    })?;
    let violations = state.with_session(|session| drc_violations(session.drc()))?;
    drop(running);
    let count = |items: usize| u32::try_from(items).unwrap_or(u32::MAX);
    let elapsed = started.elapsed().as_secs();
    Ok(AutorouteResult {
        timed_out: outcome.timed_out,
        elapsed_seconds: u32::try_from(elapsed).unwrap_or(u32::MAX),
        tracks_added: count(routing.tracks.len()),
        vias_added: count(routing.vias.len()),
        violations,
    })
}

/// Stops the autorouting run in progress, which then fails with `autorouteCancelled` and
/// leaves the board as it is. Does nothing when none is running.
#[tauri::command]
pub fn cancel_autorouting(app: AppHandle) {
    if let Some(cancel) = app.state::<AutorouteState>().lock().as_ref() {
        cancel.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_progress_use_camel_case() {
        let settings: AutorouteSettings = serde_json::from_value(serde_json::json!({
            "maxPasses": 50,
            "maxThreads": 2,
            "timeoutMinutes": 15
        }))
        .unwrap();
        let expected = Settings {
            max_passes: 50,
            max_threads: 2,
            timeout_minutes: 15,
        };
        assert_eq!(Settings::from(settings), expected);
        let progress = AutorouteProgress {
            phase: Phase::Optimizing.into(),
            message: Some("Starting route optimization".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(progress).unwrap(),
            serde_json::json!({ "phase": "optimizing", "message": "Starting route optimization" })
        );
    }

    #[test]
    fn engine_errors_keep_their_kind_and_log() {
        let cancelled = AppError::from(EngineError::Cancelled);
        assert_eq!(cancelled.kind, AppErrorKind::AutorouteCancelled);
        let error = AppError::from(EngineError::Failed {
            message: "The autorouter stopped with an error.".to_owned(),
            log: "ERROR board.dsn: unexpected token".to_owned(),
        });
        assert_eq!(error.kind, AppErrorKind::AutorouteFailed);
        assert_eq!(error.message, "The autorouter stopped with an error.");
        assert_eq!(
            error.detail.as_deref(),
            Some("ERROR board.dsn: unexpected token")
        );
        let json = serde_json::to_value(stale()).unwrap();
        assert_eq!(json["kind"], "autorouteStale");
        let spawn = AppError::from(EngineError::Spawn("access denied".to_owned()));
        assert_eq!(spawn.kind, AppErrorKind::AutorouteFailed);
        assert!(spawn.message.ends_with("access denied"));
    }
}
