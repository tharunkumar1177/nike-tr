import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AcQuantity } from "./bindings/AcQuantity";
import type { AiCandidate } from "./bindings/AiCandidate";
import type { AiExplanation } from "./bindings/AiExplanation";
import type { AiReview } from "./bindings/AiReview";
import type { AiSettings } from "./bindings/AiSettings";
import type { AiSettingsEdit } from "./bindings/AiSettingsEdit";
import type { AiTopic } from "./bindings/AiTopic";
import type { AnalysisSettings } from "./bindings/AnalysisSettings";
import type { AppErrorKind } from "./bindings/AppErrorKind";
import type { AppInfo } from "./bindings/AppInfo";
import type { AutorouteResult } from "./bindings/AutorouteResult";
import type { AutorouteSettings } from "./bindings/AutorouteSettings";
import type { BoardDesignRules } from "./bindings/BoardDesignRules";
import type { BoardUpdateReview } from "./bindings/BoardUpdateReview";
import type { BoardUpdateSettings } from "./bindings/BoardUpdateSettings";
import type { DrcViolation } from "./bindings/DrcViolation";
import type { ErcRuleSetting } from "./bindings/ErcRuleSetting";
import type { ErcRuleSeverity } from "./bindings/ErcRuleSeverity";
import type { ErcViolation } from "./bindings/ErcViolation";
import type { FabricationReadiness } from "./bindings/FabricationReadiness";
import type { FabricationReport } from "./bindings/FabricationReport";
import type { FabricationSettings } from "./bindings/FabricationSettings";
import type { FootprintTransform } from "./bindings/FootprintTransform";
import type { LabelPlacement } from "./bindings/LabelPlacement";
import type { LibraryFootprint } from "./bindings/LibraryFootprint";
import type { LibraryHit } from "./bindings/LibraryHit";
import type { LibraryStatus } from "./bindings/LibraryStatus";
import type { LibrarySymbol } from "./bindings/LibrarySymbol";
import type { OpAnnotation } from "./bindings/OpAnnotation";
import type { ProbeResult } from "./bindings/ProbeResult";
import type { ProbeTarget } from "./bindings/ProbeTarget";
import type { ProjectProperties } from "./bindings/ProjectProperties";
import type { ProjectSnapshot } from "./bindings/ProjectSnapshot";
import type { RecentProject } from "./bindings/RecentProject";
import type { SimulationFinished } from "./bindings/SimulationFinished";
import type { SymbolField } from "./bindings/SymbolField";
import type { SymbolPlacement } from "./bindings/SymbolPlacement";
import type { SymbolTransform } from "./bindings/SymbolTransform";
import type { TraceReadout } from "./bindings/TraceReadout";
import type { TrackRoute } from "./bindings/TrackRoute";
import type { WaveformPoint } from "./bindings/WaveformPoint";
import type { Xy } from "./bindings/Xy";
import type { ZoneProperties } from "./bindings/ZoneProperties";

export const DOCUMENT_CHANGED_EVENT = "document-changed";
export const MENU_EVENT = "menu-action";
export const CLOSE_REQUESTED_EVENT = "close-requested";
export const OPEN_RECENT_PREFIX = "open-recent:";

export function getAppInfo(): Promise<AppInfo> {
  return invoke<AppInfo>("get_app_info");
}

export function getProject(): Promise<ProjectSnapshot | null> {
  return invoke<ProjectSnapshot | null>("get_project");
}

export function createProject(
  parent: string,
  name: string,
): Promise<ProjectSnapshot> {
  return invoke<ProjectSnapshot>("create_project", { parent, name });
}

export function openProject(path: string): Promise<ProjectSnapshot> {
  return invoke<ProjectSnapshot>("open_project", { path });
}

export function saveProject(): Promise<void> {
  return invoke<void>("save_project");
}

export function saveProjectAs(
  parent: string,
  name: string,
): Promise<ProjectSnapshot> {
  return invoke<ProjectSnapshot>("save_project_as", { parent, name });
}

export function closeProject(): Promise<void> {
  return invoke<void>("close_project");
}

export function editProjectProperties(
  properties: ProjectProperties,
): Promise<void> {
  return invoke<void>("edit_project_properties", { properties });
}

export function undo(): Promise<void> {
  return invoke<void>("undo");
}

export function redo(): Promise<void> {
  return invoke<void>("redo");
}

export function placeSymbol(placement: SymbolPlacement): Promise<void> {
  return invoke<void>("place_symbol", { placement });
}

export function moveSymbols(
  uuids: string[],
  dxNm: number,
  dyNm: number,
): Promise<void> {
  return invoke<void>("move_symbols", { uuids, dxNm, dyNm });
}

export function transformSymbols(
  uuids: string[],
  transform: SymbolTransform,
): Promise<void> {
  return invoke<void>("transform_symbols", { uuids, transform });
}

export function deleteSymbols(uuids: string[]): Promise<void> {
  return invoke<void>("delete_symbols", { uuids });
}

export function drawWire(points: Xy[]): Promise<void> {
  return invoke<void>("draw_wire", { points });
}

export function placeLabel(label: LabelPlacement): Promise<void> {
  return invoke<void>("place_label", { label });
}

export function moveWiring(
  uuids: string[],
  dxNm: number,
  dyNm: number,
): Promise<void> {
  return invoke<void>("move_wiring", { uuids, dxNm, dyNm });
}

export function rotateLabels(uuids: string[], steps: number): Promise<void> {
  return invoke<void>("rotate_labels", { uuids, steps });
}

export function deleteWiring(uuids: string[]): Promise<void> {
  return invoke<void>("delete_wiring", { uuids });
}

export function getSymbolFields(uuid: string): Promise<SymbolField[]> {
  return invoke<SymbolField[]>("get_symbol_fields", { uuid });
}

export function editSymbolFields(
  uuid: string,
  fields: SymbolField[],
): Promise<void> {
  return invoke<void>("edit_symbol_fields", { uuid, fields });
}

export function setSymbolField(
  uuid: string,
  name: string,
  value: string,
): Promise<void> {
  return invoke<void>("set_symbol_field", { uuid, name, value });
}

export function placeNoConnect(position: Xy): Promise<void> {
  return invoke<void>("place_no_connect", { position });
}

/** Numbers every unannotated symbol; resolves to how many were numbered. */
export function annotateSchematic(): Promise<number> {
  return invoke<number>("annotate_schematic");
}

/** Runs the electrical rules check: errors first, then warnings. */
export function runErc(): Promise<ErcViolation[]> {
  return invoke<ErcViolation[]>("run_erc");
}

export function getErcRules(): Promise<ErcRuleSetting[]> {
  return invoke<ErcRuleSetting[]>("get_erc_rules");
}

export function editErcSeverities(
  severities: Record<string, ErcRuleSeverity>,
): Promise<void> {
  return invoke<void>("edit_erc_severities", { severities });
}

export const SIMULATION_PROGRESS_EVENT = "simulation-progress";

/** Replaces the analysis in `tron.json` as one undo step. */
export function editAnalysisSettings(
  analysis: AnalysisSettings | null,
): Promise<void> {
  return invoke<void>("edit_analysis_settings", { analysis });
}

/** Checks the schematic and runs its analysis; emits simulation progress. */
export function startSimulation(): Promise<SimulationFinished> {
  return invoke<SimulationFinished>("start_simulation");
}

/** Stops the run in progress, which then fails with `simCancelled`. */
export function cancelSimulation(): Promise<void> {
  return invoke<void>("cancel_simulation");
}

export function fetchOpAnnotations(runId: string): Promise<OpAnnotation[]> {
  return invoke<OpAnnotation[]>("fetch_op_annotations", { runId });
}

/**
 * The samples of `vector` in run `runId` between `minX` and `maxX` (`null` for the end of
 * the run), reduced to at most `budget` so peaks stay visible. An AC run's vectors need
 * `acQuantity`, and are reduced on a log frequency axis.
 */
export function fetchWaveform(
  runId: string,
  vector: string,
  acQuantity: AcQuantity | null,
  minX: number | null,
  maxX: number | null,
  budget: number,
): Promise<WaveformPoint[]> {
  return invoke<WaveformPoint[]>("fetch_waveform", {
    runId,
    vector,
    acQuantity,
    minX,
    maxX,
    budget,
  });
}

/**
 * The exact statistics of `vector` in run `runId` between `minX` and `maxX` (`null` for
 * the end of the run), and its value at each of `cursors`. An AC run's vectors need
 * `acQuantity`, have no average or RMS, and are interpolated on log frequency.
 */
export function measureTrace(
  runId: string,
  vector: string,
  acQuantity: AcQuantity | null,
  minX: number | null,
  maxX: number | null,
  cursors: number[],
): Promise<TraceReadout> {
  return invoke<TraceReadout>("measure_trace", {
    runId,
    vector,
    acQuantity,
    minX,
    maxX,
    cursors,
  });
}

/** What the probed item `target` measures in run `runId`. */
export function resolveProbe(
  runId: string,
  target: ProbeTarget,
): Promise<ProbeResult> {
  return invoke<ProbeResult>("resolve_probe", { runId, target });
}

/**
 * Compares the schematic with the board under `settings` without changing either. The
 * review carries the document revision it was planned against.
 */
export function planBoardUpdate(
  settings: BoardUpdateSettings,
): Promise<BoardUpdateReview> {
  return invoke<BoardUpdateReview>("plan_board_update", { settings });
}

/**
 * Applies the update reviewed at `baseRevision` as one undo step; fails with
 * `boardUpdateConflict` when the document has moved past that revision.
 */
export function applyBoardUpdate(
  baseRevision: number,
  settings: BoardUpdateSettings,
): Promise<void> {
  return invoke<void>("apply_board_update", { baseRevision, settings });
}

/** Moves every footprint in `uuids` by the same offset as one undo step. */
export function moveFootprints(
  uuids: string[],
  dxNm: number,
  dyNm: number,
): Promise<void> {
  return invoke<void>("move_footprints", { uuids, dxNm, dyNm });
}

/** Rotates or flips every footprint in `uuids` about its own origin as one undo step. */
export function transformFootprints(
  uuids: string[],
  transform: FootprintTransform,
): Promise<void> {
  return invoke<void>("transform_footprints", { uuids, transform });
}

/** Replaces the board outline with one closed polygon as one undo step. */
export function editBoardOutline(points: Xy[]): Promise<void> {
  return invoke<void>("edit_board_outline", { points });
}

/** Gives the board `copperLayers` copper layers with KiCad's default stackup. */
export function editStackup(copperLayers: number): Promise<void> {
  return invoke<void>("edit_stackup", { copperLayers });
}

/** Stores the board design rules in the `.kicad_pro` as one undo step. */
export function editDesignRules(rules: BoardDesignRules): Promise<void> {
  return invoke<void>("edit_design_rules", { rules });
}

/** Commits a finished route, its tracks and vias, as one undo step. */
export function routeTrack(route: TrackRoute): Promise<void> {
  return invoke<void>("route_track", { route });
}

/** Removes the tracks, vias, and zones in `uuids` as one undo step. */
export function deleteRoutes(uuids: string[]): Promise<void> {
  return invoke<void>("delete_routes", { uuids });
}

/** Adds an unfilled zone with `zone`'s settings inside `outline` as one undo step. */
export function addZone(zone: ZoneProperties, outline: Xy[]): Promise<void> {
  return invoke<void>("add_zone", { zone, outline });
}

/** Gives the zone `uuid` new settings as one undo step, dropping its fill. */
export function editZone(uuid: string, zone: ZoneProperties): Promise<void> {
  return invoke<void>("edit_zone", { uuid, zone });
}

/** Fills every copper zone as one undo step. */
export function fillZones(): Promise<void> {
  return invoke<void>("fill_zones");
}

/** Removes the fill of every zone as one undo step. */
export function unfillZones(): Promise<void> {
  return invoke<void>("unfill_zones");
}

/** Runs the design rules check: violations sorted by rule. */
export function runDrc(): Promise<DrcViolation[]> {
  return invoke<DrcViolation[]>("run_drc");
}

/** Emitted as an autorouting run moves on, with each line of the router's log. */
export const AUTOROUTE_PROGRESS_EVENT = "autoroute-progress";

/**
 * Routes the board with the bundled autorouter and adds its routes as one
 * undo step. Fails with `autorouteStale` if the board changes meanwhile.
 */
export function startAutorouting(
  settings: AutorouteSettings,
): Promise<AutorouteResult> {
  return invoke<AutorouteResult>("start_autorouting", { settings });
}

/** Stops the autorouting run in progress, leaving the board unchanged. */
export function cancelAutorouting(): Promise<void> {
  return invoke<void>("cancel_autorouting");
}

/** Runs the design rules check and reports what a board house might reject. */
export function checkFabricationReadiness(): Promise<FabricationReadiness> {
  return invoke<FabricationReadiness>("check_fabrication_readiness");
}

/** Writes the fabrication package of the open board into `settings.directory`. */
export function exportFabrication(
  settings: FabricationSettings,
): Promise<FabricationReport> {
  return invoke<FabricationReport>("export_fabrication", { settings });
}

/** Opens the folder `path` in the system file manager. */
export function openFolder(path: string): Promise<void> {
  return invoke<void>("open_folder", { path });
}

export function listRecentProjects(): Promise<RecentProject[]> {
  return invoke<RecentProject[]>("list_recent_projects");
}

export function removeRecentProject(path: string): Promise<RecentProject[]> {
  return invoke<RecentProject[]>("remove_recent_project", { path });
}

export function closeWindow(): Promise<void> {
  return invoke<void>("close_window");
}

export const LIBRARY_STATUS_EVENT = "library-status";
export const MAX_LIBRARY_RESULTS = 200;

export function getLibraryStatus(): Promise<LibraryStatus> {
  return invoke<LibraryStatus>("get_library_status");
}

export function downloadLibrary(): Promise<LibraryStatus> {
  return invoke<LibraryStatus>("download_library");
}

export function declineLibraryDownload(): Promise<LibraryStatus> {
  return invoke<LibraryStatus>("decline_library_download");
}

export function cancelLibraryDownload(): Promise<LibraryStatus> {
  return invoke<LibraryStatus>("cancel_library_download");
}

export function searchLibrary(
  query: string,
  limit: number = MAX_LIBRARY_RESULTS,
): Promise<LibraryHit[]> {
  return invoke<LibraryHit[]>("search_library", { query, limit });
}

export function getLibrarySymbol(id: number): Promise<LibrarySymbol | null> {
  return invoke<LibrarySymbol | null>("get_library_symbol", { id });
}

export function getLibraryFootprint(
  id: number,
): Promise<LibraryFootprint | null> {
  return invoke<LibraryFootprint | null>("get_library_footprint", { id });
}

/** Emitted with an `AiChunk` for each piece of an explanation as it arrives. */
export const AI_CHUNK_EVENT = "ai-chunk";

/** The AI settings, with whether a key is saved for the endpoint. */
export function getAiSettings(): Promise<AiSettings> {
  return invoke<AiSettings>("get_ai_settings");
}

/** Saves the endpoint and model; the endpoint comes back normalized. */
export function editAiSettings(settings: AiSettingsEdit): Promise<AiSettings> {
  return invoke<AiSettings>("edit_ai_settings", { settings });
}

/** Saves the API key of the saved endpoint in the system credential store. */
export function setAiKey(key: string): Promise<AiSettings> {
  return invoke<AiSettings>("set_ai_key", { key });
}

/** Deletes the API key of the saved endpoint. */
export function clearAiKey(): Promise<AiSettings> {
  return invoke<AiSettings>("clear_ai_key");
}

/** Records that the user agreed to send project data to the saved endpoint. */
export function recordAiConsent(): Promise<AiSettings> {
  return invoke<AiSettings>("record_ai_consent");
}

/** Lists the endpoint's models. Sends no project data. */
export function testAiConnection(): Promise<string[]> {
  return invoke<string[]>("test_ai_connection");
}

/** Asks the model to review the open design. */
export function reviewDesign(): Promise<AiReview> {
  return invoke<AiReview>("review_design");
}

/** Explains a result; pieces arrive as `AI_CHUNK_EVENT`s meanwhile. */
export function explainFinding(topic: AiTopic): Promise<AiExplanation> {
  return invoke<AiExplanation>("explain_finding", { topic });
}

/** Emitted with an `AiGenerationProgress` at each step of a generation. */
export const AI_GENERATION_EVENT = "ai-generation";

/**
 * Asks the model for the circuit `prompt` describes, retrying with each
 * failure's log; resolves only with a circuit that passed every check. Steps
 * arrive as `AI_GENERATION_EVENT`s meanwhile.
 */
export function generateCircuit(prompt: string): Promise<AiCandidate> {
  return invoke<AiCandidate>("generate_circuit", { prompt });
}

/**
 * Merges a generated circuit as one undo step; fails with `aiCandidateStale`
 * when the document has moved past `baseRevision`.
 */
export function mergeAiCandidate(
  candidateId: string,
  baseRevision: number,
): Promise<void> {
  return invoke<void>("merge_ai_candidate", { candidateId, baseRevision });
}

/** Cancels the running AI request, which then fails with `aiCancelled`. */
export function cancelAiRequest(): Promise<void> {
  return invoke<void>("cancel_ai_request");
}

/**
 * Listens for a core event until the returned function is called. Safe to
 * call from an effect: unsubscribing before `listen` resolves still detaches.
 */
export function subscribe<T>(
  event: string,
  handler: (payload: T) => void,
): () => void {
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<T>(event, (message) => handler(message.payload)).then(
    (detach) => {
      if (disposed) {
        detach();
      } else {
        unlisten = detach;
      }
    },
    (error: unknown) => {
      console.error(
        `Could not listen for ${event}: ${describeIpcError(error)}`,
      );
    },
  );
  return () => {
    disposed = true;
    unlisten?.();
  };
}

export interface ErrorReport {
  kind: AppErrorKind | null;
  message: string;
  detail: string | null;
}

export function toErrorReport(error: unknown): ErrorReport {
  if (
    typeof error === "object" &&
    error !== null &&
    "kind" in error &&
    typeof error.kind === "string" &&
    "message" in error &&
    typeof error.message === "string"
  ) {
    const detail =
      "detail" in error && typeof error.detail === "string"
        ? error.detail
        : null;
    return {
      kind: error.kind as AppErrorKind,
      message: error.message,
      detail,
    };
  }
  return { kind: null, message: describeIpcError(error), detail: null };
}

export function describeIpcError(error: unknown): string {
  if (typeof error === "string" && error.length > 0) {
    return error;
  }
  if (error instanceof Error && error.message.length > 0) {
    return error.message;
  }
  if (
    typeof error === "object" &&
    error !== null &&
    "message" in error &&
    typeof error.message === "string" &&
    error.message.length > 0
  ) {
    return error.message;
  }
  return "The desktop core returned an error without a message.";
}
