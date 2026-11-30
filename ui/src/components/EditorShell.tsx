/**
 * The editor: the toolbar, the schematic or board canvas, the panels docked
 * beside and below it (library, layers, ERC, DRC, simulation, and the AI
 * assistant), and the status bar. Owns the rules check results, the AI
 * requests, and which drawing mode is on.
 */
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  type ExplainState,
  type ReviewState,
  explainLabel,
  requestWithConsent,
  reviewSummary,
  simulationTopic,
} from "../ai";
import type { AiChunk } from "../bindings/AiChunk";
import type { AiLocation } from "../bindings/AiLocation";
import type { AiSettings } from "../bindings/AiSettings";
import type { AiTopic } from "../bindings/AiTopic";
import type { BoardZone } from "../bindings/BoardZone";
import type { DrcViolation } from "../bindings/DrcViolation";
import type { ErcViolation } from "../bindings/ErcViolation";
import type { LibraryHit } from "../bindings/LibraryHit";
import type { OpAnnotation } from "../bindings/OpAnnotation";
import type { ProbeResult } from "../bindings/ProbeResult";
import type { ProbeTarget } from "../bindings/ProbeTarget";
import type { ProjectSnapshot } from "../bindings/ProjectSnapshot";
import type { SimulationProgress } from "../bindings/SimulationProgress";
import type { Xy } from "../bindings/Xy";
import { BOARD_GRID_NM } from "../board";
import { copperLayerNames } from "../boardSetup";
import { failedAnnouncement, finishedAnnouncement } from "../convergence";
import {
  AI_CHUNK_EVENT,
  SIMULATION_PROGRESS_EVENT,
  cancelAiRequest,
  cancelSimulation,
  describeIpcError,
  explainFinding,
  fetchOpAnnotations,
  getAiSettings,
  resolveProbe,
  reviewDesign,
  runDrc,
  runErc,
  startSimulation,
  subscribe,
  toErrorReport,
} from "../ipc";
import type { ErcMarker } from "../schematicDraw";
import { useAiGeneration } from "../useAiGeneration";
import type { LibraryStatusState } from "../useLibraryStatus";
import {
  type ScreenPoint,
  type Size,
  type Viewport,
  formatZoom,
} from "../viewport";
import { AiConsentDialog } from "./AiConsentDialog";
import { AiExplainPanel } from "./AiExplainPanel";
import { AiGeneratePanel } from "./AiGeneratePanel";
import { AiReviewPanel } from "./AiReviewPanel";
import { BoardCanvas } from "./BoardCanvas";
import { LayersPanel } from "./LayersPanel";
import { LibraryPanel } from "./LibraryPanel";
import { RulesPanel, type RuleViolation } from "./RulesPanel";
import { SimPanel, type SimRun } from "./SimPanel";
import {
  type CanvasTool,
  type PlacementRequest,
  SchematicCanvas,
} from "./SchematicCanvas";
import { StatusBar, type StatusHint } from "./StatusBar";
import { type EditorView, Toolbar } from "./Toolbar";
import type { Trace } from "./WaveformViewer";

/** The last rules check run, and the document revision it checked. */
interface CheckResults<V> {
  violations: V[];
  revision: number;
  directory: string;
}

/** The document revision a simulation ran on. */
interface SimSource {
  revision: number;
  directory: string;
}

const NO_MARKERS: ErcMarker[] = [];
const NO_ANNOTATIONS: OpAnnotation[] = [];
const IDLE: SimRun = { state: "idle" };
const ELAPSED_TICK_MS = 100;
/** Windows narrower than this open the board view with the Layers panel closed. */
const LAYERS_PANEL_MIN_WIDTH_PX = 900;
const NO_LAYERS: ReadonlySet<string> = new Set();

/** Whether the window is wide enough to open with the Layers panel shown. */
function wideWindow(): boolean {
  return window.innerWidth >= LAYERS_PANEL_MIN_WIDTH_PX;
}
const NO_RUN_NOTICE =
  "Simulation out of date or not found. Run a simulation to plot.";
const REVIEW_IDLE: ReviewState = { status: "idle" };
const REVIEW_RUNNING: ReviewState = { status: "running" };
const REVIEW_CANCELLED: ReviewState = { status: "cancelled" };

/** A pending question whether project data may go to `endpoint`. */
interface ConsentAsk {
  endpoint: string;
  resolve: (allowed: boolean) => void;
}

function countOf(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}

/** What screen readers hear when the `check` run finishes. */
function checkSummary(check: string, violations: RuleViolation[]): string {
  if (violations.length === 0) {
    return `${check} complete: No violations found`;
  }
  const errors = violations.filter((item) => item.severity === "error").length;
  const warnings = violations.length - errors;
  return `${check} complete: ${countOf(errors, "error")}, ${countOf(warnings, "warning")}`;
}

/** The second line of an ERC row: the items the violation involves. */
function ercDetail(violation: ErcViolation): string {
  return violation.items.join(", ");
}

/** The second line of a DRC row: the layer the violation is on. */
function drcDetail(violation: DrcViolation): string {
  return violation.layer ?? "Board";
}

interface EditorShellProps {
  project: ProjectSnapshot;
  view: EditorView;
  onViewChange: (view: EditorView) => void;
  viewport: Viewport | null;
  boardViewport: Viewport | null;
  onBoardViewportChange: (update: (viewport: Viewport) => Viewport) => void;
  onUpdateBoard: () => void;
  onEditOutline: () => void;
  onEditStackup: () => void;
  onEditDesignRules: () => void;
  /** A one-off board message, such as the result of an update. */
  boardNotice: string | null;
  onBoardNoticeConsumed: () => void;
  controlsDisabled: boolean;
  library: LibraryStatusState;
  /** Counts annotation requests from the menu; each increase runs one. */
  annotateTicket: number;
  /** Counts Electrical Rules Checker menu requests; each toggles the panel. */
  ercTicket: number;
  /** Counts Design Rules Checker menu requests; each toggles the panel. */
  drcTicket: number;
  /** Counts requests to show the DRC panel; each opens it and checks again. */
  drcShowTicket: number;
  /** Work running in the background, shown in the status bar. */
  activity: string | null;
  /** A zone outline was closed; asks for the new zone's settings. */
  onAddZone: (outline: Xy[], layer: string) => void;
  onEditZone: (zone: BoardZone) => void;
  onFillZones: () => void;
  /** Increases when the ERC rule severities change; an open panel re-runs. */
  ercSettingsVersion: number;
  /** Counts Run Simulation menu requests; each increase starts one run. */
  simulationTicket: number;
  onOpenSimulationSettings: () => void;
  /** Counts AI Design Review menu requests; each toggles the panel. */
  aiReviewTicket: number;
  /** Counts Generate Circuit menu requests; each toggles the panel. */
  aiGenerateTicket: number;
  /** Increases when the AI settings may have changed; the panel reloads them. */
  aiSettingsVersion: number;
  onOpenAiSettings: () => void;
  onViewportChange: (update: (viewport: Viewport) => Viewport) => void;
  onCanvasResize: (size: Size) => void;
  onUndo: () => void;
  onRedo: () => void;
  onOpenProperties: () => void;
  onOpenErcSeverities: () => void;
  onDownloadLibrary: () => void;
}

export function EditorShell({
  project,
  view,
  onViewChange,
  viewport,
  boardViewport,
  onBoardViewportChange,
  onUpdateBoard,
  onEditOutline,
  onEditStackup,
  onEditDesignRules,
  boardNotice,
  onBoardNoticeConsumed,
  controlsDisabled,
  library,
  annotateTicket,
  ercTicket,
  drcTicket,
  drcShowTicket,
  activity,
  onAddZone,
  onEditZone,
  onFillZones,
  ercSettingsVersion,
  simulationTicket,
  onOpenSimulationSettings,
  aiReviewTicket,
  aiGenerateTicket,
  aiSettingsVersion,
  onOpenAiSettings,
  onViewportChange,
  onCanvasResize,
  onUndo,
  onRedo,
  onOpenProperties,
  onOpenErcSeverities,
  onDownloadLibrary,
}: EditorShellProps) {
  const ercTicketRef = useRef(ercTicket);
  const ercSettingsRef = useRef(ercSettingsVersion);
  const [ercOpen, setErcOpen] = useState(false);
  const [ercResults, setErcResults] =
    useState<CheckResults<ErcViolation> | null>(null);
  const [ercRunning, setErcRunning] = useState(false);
  const [ercError, setErcError] = useState<string | null>(null);
  const [ercAnnouncement, setErcAnnouncement] = useState("");
  const [selectedViolation, setSelectedViolation] = useState<string | null>(
    null,
  );
  const [focusRequest, setFocusRequest] = useState<Xy | null>(null);
  const [cursor, setCursor] = useState<ScreenPoint | null>(null);
  const [hint, setHint] = useState<StatusHint | null>(null);
  const [libraryOpen, setLibraryOpen] = useState(false);
  const [placementRequest, setPlacementRequest] =
    useState<PlacementRequest | null>(null);
  const [symbolDrag, setSymbolDrag] = useState<LibraryHit | null>(null);
  const [wireMode, setWireMode] = useState(false);
  const [noConnectMode, setNoConnectMode] = useState(false);
  const [probeMode, setProbeMode] = useState(false);
  const [toolRequest, setToolRequest] = useState<CanvasTool | null>(null);
  const [ratsnestVisible, setRatsnestVisible] = useState(true);
  const [routeMode, setRouteMode] = useState(false);
  const [zoneMode, setZoneMode] = useState(false);
  const drcTicketRef = useRef(drcTicket);
  const drcShowTicketRef = useRef(drcShowTicket);
  const [drcOpen, setDrcOpen] = useState(false);
  const [drcResults, setDrcResults] =
    useState<CheckResults<DrcViolation> | null>(null);
  const [drcRunning, setDrcRunning] = useState(false);
  const [drcError, setDrcError] = useState<string | null>(null);
  const [drcAnnouncement, setDrcAnnouncement] = useState("");
  const [selectedDrcId, setSelectedDrcId] = useState<string | null>(null);
  const [boardFocus, setBoardFocus] = useState<Xy | null>(null);
  const [layersOpen, setLayersOpen] = useState(wideWindow);
  const [activeLayer, setActiveLayer] = useState("F.Cu");
  const [hiddenLayers, setHiddenLayers] = useState(NO_LAYERS);
  const board = view === "board";
  const copperLayers = project.stackup.copperLayers;
  const layers = useMemo(() => copperLayerNames(copperLayers), [copperLayers]);
  const fallbackLayer = layers[0] ?? activeLayer;
  const shownLayer = layers.includes(activeLayer) ? activeLayer : fallbackLayer;
  const visibleLayers = useMemo(() => {
    const shown = layers.filter(
      (layer) => layer === shownLayer || !hiddenLayers.has(layer),
    );
    return new Set(shown);
  }, [layers, shownLayer, hiddenLayers]);

  /** Shows `layer` if the user hid it, or hides it. */
  const toggleLayer = (layer: string) => {
    setHiddenLayers((hidden) => {
      const next = new Set(hidden);
      if (!next.delete(layer)) {
        next.add(layer);
      }
      return next;
    });
  };
  const shownViewport = board ? boardViewport : viewport;
  const zoomLabel = shownViewport ? formatZoom(shownViewport.zoom) : "—";

  const results =
    ercResults && ercResults.directory === project.directory
      ? ercResults
      : null;
  const ercStale = results !== null && results.revision !== project.revision;
  const ercMarkers = ercOpen && results ? results.violations : NO_MARKERS;

  const drcShown =
    drcResults && drcResults.directory === project.directory
      ? drcResults
      : null;
  const drcStale = drcShown !== null && drcShown.revision !== project.revision;
  const drcMarkers = drcOpen && drcShown ? drcShown.violations : NO_MARKERS;

  /** Turns route mode on or off; it and zone mode are never on together. */
  const changeRouteMode = (active: boolean) => {
    setRouteMode(active);
    if (active) {
      setZoneMode(false);
    }
  };

  /** Turns zone mode on or off; it and route mode are never on together. */
  const changeZoneMode = (active: boolean) => {
    setZoneMode(active);
    if (active) {
      setRouteMode(false);
    }
  };

  const runDrcCheck = () => {
    const { revision, directory } = project;
    setDrcRunning(true);
    setDrcError(null);
    void runDrc()
      .then(
        (violations) => {
          setDrcResults({ violations, revision, directory });
          setDrcAnnouncement(checkSummary("DRC", violations));
          setSelectedDrcId((selected) =>
            violations.some((item) => item.id === selected) ? selected : null,
          );
        },
        (error: unknown) => setDrcError(describeIpcError(error)),
      )
      .finally(() => setDrcRunning(false));
  };

  const runDrcRef = useRef(runDrcCheck);
  useLayoutEffect(() => {
    runDrcRef.current = runDrcCheck;
  });

  useEffect(() => {
    if (drcTicket === drcTicketRef.current) {
      return;
    }
    drcTicketRef.current = drcTicket;
    setDrcOpen((open) => !open);
  }, [drcTicket]);

  useEffect(() => {
    if (drcShowTicket === drcShowTicketRef.current) {
      return;
    }
    drcShowTicketRef.current = drcShowTicket;
    setDrcOpen(true);
    runDrcRef.current();
  }, [drcShowTicket]);

  useEffect(() => {
    // After the first run, an open panel checks the board again after each edit.
    if (drcOpen && drcStale && !drcRunning && drcError === null) {
      runDrcRef.current();
    }
  }, [drcOpen, drcStale, drcRunning, drcError]);

  const jumpToDrc = (violation: DrcViolation) => {
    setSelectedDrcId(violation.id);
    setBoardFocus(violation.position);
  };

  const simTicketRef = useRef(simulationTicket);
  const simStartRef = useRef(0);
  const [simOpen, setSimOpen] = useState(false);
  const [simRun, setSimRun] = useState<SimRun>(IDLE);
  const [simSource, setSimSource] = useState<SimSource | null>(null);
  const [simAnnouncement, setSimAnnouncement] = useState("");
  const [opAnnotations, setOpAnnotations] = useState(NO_ANNOTATIONS);
  const [annotationsVisible, setAnnotationsVisible] = useState(true);
  const [traces, setTraces] = useState<Trace[]>([]);

  const simCurrent =
    simSource === null || simSource.directory === project.directory;
  const run = simCurrent ? simRun : IDLE;
  const simRunning = run.state === "running";
  const simStale =
    simCurrent && simSource !== null && simSource.revision !== project.revision;
  const shownAnnotations =
    simCurrent && !simStale && annotationsVisible
      ? opAnnotations
      : NO_ANNOTATIONS;

  const toggleErc = () => {
    setSimOpen(false);
    setErcOpen((open) => !open);
  };

  useEffect(() => {
    if (ercTicket === ercTicketRef.current) {
      return;
    }
    ercTicketRef.current = ercTicket;
    setSimOpen(false);
    setErcOpen((open) => !open);
  }, [ercTicket]);

  const elapsed = () => performance.now() - simStartRef.current;

  const runSimulation = () => {
    if (simRunning) {
      return;
    }
    const { revision, directory } = project;
    simStartRef.current = performance.now();
    setErcOpen(false);
    setSimOpen(true);
    setSimSource({ revision, directory });
    setOpAnnotations(NO_ANNOTATIONS);
    setSimRun({ state: "running", progress: null, elapsedMs: 0 });
    setSimAnnouncement("Simulation started.");
    void startSimulation()
      .then(async (finished) => {
        const annotations =
          finished.scale === null
            ? await fetchOpAnnotations(finished.runId)
            : NO_ANNOTATIONS;
        const elapsedMs = elapsed();
        setOpAnnotations(annotations);
        setSimRun({ state: "finished", elapsedMs, result: finished });
        setSimAnnouncement(
          finishedAnnouncement(elapsedMs, finished.convergence),
        );
      })
      .catch((error: unknown) => {
        const report = toErrorReport(error);
        if (report.kind === "simCancelled") {
          setSimRun({ state: "cancelled", elapsedMs: elapsed() });
          setSimAnnouncement("Simulation cancelled.");
        } else {
          setSimRun({ state: "failed", error: report });
          setSimAnnouncement(failedAnnouncement(report));
        }
      });
  };

  const cancelRun = () => {
    cancelSimulation().catch((error: unknown) =>
      setSimAnnouncement(
        `Couldn't cancel the simulation: ${describeIpcError(error)}`,
      ),
    );
  };

  const simActionsRef = useRef({ runSimulation, cancelRun, simRunning });
  useLayoutEffect(() => {
    simActionsRef.current = { runSimulation, cancelRun, simRunning };
  });

  useEffect(() => {
    if (simulationTicket === simTicketRef.current) {
      return;
    }
    simTicketRef.current = simulationTicket;
    simActionsRef.current.runSimulation();
  }, [simulationTicket]);

  useEffect(() => {
    if (!simRunning) {
      return;
    }
    const timer = window.setInterval(() => {
      const elapsedMs = performance.now() - simStartRef.current;
      setSimRun((current) =>
        current.state === "running" ? { ...current, elapsedMs } : current,
      );
    }, ELAPSED_TICK_MS);
    return () => window.clearInterval(timer);
  }, [simRunning]);

  useEffect(() => {
    const onProgress = ({ percentage }: SimulationProgress) =>
      setSimRun((current) =>
        current.state === "running"
          ? { ...current, progress: percentage }
          : current,
      );
    return subscribe(SIMULATION_PROGRESS_EVENT, onProgress);
  }, []);

  const probe = async (target: ProbeTarget): Promise<string> => {
    if (run.state !== "finished" || simStale || run.result.scale === null) {
      return NO_RUN_NOTICE;
    }
    let result: ProbeResult;
    try {
      result = await resolveProbe(run.result.runId, target);
    } catch (error) {
      if (toErrorReport(error).kind === "simNotFound") {
        return NO_RUN_NOTICE;
      }
      throw error;
    }
    switch (result.kind) {
      case "ground":
        return "Ground is always 0 V.";
      case "noCurrent":
        return `No current available for ${result.reference}.`;
      case "notSimulated":
        return "No simulation data available for unsimulated item.";
      case "vector": {
        const { vector, label, quantity } = result;
        setSimOpen(true);
        setErcOpen(false);
        if (traces.some((trace) => trace.vector === vector)) {
          setTraces((shown) => shown.filter((item) => item.vector !== vector));
          return `Removed probe from ${label}.`;
        }
        setTraces((shown) => [...shown, { vector, label, quantity }]);
        return quantity === "voltage"
          ? `Probed voltage at ${label}.`
          : `Probed current through ${label}.`;
      }
    }
  };

  const aiTicketRef = useRef(aiReviewTicket);
  const generateTicketRef = useRef(aiGenerateTicket);
  const aiDirectoryRef = useRef(project.directory);
  const aiBusyRef = useRef(false);
  const reviewRequestRef = useRef(0);
  const explainRequestRef = useRef(0);
  const [aiSettings, setAiSettings] = useState<AiSettings | null>(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [generateOpen, setGenerateOpen] = useState(false);
  const [review, setReview] = useState<ReviewState>(REVIEW_IDLE);
  const [reviewAnnouncement, setReviewAnnouncement] = useState("");
  const [explain, setExplain] = useState<ExplainState | null>(null);
  const [explainAnnouncement, setExplainAnnouncement] = useState("");
  const [consent, setConsent] = useState<ConsentAsk | null>(null);
  const reviewRunning = review.status === "running";
  const explaining = explain?.status === "streaming";
  const reviewStale =
    review.status === "done" && review.revision !== project.revision;

  useLayoutEffect(() => {
    aiBusyRef.current = reviewRunning || explaining || generation.running;
  });

  useEffect(() => {
    return () => {
      // A request for a project that is no longer open has no one to show it.
      if (aiBusyRef.current) {
        cancelAiRequest().catch(() => undefined);
      }
    };
  }, []);

  useEffect(() => {
    if (project.directory === aiDirectoryRef.current) {
      return;
    }
    aiDirectoryRef.current = project.directory;
    reviewRequestRef.current += 1;
    explainRequestRef.current += 1;
    setReview(REVIEW_IDLE);
    setExplain(null);
  }, [project.directory]);

  useEffect(() => {
    if (!reviewOpen && !generateOpen) {
      return;
    }
    let current = true;
    getAiSettings().then(
      (settings) => {
        if (current) {
          setAiSettings(settings);
        }
      },
      () => {
        if (current) {
          setAiSettings(null);
        }
      },
    );
    return () => {
      current = false;
    };
  }, [reviewOpen, generateOpen, aiSettingsVersion]);

  useEffect(() => {
    const onChunk = ({ text }: AiChunk) =>
      setExplain((current) =>
        current?.status === "streaming"
          ? { ...current, text: current.text + text }
          : current,
      );
    return subscribe(AI_CHUNK_EVENT, onChunk);
  }, []);

  /** Asks whether project data may go to `endpoint`; resolves with the answer. */
  const askConsent = (endpoint: string) => {
    return new Promise<boolean>((resolve) => {
      setConsent({ endpoint, resolve });
    });
  };

  const answerConsent = (allowed: boolean) => {
    consent?.resolve(allowed);
    setConsent(null);
    if (allowed) {
      setAiSettings((settings) => settings && { ...settings, consented: true });
    }
  };

  const generation = useAiGeneration(
    project.revision,
    project.directory,
    askConsent,
  );

  const closeGenerate = () => {
    if (generation.running) {
      generation.stop();
    }
    setGenerateOpen(false);
  };

  const toggleGenerate = () => {
    if (generateOpen) {
      closeGenerate();
    } else {
      setGenerateOpen(true);
    }
  };

  const toggleGenerateRef = useRef(toggleGenerate);
  useLayoutEffect(() => {
    toggleGenerateRef.current = toggleGenerate;
  });

  useEffect(() => {
    if (aiGenerateTicket === generateTicketRef.current) {
      return;
    }
    generateTicketRef.current = aiGenerateTicket;
    toggleGenerateRef.current();
  }, [aiGenerateTicket]);

  /** Cancels the running AI request, telling `announce` when that fails. */
  const cancelAi = (announce: (text: string) => void) => {
    cancelAiRequest().catch((error: unknown) =>
      announce(`Couldn't cancel the AI request: ${describeIpcError(error)}`),
    );
  };

  const runReview = () => {
    const ticket = ++reviewRequestRef.current;
    const { revision } = project;
    setReview(REVIEW_RUNNING);
    setReviewAnnouncement("Design review started.");
    requestWithConsent(reviewDesign, askConsent).then(
      (result) => {
        if (ticket !== reviewRequestRef.current) {
          return;
        }
        if (result === null) {
          setReview(REVIEW_IDLE);
          setReviewAnnouncement("Design review not sent.");
          return;
        }
        setReview({ status: "done", review: result, revision });
        setReviewAnnouncement(reviewSummary(result));
      },
      (error: unknown) => {
        if (ticket !== reviewRequestRef.current) {
          return;
        }
        const report = toErrorReport(error);
        if (report.kind === "aiCancelled") {
          setReview(REVIEW_CANCELLED);
          setReviewAnnouncement("Design review cancelled.");
        } else {
          setReview({ status: "failed", error: report });
          setReviewAnnouncement(`Design review failed: ${report.message}`);
        }
      },
    );
  };

  const closeReview = () => {
    if (reviewRunning) {
      cancelAi(setReviewAnnouncement);
    }
    setReviewOpen(false);
  };

  const toggleReview = () => {
    if (reviewOpen) {
      closeReview();
    } else {
      setReviewOpen(true);
    }
  };

  const toggleReviewRef = useRef(toggleReview);
  useLayoutEffect(() => {
    toggleReviewRef.current = toggleReview;
  });

  useEffect(() => {
    if (aiReviewTicket === aiTicketRef.current) {
      return;
    }
    aiTicketRef.current = aiReviewTicket;
    toggleReviewRef.current();
  }, [aiReviewTicket]);

  /** Changes the explanation that is showing. */
  const updateExplain = (change: Partial<ExplainState>) => {
    setExplain((current) => current && { ...current, ...change });
  };

  const startExplain = (topic: AiTopic, label: string) => {
    const ticket = ++explainRequestRef.current;
    setExplain({
      topic,
      label: explainLabel(label),
      status: "streaming",
      text: "",
      error: null,
    });
    setExplainAnnouncement("Explanation started.");
    const request = () => explainFinding(topic);
    requestWithConsent(request, askConsent).then(
      (result) => {
        if (ticket !== explainRequestRef.current) {
          return;
        }
        if (result === null) {
          updateExplain({ status: "cancelled" });
          setExplainAnnouncement("Explanation not sent.");
          return;
        }
        updateExplain({ status: "done", text: result.text });
        setExplainAnnouncement("Explanation complete.");
      },
      (error: unknown) => {
        if (ticket !== explainRequestRef.current) {
          return;
        }
        const report = toErrorReport(error);
        if (report.kind === "aiCancelled") {
          updateExplain({ status: "cancelled" });
          setExplainAnnouncement("Explanation stopped.");
        } else {
          updateExplain({ status: "failed", error: report });
          setExplainAnnouncement(`Explanation failed: ${report.message}`);
        }
      },
    );
  };

  const explainErc = (violation: ErcViolation) => {
    startExplain({ type: "erc", id: violation.id }, violation.message);
  };

  const explainDrc = (violation: DrcViolation) => {
    startExplain({ type: "drc", id: violation.id }, violation.message);
  };

  const explainSimulation = () => {
    if (run.state === "failed") {
      startExplain(simulationTopic(run.error), "Simulation failure");
    }
  };

  const copyExplanation = () => {
    const text = explain?.text ?? "";
    navigator.clipboard.writeText(text).then(
      () => setExplainAnnouncement("Explanation copied."),
      (error: unknown) =>
        setExplainAnnouncement(`Couldn't copy: ${describeIpcError(error)}`),
    );
  };

  const closeExplain = () => {
    if (explaining) {
      cancelAi(setExplainAnnouncement);
    }
    explainRequestRef.current += 1;
    setExplain(null);
  };

  /** Shows a part or net a review finding cites, on its canvas. */
  const jumpToCitation = (location: AiLocation) => {
    onViewChange(location.view);
    if (location.view === "board") {
      setBoardFocus(location.position);
    } else {
      setFocusRequest(location.position);
    }
  };

  const aiPanels = (
    <>
      {generateOpen && (
        <AiGeneratePanel
          settings={aiSettings}
          generation={generation.state}
          log={generation.log}
          prompt={generation.prompt}
          onPromptChange={generation.setPrompt}
          stale={generation.stale}
          merging={generation.merging}
          announcement={generation.announcement}
          onGenerate={generation.generate}
          onStop={generation.stop}
          onMerge={generation.merge}
          onDiscard={generation.discard}
          onCopyLog={generation.copyLog}
          onOpenSettings={onOpenAiSettings}
          onDownloadLibrary={onDownloadLibrary}
          onClose={closeGenerate}
        />
      )}
      {reviewOpen && (
        <AiReviewPanel
          settings={aiSettings}
          review={review}
          stale={reviewStale}
          announcement={reviewAnnouncement}
          onRun={runReview}
          onCancel={() => cancelAi(setReviewAnnouncement)}
          onOpenSettings={onOpenAiSettings}
          onJump={jumpToCitation}
          onClose={closeReview}
        />
      )}
      {explain && (
        <AiExplainPanel
          explain={explain}
          announcement={explainAnnouncement}
          onStop={() => cancelAi(setExplainAnnouncement)}
          onCopy={copyExplanation}
          onRetry={() => startExplain(explain.topic, explain.label)}
          onOpenSettings={onOpenAiSettings}
          onClose={closeExplain}
        />
      )}
    </>
  );

  const jumpToSymbol = (reference: string) => {
    const instance = project.instances.find(
      (item) => item.reference?.text === reference,
    );
    if (instance) {
      setFocusRequest([instance.xNm, instance.yNm]);
    }
  };

  const runCheck = () => {
    const { revision, directory } = project;
    setErcRunning(true);
    setErcError(null);
    void runErc()
      .then(
        (violations) => {
          setErcResults({ violations, revision, directory });
          setSelectedViolation(null);
          setErcAnnouncement(checkSummary("ERC", violations));
        },
        (error: unknown) => setErcError(describeIpcError(error)),
      )
      .finally(() => setErcRunning(false));
  };

  const runCheckRef = useRef(runCheck);
  useLayoutEffect(() => {
    runCheckRef.current = runCheck;
  });

  useEffect(() => {
    if (ercSettingsVersion === ercSettingsRef.current) {
      return;
    }
    ercSettingsRef.current = ercSettingsVersion;
    if (ercOpen) {
      runCheckRef.current();
    }
  }, [ercSettingsVersion, ercOpen]);

  const jumpTo = (violation: ErcViolation) => {
    setSelectedViolation(violation.id);
    setFocusRequest(violation.position);
  };

  useEffect(() => {
    if (controlsDisabled) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        (event.ctrlKey || event.metaKey) &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === "l"
      ) {
        event.preventDefault();
        if (!board) {
          setLibraryOpen((open) => !open);
        }
      } else if (event.key === "Escape" && simActionsRef.current.simRunning) {
        simActionsRef.current.cancelRun();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [controlsDisabled, board]);

  return (
    <div className="editor">
      <h1 className="visually-hidden">{project.name}</h1>
      <Toolbar
        view={view}
        onViewChange={onViewChange}
        onUpdateBoard={onUpdateBoard}
        onEditOutline={onEditOutline}
        onEditStackup={onEditStackup}
        onEditDesignRules={onEditDesignRules}
        routeMode={routeMode}
        onToggleRouteMode={() => changeRouteMode(!routeMode)}
        zoneMode={zoneMode}
        onToggleZoneMode={() => changeZoneMode(!zoneMode)}
        onFillZones={onFillZones}
        drcOpen={drcOpen}
        onToggleDrc={() => setDrcOpen((open) => !open)}
        ratsnestVisible={ratsnestVisible}
        onToggleRatsnest={() => setRatsnestVisible((shown) => !shown)}
        layersOpen={layersOpen}
        onToggleLayers={() => setLayersOpen((open) => !open)}
        history={project.history}
        zoomLabel={zoomLabel}
        disabled={controlsDisabled}
        onUndo={onUndo}
        onRedo={onRedo}
        onOpenProperties={onOpenProperties}
        ercOpen={ercOpen}
        onToggleErc={toggleErc}
        libraryOpen={libraryOpen}
        onToggleLibrary={() => setLibraryOpen((open) => !open)}
        wireMode={wireMode}
        onToggleWireMode={() => setWireMode((active) => !active)}
        noConnectMode={noConnectMode}
        probeMode={probeMode}
        onStartTool={setToolRequest}
        simulationRunning={simRunning}
        onRunSimulation={runSimulation}
        onCancelSimulation={cancelRun}
        onOpenSimulationSettings={onOpenSimulationSettings}
        annotationsVisible={annotationsVisible}
        onToggleAnnotations={() => setAnnotationsVisible((shown) => !shown)}
      />
      {board ? (
        <main className="editor__workspace">
          <div className="editor__center">
            <BoardCanvas
              label={`Board of ${project.name}`}
              viewport={boardViewport}
              footprints={project.footprints}
              outline={project.boardOutline}
              ratsnest={project.ratsnest}
              ratsnestVisible={ratsnestVisible}
              tracks={project.tracks}
              vias={project.vias}
              zones={project.zones}
              designRules={project.designRules}
              layers={layers}
              visibleLayers={visibleLayers}
              activeLayer={shownLayer}
              onActiveLayerChange={setActiveLayer}
              routeMode={routeMode}
              onRouteModeChange={changeRouteMode}
              zoneMode={zoneMode}
              onZoneModeChange={changeZoneMode}
              onZoneOutline={onAddZone}
              onEditZone={onEditZone}
              markers={drcMarkers}
              markersStale={drcStale}
              selectedMarkerId={drcOpen ? selectedDrcId : null}
              onSelectMarker={setSelectedDrcId}
              focusRequest={boardFocus}
              onFocusRequestConsumed={() => setBoardFocus(null)}
              notice={boardNotice}
              onNoticeConsumed={onBoardNoticeConsumed}
              onHintChange={setHint}
              onViewportChange={onBoardViewportChange}
              onResize={onCanvasResize}
              onCursorMove={setCursor}
            />
            {drcOpen && (
              <RulesPanel
                title="Design Rules Checker"
                check="DRC"
                intro="Run DRC to check the board for clearance, short, edge, keepout, size, and connection violations."
                violations={drcShown?.violations ?? null}
                detail={drcDetail}
                stale={drcStale}
                running={drcRunning}
                error={drcError}
                selectedId={selectedDrcId}
                announcement={drcAnnouncement}
                onRun={runDrcCheck}
                onSelect={(violation) => setSelectedDrcId(violation.id)}
                onJump={jumpToDrc}
                onExplain={explainDrc}
                onClose={() => setDrcOpen(false)}
              />
            )}
            {aiPanels}
          </div>
          {layersOpen && (
            <LayersPanel
              layers={layers}
              hidden={hiddenLayers}
              activeLayer={shownLayer}
              onToggleVisible={toggleLayer}
              onSetActive={setActiveLayer}
            />
          )}
        </main>
      ) : (
        <main className="editor__workspace">
          {libraryOpen && (
            <LibraryPanel
              library={library}
              onDownload={onDownloadLibrary}
              onPlaceSymbol={(hit) => setPlacementRequest({ hit, at: null })}
              onSymbolDragStart={setSymbolDrag}
              onSymbolDragEnd={() => setSymbolDrag(null)}
            />
          )}
          <div className="editor__center">
            <SchematicCanvas
              label={`Schematic sheet of ${project.name}`}
              viewport={viewport}
              gridSizeNm={project.gridSizeNm}
              sheet={project.sheet}
              definitions={project.definitions}
              instances={project.instances}
              wires={project.wires}
              junctions={project.junctions}
              labels={project.labels}
              noConnects={project.noConnects}
              wireMode={wireMode}
              onWireModeChange={setWireMode}
              onNoConnectModeChange={setNoConnectMode}
              onProbeModeChange={setProbeMode}
              onProbe={probe}
              annotateTicket={annotateTicket}
              library={library}
              onDownloadLibrary={onDownloadLibrary}
              onOpenLibrary={() => setLibraryOpen(true)}
              toolRequest={toolRequest}
              onToolRequestConsumed={() => setToolRequest(null)}
              placementRequest={placementRequest}
              onPlacementRequestConsumed={() => setPlacementRequest(null)}
              symbolDrag={symbolDrag}
              onSymbolDrop={(hit, at) => {
                setSymbolDrag(null);
                setPlacementRequest({ hit, at });
              }}
              ercMarkers={ercMarkers}
              ercStale={ercStale}
              selectedMarkerId={ercOpen ? selectedViolation : null}
              onSelectMarker={setSelectedViolation}
              opAnnotations={shownAnnotations}
              focusRequest={focusRequest}
              onFocusRequestConsumed={() => setFocusRequest(null)}
              onHintChange={setHint}
              onViewportChange={onViewportChange}
              onResize={onCanvasResize}
              onCursorMove={setCursor}
            />
            {ercOpen && (
              <RulesPanel
                title="Electrical Rules Checker"
                check="ERC"
                intro="Run ERC to check for electrical rules violations."
                violations={results?.violations ?? null}
                detail={ercDetail}
                stale={ercStale}
                running={ercRunning}
                error={ercError}
                selectedId={selectedViolation}
                announcement={ercAnnouncement}
                onRun={runCheck}
                onOpenSeverities={onOpenErcSeverities}
                onSelect={(violation) => setSelectedViolation(violation.id)}
                onJump={jumpTo}
                onExplain={explainErc}
                onClose={() => setErcOpen(false)}
              />
            )}
            {simOpen && (
              <SimPanel
                run={run}
                stale={simStale}
                announcement={simAnnouncement}
                traces={traces}
                onRemoveTrace={(vector) =>
                  setTraces((shown) =>
                    shown.filter((trace) => trace.vector !== vector),
                  )
                }
                onRun={runSimulation}
                onCancel={cancelRun}
                onOpenSettings={onOpenSimulationSettings}
                onJumpToSymbol={jumpToSymbol}
                onExplain={explainSimulation}
                onClose={() => setSimOpen(false)}
              />
            )}
            {aiPanels}
          </div>
        </main>
      )}
      <StatusBar
        cursor={cursor}
        gridSizeNm={board ? BOARD_GRID_NM : project.gridSizeNm}
        zoomLabel={zoomLabel}
        hint={hint}
        layer={board ? shownLayer : null}
        activity={activity}
      />
      {consent && (
        <AiConsentDialog
          endpoint={consent.endpoint}
          onAllowed={() => answerConsent(true)}
          onCancel={() => answerConsent(false)}
        />
      )}
    </div>
  );
}
