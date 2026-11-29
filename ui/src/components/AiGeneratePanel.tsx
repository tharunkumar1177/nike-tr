/**
 * The Generate Circuit panel docked below the canvas: takes a description of
 * a circuit, follows each attempt as the model writes it and Tron compiles,
 * checks, and simulates it, and offers the circuit that passed, drawn as it
 * would be merged, with its assertion results.
 */
import {
  type KeyboardEvent,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import {
  type GenerationLog,
  type GenerationState,
  aiErrorAction,
  candidateBounds,
  generationHeadline,
  measuredText,
  phaseLabel,
  previewSummary,
} from "../ai";
import type { AiAssertion } from "../bindings/AiAssertion";
import type { AiAttempt } from "../bindings/AiAttempt";
import type { AiCandidate } from "../bindings/AiCandidate";
import type { AiSettings } from "../bindings/AiSettings";
import { type SceneState, drawSchematicScene } from "../schematicDraw";
import { type Size, fitToBounds } from "../viewport";
import { CheckIcon, ErrorIcon, RemoveIcon, WarningIcon } from "./icons";

const TITLE = "Generate Circuit";
const INTRO =
  "Describe a circuit. The model writes it, Tron compiles it, checks it with ERC, and runs its simulation assertions. Only a circuit that passes is offered to merge.";
const UNCONFIGURED =
  "Set an AI endpoint and model in AI Settings to generate circuits.";
const MERGE_NOTE =
  "Merges to the right of the existing schematic as one undo step.";
const MERGED = "Merged into the schematic. Edit > Undo removes it.";
const STOPPED = "Generation stopped.";
const STALE_TITLE =
  "The schematic changed since this circuit was generated. Generate again to merge it.";
const SUBMIT_HINT = "Ctrl+Enter generates.";
const EXAMPLES: readonly string[] = [
  "5 V to 2.5 V divider from two 10 k resistors; check V(OUT) ~ 2.5 tol 0.05",
  "RC low-pass filter, 1 kΩ and 100 nF, 1 kHz sine input; check the output amplitude",
];
/** Space around the circuit in its preview, in CSS pixels. */
const PREVIEW_MARGIN_PX = 16;
/** The grid the preview scene reports; it draws no placement ghost to snap. */
const PREVIEW_GRID_NM = 1_270_000;

/** The scene of a candidate on its own, with nothing selected or in progress. */
function previewScene(candidate: AiCandidate): SceneState {
  return {
    definitions: candidate.definitions,
    instances: candidate.instances,
    wires: candidate.wires,
    junctions: candidate.junctions,
    labels: candidate.labels,
    noConnects: candidate.noConnects,
    selectedUuid: null,
    drag: null,
    ghost: null,
    wirePreview: null,
    snap: null,
    labelGhost: null,
    noConnectGhost: null,
    markers: [],
    selectedMarkerId: null,
    markersStale: false,
    annotations: [],
    probeHover: null,
    gridSizeNm: PREVIEW_GRID_NM,
  };
}

/** Draws `candidate` fit to a canvas of `size` CSS pixels. */
function drawCandidate(
  canvas: HTMLCanvasElement,
  size: Size,
  candidate: AiCandidate,
) {
  const context = canvas.getContext("2d");
  if (!context) {
    return;
  }
  const ratio = window.devicePixelRatio || 1;
  canvas.width = Math.round(size.width * ratio);
  canvas.height = Math.round(size.height * ratio);
  context.setTransform(ratio, 0, 0, ratio, 0, 0);
  context.clearRect(0, 0, size.width, size.height);
  const bounds = candidateBounds(candidate);
  if (!bounds) {
    return;
  }
  const viewport = fitToBounds(size, bounds, PREVIEW_MARGIN_PX);
  drawSchematicScene(context, viewport, previewScene(candidate));
}

/** A read-only drawing of the generated circuit, fit to its box. */
function CandidatePreview({ candidate }: { candidate: AiCandidate }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [size, setSize] = useState<Size>({ width: 0, height: 0 });

  useEffect(() => {
    const container = containerRef.current;
    if (!container || typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(([entry]) => {
      if (entry) {
        setSize({
          width: entry.contentRect.width,
          height: entry.contentRect.height,
        });
      }
    });
    observer.observe(container);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (canvas && size.width > 0 && size.height > 0) {
      drawCandidate(canvas, size, candidate);
    }
  }, [candidate, size]);

  return (
    <div ref={containerRef} className="ai-generate__preview">
      <canvas
        ref={canvasRef}
        className="canvas__surface"
        role="img"
        aria-label={previewSummary(candidate)}
      />
    </div>
  );
}

interface AttemptRowProps {
  attempt: AiAttempt;
  maxAttempts: number;
  onCopy: (log: string) => void;
}

/** One finished attempt, with its log behind a toggle. */
function AttemptRow({ attempt, maxAttempts, onCopy }: AttemptRowProps) {
  const logId = useId();
  const [open, setOpen] = useState(false);
  const passed = attempt.phase === "passed";
  const outcome = passed ? "Passed" : `Failed: ${phaseLabel(attempt.phase)}`;
  const tone = passed ? "suggestion" : "error";
  return (
    <li className="erc-row ai-finding">
      <span className={`erc-row__icon erc-row__icon--${tone}`}>
        {passed ? <CheckIcon /> : <ErrorIcon />}
      </span>
      <span className="erc-row__text">
        <span className="erc-row__message">
          {`Attempt ${attempt.number} of ${maxAttempts}`}
        </span>
        <span className="ai-generate__phase">{outcome}</span>
        <span className="ai-citations">
          <button
            type="button"
            className="ai-chip"
            aria-expanded={open}
            aria-controls={logId}
            onClick={() => setOpen((shown) => !shown)}
          >
            {open ? "Hide Log" : "Show Log"}
          </button>
          <button
            type="button"
            className="ai-chip"
            onClick={() => onCopy(attempt.log)}
          >
            Copy Log
          </button>
        </span>
        {open && (
          <pre id={logId} className="ai-generate__log">
            {attempt.log}
          </pre>
        )}
      </span>
    </li>
  );
}

interface AttemptListProps {
  attempts: AiAttempt[];
  maxAttempts: number;
  onCopy: (log: string) => void;
}

/** Every finished attempt, under a heading. */
function AttemptList({ attempts, maxAttempts, onCopy }: AttemptListProps) {
  if (attempts.length === 0) {
    return null;
  }
  return (
    <section aria-label="Attempts">
      <h3 className="erc-panel__group">Attempts</h3>
      <ul className="ai-review__findings">
        {attempts.map((attempt) => (
          <AttemptRow
            key={attempt.number}
            attempt={attempt}
            maxAttempts={maxAttempts}
            onCopy={onCopy}
          />
        ))}
      </ul>
    </section>
  );
}

/** One assertion the circuit passed, and what was measured. */
function AssertionRow({ assertion }: { assertion: AiAssertion }) {
  const tone = assertion.passed ? "suggestion" : "error";
  return (
    <li className="erc-row ai-finding">
      <span className={`erc-row__icon erc-row__icon--${tone}`}>
        {assertion.passed ? <CheckIcon /> : <ErrorIcon />}
      </span>
      <span className="erc-row__text">
        <span className="erc-row__message ai-endpoint">{assertion.text}</span>
        <span className="erc-row__detail">
          {measuredText(assertion.measured, assertion.unit)}
        </span>
      </span>
    </li>
  );
}

interface PromptFormProps {
  prompt: string;
  submitLabel: string;
  settings: AiSettings | null;
  onPromptChange: (prompt: string) => void;
  onGenerate: () => void;
}

/** The circuit description, example prompts, and the Generate button. */
function PromptForm({
  prompt,
  submitLabel,
  settings,
  onPromptChange,
  onGenerate,
}: PromptFormProps) {
  const promptId = useId();
  const hintId = useId();
  const textRef = useRef<HTMLTextAreaElement>(null);
  const empty = prompt.trim().length === 0;

  useEffect(() => {
    textRef.current?.focus();
  }, []);

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      if (!empty) {
        onGenerate();
      }
    }
  };

  return (
    <form
      className="ai-generate__form"
      onSubmit={(event) => {
        event.preventDefault();
        if (!empty) {
          onGenerate();
        }
      }}
    >
      <p className="erc-panel__note">{INTRO}</p>
      {settings && (
        <p className="erc-panel__note ai-endpoint">
          {`Sends to ${settings.endpoint}`}
        </p>
      )}
      {settings && (
        <p className="erc-panel__note">
          {`Up to ${settings.generationRetries} attempts; each failure's log goes back to the model.`}
        </p>
      )}
      <label className="field__label" htmlFor={promptId}>
        Circuit description
      </label>
      <textarea
        ref={textRef}
        id={promptId}
        className="input ai-generate__prompt"
        rows={3}
        value={prompt}
        aria-describedby={hintId}
        onChange={(event) => onPromptChange(event.target.value)}
        onKeyDown={onKeyDown}
      />
      <p id={hintId} className="field__hint">
        {SUBMIT_HINT}
      </p>
      <div className="ai-generate__examples">
        <span className="erc-panel__note">Try an example:</span>
        {EXAMPLES.map((example) => (
          <button
            key={example}
            type="button"
            className="ai-chip"
            onClick={() => onPromptChange(example)}
          >
            {example}
          </button>
        ))}
      </div>
      <div className="field__row">
        <button
          type="submit"
          className="button button--primary"
          disabled={empty}
        >
          {submitLabel}
        </button>
      </div>
    </form>
  );
}

interface AiGeneratePanelProps {
  /** `null` while the settings load. */
  settings: AiSettings | null;
  generation: GenerationState;
  /** The attempts reported so far, and the step the current one is at. */
  log: GenerationLog;
  prompt: string;
  onPromptChange: (prompt: string) => void;
  /** The document changed since the circuit was generated. */
  stale: boolean;
  /** A merge is waiting for the core. */
  merging: boolean;
  /** Read by screen readers as a generation moves on. */
  announcement: string;
  onGenerate: () => void;
  onStop: () => void;
  onMerge: () => void;
  onDiscard: () => void;
  onCopyLog: (log: string) => void;
  onOpenSettings: () => void;
  onDownloadLibrary: () => void;
  onClose: () => void;
}

/** The Generate Circuit panel. */
export function AiGeneratePanel({
  settings,
  generation,
  log,
  prompt,
  onPromptChange,
  stale,
  merging,
  announcement,
  onGenerate,
  onStop,
  onMerge,
  onDiscard,
  onCopyLog,
  onOpenSettings,
  onDownloadLibrary,
  onClose,
}: AiGeneratePanelProps) {
  const configured =
    settings === null || (settings.endpoint !== "" && settings.model !== "");
  const passed = generation.status === "passed" ? generation.candidate : null;
  const maxAttempts =
    passed?.maxAttempts ??
    log.current?.maxAttempts ??
    settings?.generationRetries ??
    log.attempts.length;

  const settingsButton = (
    <button type="button" className="button" onClick={onOpenSettings}>
      AI Settings
    </button>
  );
  const form = (submitLabel: string) => {
    if (!configured) {
      return (
        <div className="erc-panel__state">
          <p className="erc-panel__note">{UNCONFIGURED}</p>
          <button
            type="button"
            className="button button--primary"
            onClick={onOpenSettings}
          >
            Open AI Settings
          </button>
        </div>
      );
    }
    return (
      <PromptForm
        prompt={prompt}
        submitLabel={submitLabel}
        settings={settings}
        onPromptChange={onPromptChange}
        onGenerate={onGenerate}
      />
    );
  };
  const attempts = (
    <AttemptList
      attempts={passed ? passed.attempts : log.attempts}
      maxAttempts={maxAttempts}
      onCopy={onCopyLog}
    />
  );

  let content: ReactNode;
  switch (generation.status) {
    case "idle":
      content = form("Generate");
      break;
    case "merged":
      content = (
        <>
          <p
            className="sim-panel__notice sim-panel__notice--info"
            role="status"
          >
            {MERGED}
          </p>
          {form("Generate")}
        </>
      );
      break;
    case "stopped":
      content = (
        <>
          <p
            className="sim-panel__notice sim-panel__notice--info"
            role="status"
          >
            {STOPPED}
          </p>
          {attempts}
          {form("Generate")}
        </>
      );
      break;
    case "running": {
      const { current } = log;
      const status = current
        ? `Attempt ${current.attempt} of ${current.maxAttempts}: ${phaseLabel(current.phase)}. ${current.message}`
        : "Starting the generation...";
      content = (
        <>
          <p className="ai-generate__current" role="status">
            {status}
          </p>
          {attempts}
        </>
      );
      break;
    }
    case "failed": {
      const { error } = generation;
      const action = aiErrorAction(error);
      const retryLabel =
        error.kind === "aiCandidateStale" ? "Generate Again" : "Try Again";
      content = (
        <>
          <div className="sim-panel__notice ai-explain__error" role="alert">
            <span className="form__error">{error.message}</span>
            {error.detail && (
              <span className="erc-row__detail">{error.detail}</span>
            )}
            {action === "settings" && settingsButton}
            {error.kind === "libraryNotReady" && (
              <button
                type="button"
                className="button"
                onClick={onDownloadLibrary}
              >
                Download Library
              </button>
            )}
          </div>
          {attempts}
          {form(retryLabel)}
        </>
      );
      break;
    }
    case "passed":
      content = (
        <>
          <CandidatePreview candidate={generation.candidate} />
          <p className="erc-panel__note ai-generate__note">{MERGE_NOTE}</p>
          <section aria-label="Assertions">
            <h3 className="erc-panel__group">
              {`Assertions (${generation.candidate.assertions.length})`}
            </h3>
            <ul className="ai-review__findings">
              {generation.candidate.assertions.map((assertion, index) => (
                <AssertionRow
                  key={`${index}:${assertion.text}`}
                  assertion={assertion}
                />
              ))}
            </ul>
          </section>
          {attempts}
        </>
      );
      break;
  }

  const panelClass = passed ? "erc-panel ai-generate--preview" : "erc-panel";
  return (
    <section className={panelClass} aria-label={TITLE}>
      <header className="erc-panel__header">
        <h2 className="erc-panel__title">{TITLE}</h2>
        {passed && stale && (
          <span className="erc-panel__badge">Out of date</span>
        )}
        <div className="erc-panel__actions">
          {settingsButton}
          {generation.status === "running" && (
            <button type="button" className="button" onClick={onStop}>
              Stop
            </button>
          )}
          {passed && (
            <>
              <button type="button" className="button" onClick={onDiscard}>
                Discard
              </button>
              <button
                type="button"
                className="button button--primary"
                disabled={stale || merging}
                title={stale ? STALE_TITLE : undefined}
                onClick={onMerge}
              >
                Merge
              </button>
            </>
          )}
          <button
            type="button"
            className="icon-button"
            aria-label={`Close ${TITLE}`}
            onClick={onClose}
          >
            <RemoveIcon />
          </button>
        </div>
      </header>
      {passed && (
        <p className="sim-panel__notice sim-panel__notice--info ai-endpoint">
          {generationHeadline(passed)}
        </p>
      )}
      {passed && stale && (
        <p className="sim-panel__notice sim-panel__notice--warning">
          <WarningIcon />
          {STALE_TITLE}
        </p>
      )}
      <div className="erc-panel__content">{content}</div>
      <div className="visually-hidden" aria-live="polite">
        {announcement}
      </div>
    </section>
  );
}
