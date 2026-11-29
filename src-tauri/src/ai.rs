//! The AI assistant as the UI sees it: its settings, the API key in the system credential
//! store, the user's consent per endpoint, the design review, explanations of check and
//! simulation results, and circuit generation. The only edit made here is merging a
//! generated circuit, and only when the user asks for it.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;
use tron_ai::{
    AiError, AssertionResult, Attempt, Circuit, Citation, CitationKind, Client, Design,
    DesignContext, EXPLAIN_LIMIT, Endpoint, Finding, FindingSeverity, GenerateError, Generator,
    Location, MAX_ATTEMPTS, MAX_PROMPT_CHARS, PartLibrary, Phase, Progress, REVIEW_LIMIT, Request,
    Simulator, Topic, View,
};
use tron_core::sexpr::SExpr;
use tron_core::{Session, SymbolPreview, Xy};
use tron_library::Index;
use ts_rs::TS;
use uuid::Uuid;

use crate::error::{AppError, AppErrorKind};
use crate::ipc::{
    AppState, JunctionDot, NetLabel, NoConnectFlag, SymbolInstance, WireSegment, junction_dots,
    net_labels, no_connect_flags, symbol_definitions, symbol_instances, wire_segments,
};
use crate::library::{LibraryState, read_index};
use crate::routing::drc_violations;
use crate::settings::{self, AiPreferences, Settings};
use crate::sim;

/// Emitted with an [`AiChunk`] for each piece of an explanation as it arrives.
pub const AI_CHUNK_EVENT: &str = "ai-chunk";
/// Emitted with an [`AiGenerationProgress`] at each step of a circuit generation.
pub const AI_GENERATION_EVENT: &str = "ai-generation";
/// The credential store service the API keys are saved under, one entry per endpoint.
const KEY_SERVICE: &str = "Tron AI";
const MAX_MODEL_CHARS: usize = 200;
const MAX_KEY_BYTES: usize = 1024;
/// Limits on what the UI may pass about a simulation failure, in characters.
const MAX_KIND_CHARS: usize = 64;
const MAX_MESSAGE_CHARS: usize = 2000;
const MAX_DETAIL_CHARS: usize = 16_000;
const NO_ENDPOINT: &str = "Set an AI endpoint in AI Settings first.";
const UNCONFIGURED: &str = "Set an AI endpoint and model in AI Settings first.";

/// The AI settings as the settings dialog shows them. The key itself never leaves Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiSettings {
    /// The normalized endpoint URL, or empty when unset.
    pub endpoint: String,
    pub model: String,
    /// Whether the credential store holds a key for the endpoint.
    pub has_key: bool,
    /// Whether the user agreed to send project data to the endpoint.
    pub consented: bool,
    /// How many attempts circuit generation makes, from 1 to 10.
    pub generation_retries: u32,
}

/// The `edit_ai_settings` argument. An empty endpoint clears it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiSettingsEdit {
    pub endpoint: String,
    pub model: String,
    /// From 1 to 10.
    pub generation_retries: u32,
}

/// How much a review finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AiFindingSeverity {
    Error,
    Warning,
    Suggestion,
}

impl From<FindingSeverity> for AiFindingSeverity {
    /// The IPC form of a finding's severity.
    fn from(severity: FindingSeverity) -> AiFindingSeverity {
        match severity {
            FindingSeverity::Error => AiFindingSeverity::Error,
            FindingSeverity::Warning => AiFindingSeverity::Warning,
            FindingSeverity::Suggestion => AiFindingSeverity::Suggestion,
        }
    }
}

/// Which canvas a cited item is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AiView {
    Schematic,
    Board,
}

/// Where a cited item is, and the items to select when jumping there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiLocation {
    pub view: AiView,
    pub position: Xy,
    pub uuids: Vec<Uuid>,
}

impl From<Location> for AiLocation {
    /// The IPC form of a location in the design.
    fn from(location: Location) -> AiLocation {
        let view = match location.view {
            View::Schematic => AiView::Schematic,
            View::Board => AiView::Board,
        };
        AiLocation {
            view,
            position: Xy::from(location.position),
            uuids: location.uuids,
        }
    }
}

/// What a citation names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AiCitationKind {
    Part,
    Net,
}

/// A part or net a finding names. `location` is `null` when the design has no such item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiCitation {
    pub kind: AiCitationKind,
    pub name: String,
    pub location: Option<AiLocation>,
}

impl From<Citation> for AiCitation {
    /// The IPC form of a citation.
    fn from(citation: Citation) -> AiCitation {
        let kind = match citation.kind {
            CitationKind::Part => AiCitationKind::Part,
            CitationKind::Net => AiCitationKind::Net,
        };
        AiCitation {
            kind,
            name: citation.name,
            location: citation.location.map(AiLocation::from),
        }
    }
}

/// One review finding, with the parts and nets it cites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiFinding {
    /// Unique within one review.
    pub id: String,
    pub severity: AiFindingSeverity,
    pub summary: String,
    pub detail: String,
    pub citations: Vec<AiCitation>,
}

/// The result of a design review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiReview {
    /// The endpoint that wrote the review.
    pub endpoint: String,
    pub findings: Vec<AiFinding>,
    /// Whether some parts or nets were left out of what was sent, to fit the size limit.
    pub truncated: bool,
}

/// The result an explanation is about. ERC and DRC violations are named by their id, and
/// the check runs again so the explanation is about the current design. A simulation
/// failure carries the error's kind, message, and detail as the simulation panel shows them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum AiTopic {
    Erc {
        id: String,
    },
    Drc {
        id: String,
    },
    Simulation {
        kind: String,
        message: String,
        detail: Option<String>,
    },
}

/// A whole explanation, once every piece has arrived.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiExplanation {
    pub text: String,
}

/// The payload of [`AI_CHUNK_EVENT`]: the next piece of an explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiChunk {
    pub text: String,
}

/// The stage of a generation attempt, or how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AiPhase {
    Requesting,
    Compiling,
    CheckingErc,
    Simulating,
    Failed,
    Passed,
}

impl From<Phase> for AiPhase {
    /// The IPC form of a generation phase.
    fn from(phase: Phase) -> AiPhase {
        match phase {
            Phase::Requesting => AiPhase::Requesting,
            Phase::Compiling => AiPhase::Compiling,
            Phase::CheckingErc => AiPhase::CheckingErc,
            Phase::Simulating => AiPhase::Simulating,
            Phase::Failed => AiPhase::Failed,
            Phase::Passed => AiPhase::Passed,
        }
    }
}

/// The payload of [`AI_GENERATION_EVENT`]: the step a generation reached. When `phase` is
/// `failed`, `message` is the log of the attempt that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiGenerationProgress {
    pub attempt: u32,
    pub max_attempts: u32,
    pub phase: AiPhase,
    pub message: String,
}

/// One finished generation attempt: the stage that failed, or `passed`, and its log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiAttempt {
    pub number: u32,
    pub phase: AiPhase,
    pub log: String,
}

impl From<Attempt> for AiAttempt {
    /// The IPC form of a generation attempt.
    fn from(attempt: Attempt) -> AiAttempt {
        AiAttempt {
            number: attempt.number,
            phase: AiPhase::from(attempt.phase),
            log: attempt.log,
        }
    }
}

/// One simulated assertion of a generated circuit and what was measured.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiAssertion {
    /// The assertion as the model wrote it, such as `V(OUT) ~ 2.5 tol 0.05`.
    pub text: String,
    pub measured: f64,
    /// `V` or `A`.
    pub unit: String,
    pub passed: bool,
}

impl From<AssertionResult> for AiAssertion {
    /// The IPC form of an assertion result.
    fn from(result: AssertionResult) -> AiAssertion {
        AiAssertion {
            text: result.text,
            measured: result.measured,
            unit: result.unit.to_owned(),
            passed: result.passed,
        }
    }
}

/// A generated circuit that passed every check, offered for merging. Its items are drawn
/// where they are placed when merged; `merge_ai_candidate` refuses it once the document
/// is no longer at `baseRevision`.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AiCandidate {
    /// Names the candidate in `merge_ai_candidate`.
    pub id: Uuid,
    pub base_revision: u32,
    /// The endpoint whose model wrote the circuit.
    pub endpoint: String,
    pub prompt: String,
    pub max_attempts: u32,
    /// Every attempt, the passing one last.
    pub attempts: Vec<AiAttempt>,
    pub assertions: Vec<AiAssertion>,
    /// The circuit's symbol definitions as previews, keyed by library ID.
    pub definitions: BTreeMap<String, SymbolPreview>,
    pub instances: Vec<SymbolInstance>,
    pub wires: Vec<WireSegment>,
    pub junctions: Vec<JunctionDot>,
    pub labels: Vec<NetLabel>,
    pub no_connects: Vec<NoConnectFlag>,
}

/// The one AI request that may run at a time, and the last generated circuit. A new
/// request cancels the one before it.
#[derive(Default)]
pub struct AiState {
    inner: Mutex<Requests>,
    candidate: Mutex<Option<Candidate>>,
}

/// A generated circuit kept for merging, with the revision it was generated against.
struct Candidate {
    id: Uuid,
    base_revision: u32,
    circuit: Circuit,
}

#[derive(Default)]
struct Requests {
    next: u64,
    active: Option<(u64, CancellationToken)>,
}

impl AiState {
    /// The request record, even after a panic elsewhere.
    fn lock(&self) -> MutexGuard<'_, Requests> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Cancels the running request, if any.
    fn cancel(&self) {
        if let Some((_, cancel)) = self.lock().active.take() {
            cancel.cancel();
        }
    }

    /// The generated circuit kept for merging, even after a panic elsewhere.
    fn candidate(&self) -> MutexGuard<'_, Option<Candidate>> {
        self.candidate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The component library as circuit generation reads it.
struct LibraryParts<'a> {
    app: &'a AppHandle,
    state: &'a LibraryState,
}

impl PartLibrary for LibraryParts<'_> {
    type Error = AppError;

    /// The flattened definition of `lib_id`, such as `Device:R`, or `None` when the library
    /// has no such symbol.
    fn symbol(&mut self, lib_id: &str) -> Result<Option<SExpr>, AppError> {
        let Some((lib, name)) = lib_id.split_once(':') else {
            return Ok(None);
        };
        let named = |index: &Index| index.symbol_definition_named(lib, name);
        read_index(self.app, self.state, named)
    }
}

/// A running request. Dropping it forgets the request unless a newer one replaced it.
struct Active {
    app: AppHandle,
    id: u64,
    cancel: CancellationToken,
}

impl Active {
    /// Starts a request, cancelling the one before it.
    fn begin(app: &AppHandle) -> Active {
        let state = app.state::<AiState>();
        let mut requests = state.lock();
        if let Some((_, earlier)) = requests.active.take() {
            earlier.cancel();
        }
        requests.next += 1;
        let cancel = CancellationToken::new();
        requests.active = Some((requests.next, cancel.clone()));
        Active {
            app: app.clone(),
            id: requests.next,
            cancel,
        }
    }
}

impl Drop for Active {
    /// Clears the record of this request when it is still the current one.
    fn drop(&mut self) {
        let state = self.app.state::<AiState>();
        let mut requests = state.lock();
        let current = requests.active.as_ref().map(|(id, _)| *id);
        if current == Some(self.id) {
            requests.active = None;
        }
    }
}

impl From<AiError> for AppError {
    /// The error the UI shows for a failed AI request.
    fn from(error: AiError) -> AppError {
        use AppErrorKind as Kind;
        match error {
            AiError::InvalidEndpoint(reason) => AppError::new(Kind::InvalidEdit, reason, None),
            AiError::Network(reason) => AppError::new(
                Kind::AiNetwork,
                "Could not reach the AI endpoint.",
                Some(reason),
            ),
            AiError::Refused { status, message } => {
                AppError::new(Kind::AiNetwork, refusal_message(status), Some(message))
            }
            AiError::RateLimited {
                retry_after,
                message,
            } => AppError::new(
                Kind::AiRateLimited,
                rate_limit_message(retry_after),
                Some(message),
            ),
            AiError::Auth { status, message } => {
                AppError::new(Kind::AiAuth, auth_message(status), Some(message))
            }
            AiError::Failed(message) => AppError::new(
                Kind::AiNetwork,
                "The AI endpoint stopped with an error.",
                Some(message),
            ),
            AiError::Malformed(reason) => AppError::new(
                Kind::AiMalformed,
                "The AI model's reply could not be read. Try again, or try another model.",
                Some(reason),
            ),
            AiError::Cancelled => {
                AppError::new(Kind::AiCancelled, "The AI request was cancelled.", None)
            }
        }
    }
}

/// What an HTTP error status means for the user.
fn refusal_message(status: u16) -> String {
    match status {
        404 => format!("The AI endpoint has no such model, or its URL is wrong (HTTP {status})."),
        500..=599 => format!("The AI service had an error (HTTP {status}). Try again later."),
        _ => format!("The AI endpoint refused the request (HTTP {status})."),
    }
}

/// How long to wait before trying again, as the endpoint asked.
fn rate_limit_message(retry_after: Option<u64>) -> String {
    match retry_after {
        Some(seconds) => format!("The AI endpoint is busy. Try again in {seconds} seconds."),
        None => "The AI endpoint is busy. Try again in a moment.".to_owned(),
    }
}

/// What an authentication failure means for the user.
fn auth_message(status: u16) -> &'static str {
    if status == 403 {
        "The API key may not use this model or endpoint."
    } else {
        "The AI endpoint rejected the API key. Check it in AI Settings."
    }
}

/// An error for a request made before the assistant is set up.
fn not_configured(message: &str) -> AppError {
    AppError::new(AppErrorKind::AiNotConfigured, message, None)
}

/// An error for input the settings dialog should have refused.
fn invalid(message: &str) -> AppError {
    AppError::new(AppErrorKind::InvalidEdit, message, None)
}

/// The AI preferences in the settings file.
fn read_preferences(app: &AppHandle) -> Result<AiPreferences, AppError> {
    let path = settings::settings_path(app)?;
    Ok(Settings::read(&path)?.ai)
}

/// Changes the AI preferences in the settings file and returns them.
fn update_preferences(
    app: &AppHandle,
    change: impl FnOnce(&mut AiPreferences),
) -> Result<AiPreferences, AppError> {
    let path = settings::settings_path(app)?;
    let mut settings = Settings::read(&path)?;
    change(&mut settings.ai);
    settings.write(&path)?;
    Ok(settings.ai)
}

/// The credential store entry of the key for `endpoint`.
fn key_entry(endpoint: &str) -> Result<keyring::Entry, AppError> {
    let entry = keyring::Entry::new(KEY_SERVICE, endpoint);
    entry.map_err(key_error)
}

/// The key saved for `endpoint`, if there is one.
fn read_key(endpoint: &str) -> Result<Option<String>, AppError> {
    match key_entry(endpoint)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(key_error(error)),
    }
}

/// Saves `key` for `endpoint`, replacing any key saved before.
fn store_key(endpoint: &str, key: &str) -> Result<(), AppError> {
    key_entry(endpoint)?.set_password(key).map_err(key_error)
}

/// Deletes the key saved for `endpoint`. Deleting a key that isn't there succeeds.
fn delete_key(endpoint: &str) -> Result<(), AppError> {
    match key_entry(endpoint)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(key_error(error)),
    }
}

/// A credential store failure. The store's messages never contain the key.
fn key_error(error: keyring::Error) -> AppError {
    let message = "The system credential store could not be used for the API key.";
    AppError::settings(message, error)
}

/// The settings dialog's view of `preferences`.
fn settings_view(preferences: &AiPreferences) -> Result<AiSettings, AppError> {
    let has_key = !preferences.endpoint.is_empty() && read_key(&preferences.endpoint)?.is_some();
    Ok(AiSettings {
        endpoint: preferences.endpoint.clone(),
        model: preferences.model.clone(),
        has_key,
        consented: preferences.consented(),
        generation_retries: preferences.generation_retries,
    })
}

/// A client for the saved endpoint, with its key.
fn client_for(app: &AppHandle, preferences: &AiPreferences) -> Result<Client, AppError> {
    if preferences.endpoint.is_empty() {
        return Err(not_configured(NO_ENDPOINT));
    }
    let endpoint = Endpoint::parse(&preferences.endpoint)?;
    let key = read_key(endpoint.as_str())?;
    let agent = format!("Tron/{}", app.package_info().version);
    Ok(Client::new(endpoint, key, &agent)?)
}

/// The model a project request uses, after checking that the user agreed to send project
/// data to the endpoint.
fn project_model(preferences: &AiPreferences) -> Result<String, AppError> {
    if preferences.endpoint.is_empty() || preferences.model.is_empty() {
        return Err(not_configured(UNCONFIGURED));
    }
    if !preferences.consented() {
        let endpoint = &preferences.endpoint;
        let message = format!("Tron needs your permission to send project data to {endpoint}.");
        let detail = Some(endpoint.clone());
        let error = AppError::new(AppErrorKind::AiConsentRequired, message, detail);
        return Err(error);
    }
    Ok(preferences.model.clone())
}

/// The design as an AI request describes it, with the current ERC and DRC results.
fn design_context(session: &Session, limit: usize) -> Result<DesignContext, AppError> {
    let erc = session.erc()?;
    let drc = session.drc();
    let project = session.project();
    let footprints = project.board().footprints();
    let design = Design {
        name: project.name(),
        schematic: project.schematic(),
        footprints: &footprints,
        erc: &erc,
        drc: &drc,
    };
    Ok(tron_ai::describe(&design, limit))
}

/// The design as a review describes it.
fn review_context(session: &Session) -> Result<DesignContext, AppError> {
    design_context(session, REVIEW_LIMIT)
}

/// The error for a violation the check no longer reports.
fn no_longer_reported() -> AppError {
    invalid("This violation is no longer reported. Run the check again.")
}

/// `text` cut to `limit` characters.
fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// What an explanation of `topic` is about, read from the current design.
fn explanation_topic(session: &Session, topic: AiTopic) -> Result<Topic, AppError> {
    match topic {
        AiTopic::Erc { id } => {
            let violations = session.erc()?;
            let matching = violations.into_iter().find(|found| found.id == id);
            let violation = matching.ok_or_else(no_longer_reported)?;
            Ok(Topic::Erc {
                rule: violation.rule.to_owned(),
                message: violation.message.to_owned(),
                items: violation.items,
            })
        }
        AiTopic::Drc { id } => {
            let violations = drc_violations(session.drc());
            let matching = violations.into_iter().find(|found| found.id == id);
            let violation = matching.ok_or_else(no_longer_reported)?;
            Ok(Topic::Drc {
                rule: violation.rule,
                message: violation.message,
                layer: violation.layer,
            })
        }
        AiTopic::Simulation {
            kind,
            message,
            detail,
        } => Ok(Topic::Simulation {
            kind: clip(&kind, MAX_KIND_CHARS),
            message: clip(&message, MAX_MESSAGE_CHARS),
            detail: detail.map(|detail| clip(&detail, MAX_DETAIL_CHARS)),
        }),
    }
}

/// The IPC form of a review's findings, numbered for the list.
fn review_findings(findings: Vec<Finding>) -> Vec<AiFinding> {
    let mut out = Vec::with_capacity(findings.len());
    for (index, finding) in findings.into_iter().enumerate() {
        let citations = finding.citations.into_iter().map(AiCitation::from);
        out.push(AiFinding {
            id: format!("finding-{}", index + 1),
            severity: AiFindingSeverity::from(finding.severity),
            summary: finding.summary,
            detail: finding.detail,
            citations: citations.collect(),
        });
    }
    out
}

/// The AI settings, with whether a key is saved for the endpoint.
#[tauri::command]
pub fn get_ai_settings(app: AppHandle) -> Result<AiSettings, AppError> {
    settings_view(&read_preferences(&app)?)
}

/// Saves the endpoint and model. The endpoint is normalized, and must use HTTPS unless it
/// is on this computer.
#[tauri::command]
pub fn edit_ai_settings(app: AppHandle, settings: AiSettingsEdit) -> Result<AiSettings, AppError> {
    let endpoint = match settings.endpoint.trim() {
        "" => String::new(),
        text => Endpoint::parse(text)?.as_str().to_owned(),
    };
    let model = settings.model.trim().to_owned();
    if model.chars().count() > MAX_MODEL_CHARS || model.chars().any(char::is_control) {
        let message = "Enter a model name of at most 200 characters on one line.";
        return Err(invalid(message));
    }
    let retries = settings.generation_retries;
    if !(1..=MAX_ATTEMPTS).contains(&retries) {
        return Err(invalid(
            "Enter a number of generation attempts from 1 to 10.",
        ));
    }
    let preferences = update_preferences(&app, |ai| {
        ai.endpoint = endpoint;
        ai.model = model;
        ai.generation_retries = retries;
    })?;
    settings_view(&preferences)
}

/// Saves the API key for the current endpoint in the system credential store.
#[tauri::command]
pub fn set_ai_key(app: AppHandle, key: String) -> Result<AiSettings, AppError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(invalid("Enter the API key."));
    }
    if key.len() > MAX_KEY_BYTES || !key.chars().all(|character| character.is_ascii_graphic()) {
        let message = "An API key is at most 1024 letters, digits, and symbols.";
        return Err(invalid(message));
    }
    let preferences = read_preferences(&app)?;
    if preferences.endpoint.is_empty() {
        return Err(not_configured("Set the endpoint before its API key."));
    }
    store_key(&preferences.endpoint, key)?;
    settings_view(&preferences)
}

/// Deletes the API key of the current endpoint from the system credential store.
#[tauri::command]
pub fn clear_ai_key(app: AppHandle) -> Result<AiSettings, AppError> {
    let preferences = read_preferences(&app)?;
    if !preferences.endpoint.is_empty() {
        delete_key(&preferences.endpoint)?;
    }
    settings_view(&preferences)
}

/// Records that the user agreed to send project data to the current endpoint.
#[tauri::command]
pub fn record_ai_consent(app: AppHandle) -> Result<AiSettings, AppError> {
    let preferences = read_preferences(&app)?;
    if preferences.endpoint.is_empty() {
        return Err(not_configured(NO_ENDPOINT));
    }
    let preferences = update_preferences(&app, |ai| {
        if !ai.consented() {
            ai.consented_endpoints.push(ai.endpoint.clone());
        }
    })?;
    settings_view(&preferences)
}

/// Lists the endpoint's models, which also checks the URL and the key. Sends no project
/// data, so it needs no consent.
#[tauri::command]
pub async fn test_ai_connection(app: AppHandle) -> Result<Vec<String>, AppError> {
    let preferences = read_preferences(&app)?;
    let client = client_for(&app, &preferences)?;
    let request = Active::begin(&app);
    Ok(client.models(&request.cancel).await?)
}

/// Asks the model to review the open design. Every location a finding cites is looked up
/// in the design after the reply arrives.
#[tauri::command]
pub async fn review_design(app: AppHandle) -> Result<AiReview, AppError> {
    let preferences = read_preferences(&app)?;
    let model = project_model(&preferences)?;
    let state = app.state::<AppState>();
    let context = state.with_session(review_context)??;
    let client = client_for(&app, &preferences)?;
    let request = Active::begin(&app);
    let review = tron_ai::review(&client, &model, &context, &request.cancel);
    let raw = review.await?;
    let findings = state.with_session(|session| {
        let project = session.project();
        let footprints = project.board().footprints();
        tron_ai::resolve(raw, project.schematic(), &footprints)
    })?;
    Ok(AiReview {
        endpoint: preferences.endpoint,
        findings: review_findings(findings),
        truncated: context.truncated,
    })
}

/// Explains an ERC or DRC violation or a simulation failure. Pieces of the explanation
/// arrive as [`AI_CHUNK_EVENT`]s while the model writes it.
#[tauri::command]
pub async fn explain_finding(app: AppHandle, topic: AiTopic) -> Result<AiExplanation, AppError> {
    let preferences = read_preferences(&app)?;
    let model = project_model(&preferences)?;
    let state = app.state::<AppState>();
    let (topic, context) = state.with_session(|session| {
        let topic = explanation_topic(session, topic)?;
        let context = design_context(session, EXPLAIN_LIMIT)?;
        Ok::<_, AppError>((topic, context))
    })??;
    let client = client_for(&app, &preferences)?;
    let request = Active::begin(&app);
    let chat = tron_ai::explain_request(&model, &topic, &context);
    let on_text = |piece: &str| {
        let chunk = AiChunk {
            text: piece.to_owned(),
        };
        if let Err(error) = app.emit(AI_CHUNK_EVENT, &chunk) {
            eprintln!("could not deliver the explanation: {error}");
        }
    };
    let text = client.stream(&chat, &request.cancel, on_text).await?;
    Ok(AiExplanation { text })
}

/// The prompt of a generation, trimmed, or the reason it can't be sent.
fn generation_prompt(prompt: &str) -> Result<String, AppError> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err(invalid("Describe the circuit to generate."));
    }
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        let message = format!("Describe the circuit in at most {MAX_PROMPT_CHARS} characters.");
        return Err(invalid(&message));
    }
    Ok(prompt.to_owned())
}

/// The error the UI shows for a generation that returned no circuit. When every attempt
/// failed, the detail is the last attempt's log; the UI already has the others.
fn generation_error(error: GenerateError<AppError>) -> AppError {
    match error {
        GenerateError::Ai(error) => AppError::from(error),
        GenerateError::Library(error) => error,
        GenerateError::Engine(error) => AppError::from(error),
        GenerateError::Core(error) => AppError::from(error),
        GenerateError::Exhausted(attempts) => {
            let count = attempts.len();
            let noun = if count == 1 { "attempt" } else { "attempts" };
            let message = format!(
                "No generated circuit passed its checks in {count} {noun}. Try again, or \
                 describe the circuit in more detail."
            );
            let detail = attempts.last().map(|attempt| attempt.log.clone());
            AppError::new(AppErrorKind::AiMalformed, message, detail)
        }
    }
}

/// The error for merging a circuit generated against an older document, or one that is
/// no longer kept.
fn candidate_stale() -> AppError {
    AppError::new(
        AppErrorKind::AiCandidateStale,
        "The schematic changed since this circuit was generated. Generate again to merge it.",
        None,
    )
}

/// Asks the model for the circuit `prompt` describes, and checks each reply by compiling
/// it, running the electrical rules check with it merged in, and simulating its
/// assertions, retrying with the failure log up to the attempts set in AI Settings. Each
/// step arrives as an [`AI_GENERATION_EVENT`]. Only a circuit that passes is returned;
/// the document is unchanged until `merge_ai_candidate`.
#[tauri::command]
pub async fn generate_circuit(app: AppHandle, prompt: String) -> Result<AiCandidate, AppError> {
    let prompt = generation_prompt(&prompt)?;
    let preferences = read_preferences(&app)?;
    let model = project_model(&preferences)?;
    let library = app.state::<LibraryState>();
    read_index(&app, &library, |_| Ok(()))?;
    let ngspice = sim::ngspice_path(&app)?;
    let code_models = sim::code_model_dir(&ngspice)?;
    let simulator = Simulator {
        ngspice,
        code_models: Some(code_models),
    };
    let state = app.state::<AppState>();
    let (base, context, base_revision) = state.with_revision(|session, revision| {
        let context = design_context(session, EXPLAIN_LIMIT)?;
        Ok::<_, AppError>((session.project().clone(), context, revision))
    })??;
    let client = client_for(&app, &preferences)?;
    let request = Active::begin(&app);
    *app.state::<AiState>().candidate() = None;

    let max_attempts = preferences.generation_retries.clamp(1, MAX_ATTEMPTS);
    let ask = Request {
        model: &model,
        prompt: &prompt,
        design: &context.text,
        max_attempts,
    };
    let mut parts = LibraryParts {
        app: &app,
        state: &library,
    };
    let mut generator = Generator {
        client: &client,
        base: &base,
        library: &mut parts,
        simulator: &simulator,
    };
    let on_progress = |step: Progress<'_>| {
        let progress = AiGenerationProgress {
            attempt: step.attempt,
            max_attempts: step.max_attempts,
            phase: AiPhase::from(step.phase),
            message: step.message.to_owned(),
        };
        if let Err(error) = app.emit(AI_GENERATION_EVENT, &progress) {
            eprintln!("could not report the generation progress: {error}");
        }
    };
    let mut fresh = Uuid::new_v4;
    let generation = generator.generate(&ask, &mut fresh, &request.cancel, on_progress);
    let generated = generation.await.map_err(generation_error)?;

    let preview = &generated.preview;
    let attempts = generated.attempts.into_iter().map(AiAttempt::from);
    let assertions = generated.results.into_iter().map(AiAssertion::from);
    let candidate = AiCandidate {
        id: Uuid::new_v4(),
        base_revision,
        endpoint: preferences.endpoint,
        prompt,
        max_attempts,
        attempts: attempts.collect(),
        assertions: assertions.collect(),
        definitions: symbol_definitions(preview),
        instances: symbol_instances(preview),
        wires: wire_segments(preview),
        junctions: junction_dots(preview),
        labels: net_labels(preview),
        no_connects: no_connect_flags(preview),
    };
    *app.state::<AiState>().candidate() = Some(Candidate {
        id: candidate.id,
        base_revision,
        circuit: generated.circuit,
    });
    Ok(candidate)
}

/// Merges the generated circuit `candidate_id` into the schematic as one undo step, to the
/// right of the existing design. Fails with `aiCandidateStale` when the document changed
/// after the circuit was generated against `base_revision`.
#[tauri::command]
pub fn merge_ai_candidate(
    app: AppHandle,
    state: State<'_, AppState>,
    ai: State<'_, AiState>,
    candidate_id: Uuid,
    base_revision: u32,
) -> Result<(), AppError> {
    let mut kept = ai.candidate();
    let Some(candidate) = kept.as_ref() else {
        return Err(candidate_stale());
    };
    if candidate.id != candidate_id || candidate.base_revision != base_revision {
        return Err(candidate_stale());
    }
    let mut fresh = Uuid::new_v4;
    let merge = |session: &mut Session| tron_ai::apply(&candidate.circuit, session, &mut fresh);
    state.edit_at(&app, base_revision, candidate_stale, merge)?;
    *kept = None;
    Ok(())
}

/// Cancels the running AI request, which then fails with `aiCancelled`.
#[tauri::command]
pub fn cancel_ai_request(state: State<'_, AiState>) {
    state.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tron_core::Project;

    #[test]
    fn ai_errors_keep_a_kind_the_ui_maps() {
        let limited = AppError::from(AiError::RateLimited {
            retry_after: Some(30),
            message: "Slow down".to_owned(),
        });
        assert_eq!(limited.kind, AppErrorKind::AiRateLimited);
        assert_eq!(
            limited.message,
            "The AI endpoint is busy. Try again in 30 seconds."
        );
        assert_eq!(limited.detail.as_deref(), Some("Slow down"));
        let missing = AppError::from(AiError::Refused {
            status: 404,
            message: "model not found".to_owned(),
        });
        assert_eq!(missing.kind, AppErrorKind::AiNetwork);
        let endpoint = AppError::from(AiError::InvalidEndpoint("Use https://.".to_owned()));
        assert_eq!(endpoint.kind, AppErrorKind::InvalidEdit);
        let cancelled = AppError::from(AiError::Cancelled);
        let json = serde_json::to_value(cancelled).unwrap();
        assert_eq!(json["kind"], "aiCancelled");
    }

    #[test]
    fn project_requests_need_a_model_and_consent() {
        let mut preferences = AiPreferences::default();
        let unset = project_model(&preferences).unwrap_err();
        assert_eq!(unset.kind, AppErrorKind::AiNotConfigured);
        preferences.endpoint = "http://localhost:11434/v1".to_owned();
        preferences.model = "llama3.2".to_owned();
        let unasked = project_model(&preferences).unwrap_err();
        assert_eq!(unasked.kind, AppErrorKind::AiConsentRequired);
        let detail = unasked.detail.as_deref();
        assert_eq!(detail, Some("http://localhost:11434/v1"));
        let endpoint = preferences.endpoint.clone();
        preferences.consented_endpoints.push(endpoint);
        assert_eq!(project_model(&preferences).unwrap(), "llama3.2");
    }

    #[test]
    fn topics_deserialize_from_their_tag() {
        let json = serde_json::json!({ "type": "drc", "id": "clearance:track:1" });
        let topic: AiTopic = serde_json::from_value(json).unwrap();
        let id = "clearance:track:1".to_owned();
        assert_eq!(topic, AiTopic::Drc { id });
        let json = serde_json::json!({
            "type": "simulation",
            "kind": "simConvergence",
            "message": "The operating point did not converge.",
            "detail": null
        });
        let topic: AiTopic = serde_json::from_value(json).unwrap();
        let AiTopic::Simulation { kind, detail, .. } = topic else {
            panic!("expected a simulation topic");
        };
        assert_eq!(kind, "simConvergence");
        assert_eq!(detail, None);
    }

    #[test]
    fn simulation_topics_are_clipped() {
        let project = Project::new(PathBuf::from("amp"), "amp", Uuid::nil()).unwrap();
        let session = Session::new(project);
        let topic = AiTopic::Simulation {
            kind: "k".repeat(100),
            message: "m".to_owned(),
            detail: Some("d".repeat(MAX_DETAIL_CHARS + 5)),
        };
        let explained = explanation_topic(&session, topic).unwrap();
        let Topic::Simulation { kind, detail, .. } = explained else {
            panic!("expected a simulation topic");
        };
        assert_eq!(kind.len(), MAX_KIND_CHARS);
        assert_eq!(detail.unwrap().len(), MAX_DETAIL_CHARS);
    }

    #[test]
    fn generation_prompts_are_trimmed_and_bounded() {
        let trimmed = generation_prompt("  A divider.\n").unwrap();
        assert_eq!(trimmed, "A divider.");
        let empty = generation_prompt(" \n ").unwrap_err();
        assert_eq!(empty.kind, AppErrorKind::InvalidEdit);
        let long = "x".repeat(MAX_PROMPT_CHARS + 1);
        let error = generation_prompt(&long).unwrap_err();
        let expected = "Describe the circuit in at most 4000 characters.";
        assert_eq!(error.message, expected);
        let longest = "x".repeat(MAX_PROMPT_CHARS);
        assert!(generation_prompt(&longest).is_ok());
    }

    #[test]
    fn a_generation_that_never_passed_reports_the_last_log() {
        let attempts = vec![
            Attempt {
                number: 1,
                phase: Phase::Compiling,
                log: "first".to_owned(),
            },
            Attempt {
                number: 2,
                phase: Phase::Simulating,
                log: "second".to_owned(),
            },
        ];
        let error = generation_error(GenerateError::Exhausted(attempts));
        assert_eq!(error.kind, AppErrorKind::AiMalformed);
        let expected = "No generated circuit passed its checks in 2 attempts.";
        assert!(error.message.starts_with(expected));
        assert_eq!(error.detail.as_deref(), Some("second"));
        let library = AppError::new(AppErrorKind::LibraryNotReady, "Not yet.", None);
        let error = generation_error(GenerateError::Library(library.clone()));
        assert_eq!(error, library);
        let cancelled = generation_error(GenerateError::Ai(AiError::Cancelled));
        assert_eq!(cancelled.kind, AppErrorKind::AiCancelled);
    }

    #[test]
    fn generation_types_use_the_ipc_names() {
        let progress = AiGenerationProgress {
            attempt: 2,
            max_attempts: 3,
            phase: AiPhase::from(Phase::CheckingErc),
            message: "Checking the electrical rules.".to_owned(),
        };
        let json = serde_json::to_value(&progress).unwrap();
        assert_eq!(json["phase"], "checkingErc");
        assert_eq!(json["maxAttempts"], 3);
        let stale = serde_json::to_value(candidate_stale()).unwrap();
        assert_eq!(stale["kind"], "aiCandidateStale");
        let json = serde_json::json!({ "endpoint": "", "model": "", "generationRetries": 5 });
        let edit: AiSettingsEdit = serde_json::from_value(json).unwrap();
        assert_eq!(edit.generation_retries, 5);
    }

    /// Saves, reads, and deletes a key in the real Windows credential store.
    #[cfg(windows)]
    #[test]
    fn keys_round_trip_through_the_credential_store() {
        let endpoint = format!("https://test.invalid/{}", Uuid::new_v4());
        assert_eq!(read_key(&endpoint).unwrap(), None);
        store_key(&endpoint, "sk-round-trip").unwrap();
        assert_eq!(
            read_key(&endpoint).unwrap().as_deref(),
            Some("sk-round-trip")
        );
        delete_key(&endpoint).unwrap();
        assert_eq!(read_key(&endpoint).unwrap(), None);
        delete_key(&endpoint).unwrap();
    }
}
