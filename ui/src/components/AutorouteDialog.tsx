/**
 * The Autoroute dialog: why the board can't be routed yet, the limits of the
 * next run, the run in progress with its phase and log, and how it ended,
 * with Keep, Discard, and the design rule violations left on the board.
 */
import {
  type FormEvent,
  type ReactNode,
  useEffect,
  useId,
  useRef,
} from "react";
import {
  AUTOROUTE_UNDO_LABEL,
  type SettingsTexts,
  formatElapsed,
  phaseLabel,
  preflightMessage,
  readSettings,
  resultSummary,
} from "../autoroute";
import type { AutoroutePhase } from "../bindings/AutoroutePhase";
import type { AutorouteResult } from "../bindings/AutorouteResult";
import type { DrcViolation } from "../bindings/DrcViolation";
import type { ProjectSnapshot } from "../bindings/ProjectSnapshot";
import type { ErrorReport } from "../ipc";
import type { Autoroute } from "../useAutoroute";
import { Modal } from "./Modal";
import { CheckIcon, ErrorIcon, WarningIcon } from "./icons";

const TITLE = "Autoroute";
const SAVED_HINT = "Limits apply to the next run only and aren't saved.";
const TIMED_OUT =
  "The time limit ran out, so some connections may be unrouted.";
const CANCELLED = "Autorouting cancelled. The board was not changed.";
const STALE =
  "The board changed while it was being autorouted, so the result was discarded.";
const NO_VIOLATIONS = "No design rule violations.";
const DISCARD_GONE =
  "The board changed after this run. Use Edit > Undo to remove its routes.";

interface SettingsField {
  key: keyof SettingsTexts;
  label: string;
}

const FIELDS: readonly SettingsField[] = [
  { key: "maxPasses", label: "Maximum passes" },
  { key: "maxThreads", label: "Threads" },
  { key: "timeoutMinutes", label: "Time limit (minutes)" },
];

const GROUPS = [
  { severity: "error", title: "Errors" },
  { severity: "warning", title: "Warnings" },
] as const;

interface AutorouteDialogProps {
  autoroute: Autoroute;
  project: ProjectSnapshot;
  /** Undoes the run's routes; the dialog closes afterwards. */
  onDiscard: () => void;
  /** Shows the board with the Design Rules Checker panel open. */
  onShowViolations: () => void;
  onClose: () => void;
}

/** An error message with its detail, such as the router's log. */
function ErrorMessage({ error }: { error: ErrorReport }) {
  return (
    <div role="alert">
      <p className="form__error">{error.message}</p>
      {error.detail && <pre className="autoroute__log">{error.detail}</pre>}
    </div>
  );
}

/** The violations a finished run left, grouped by severity. */
function ViolationList({ violations }: { violations: DrcViolation[] }) {
  const idPrefix = useId();
  if (violations.length === 0) {
    return (
      <p className="modal__message">
        <CheckIcon /> {NO_VIOLATIONS}
      </p>
    );
  }
  return (
    <div className="autoroute__violations" aria-label="Design rule violations">
      {GROUPS.map(({ severity, title }) => {
        const members = violations.filter((item) => item.severity === severity);
        if (members.length === 0) {
          return null;
        }
        const headerId = `${idPrefix}-${severity}`;
        return (
          <div key={severity} role="group" aria-labelledby={headerId}>
            <div id={headerId} className="erc-panel__group">
              {title} ({members.length})
            </div>
            {members.map((violation) => (
              <div key={violation.id} className="erc-row erc-row--static">
                <span className={`erc-row__icon erc-row__icon--${severity}`}>
                  {severity === "error" ? <ErrorIcon /> : <WarningIcon />}
                </span>
                <span className="erc-row__text">
                  <span className="erc-row__message">{violation.message}</span>
                  {violation.layer && (
                    <span className="erc-row__detail">{violation.layer}</span>
                  )}
                </span>
              </div>
            ))}
          </div>
        );
      })}
    </div>
  );
}

/** The router's log while it runs, kept scrolled to the newest line. */
function RouterLog({ lines }: { lines: string[] }) {
  const logRef = useRef<HTMLPreElement>(null);
  useEffect(() => {
    const log = logRef.current;
    if (log) {
      log.scrollTop = log.scrollHeight;
    }
  }, [lines]);
  return (
    <pre
      ref={logRef}
      className="autoroute__log"
      aria-label="Router log"
      tabIndex={0}
    >
      {lines.join("\n")}
    </pre>
  );
}

/** Close and Run Again, for a run that ended without routes to review. */
function EndedActions({
  onRunAgain,
  onClose,
}: {
  onRunAgain: () => void;
  onClose: () => void;
}) {
  return (
    <div className="modal__actions">
      <button type="button" className="button" onClick={onRunAgain}>
        Run Again
      </button>
      <button
        type="button"
        className="button button--primary"
        data-autofocus
        onClick={onClose}
      >
        Close
      </button>
    </div>
  );
}

/** The run in progress: its phase, elapsed time, log, and Cancel. */
function RunningScreen({
  autoroute,
  phase,
  onClose,
}: {
  autoroute: Autoroute;
  phase: AutoroutePhase;
  onClose: () => void;
}) {
  const elapsed = formatElapsed(autoroute.elapsedSeconds);
  return (
    <>
      <p className="autoroute__phase">
        {phaseLabel(phase)} · {elapsed}
      </p>
      <progress
        className="autoroute__progress"
        aria-label="Autorouting progress"
      />
      <RouterLog lines={autoroute.log} />
      <div className="modal__actions">
        <button type="button" className="button" onClick={onClose}>
          Close
        </button>
        <button
          type="button"
          className="button"
          data-autofocus
          onClick={autoroute.cancel}
        >
          Cancel Autorouting
        </button>
      </div>
    </>
  );
}

/** A run that was cancelled or went stale: nothing was added to the board. */
function NotAppliedScreen({
  stale,
  autoroute,
  onClose,
}: {
  stale: boolean;
  autoroute: Autoroute;
  onClose: () => void;
}) {
  const className = stale
    ? "field__hint field__hint--warning"
    : "modal__message";
  return (
    <>
      <p className={className} role="status">
        {stale ? STALE : CANCELLED}
      </p>
      {autoroute.log.length > 0 && <RouterLog lines={autoroute.log} />}
      <EndedActions onRunAgain={autoroute.reset} onClose={onClose} />
    </>
  );
}

/** The actions of the screen before a run, for a board that can't be routed. */
function BlockedActions({ onClose }: { onClose: () => void }) {
  return (
    <div className="modal__actions">
      <button
        type="button"
        className="button button--primary"
        data-autofocus
        onClick={onClose}
      >
        Close
      </button>
    </div>
  );
}

/** The limits of the next run, with Start. */
function SettingsForm({
  autoroute,
  onClose,
}: {
  autoroute: Autoroute;
  onClose: () => void;
}) {
  const idPrefix = useId();
  const { texts, setTexts, cpus } = autoroute;
  const { settings, messages } = readSettings(texts, cpus);

  /** Starts a run with the typed limits once they all read. */
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (settings !== null) {
      autoroute.start(settings);
    }
  };

  return (
    <form className="form" onSubmit={submit} noValidate>
      <fieldset className="form__section">
        <legend className="form__legend">Run limits</legend>
        {FIELDS.map(({ key, label }, index) => {
          const id = `${idPrefix}-${key}`;
          const message = messages[key];
          const hintId = key === "maxThreads" ? `${id}-hint` : null;
          const errorId = message ? `${id}-error` : null;
          const describedBy = [errorId, hintId].filter(Boolean).join(" ");
          return (
            <div key={key} className="field field--inline field--wide-label">
              <label className="field__label" htmlFor={id}>
                {label}
              </label>
              <div className="field">
                <input
                  id={id}
                  className="input"
                  value={texts[key]}
                  inputMode="numeric"
                  spellCheck={false}
                  autoComplete="off"
                  data-autofocus={index === 0 ? true : undefined}
                  aria-invalid={message ? true : undefined}
                  aria-describedby={describedBy || undefined}
                  onChange={(event) =>
                    setTexts({ ...texts, [key]: event.target.value })
                  }
                />
                {message && (
                  <span id={`${id}-error`} className="form__error">
                    {message}
                  </span>
                )}
                {hintId && (
                  <span id={hintId} className="field__hint">
                    This computer has {cpus} CPUs.
                  </span>
                )}
              </div>
            </div>
          );
        })}
        <p className="field__hint">{SAVED_HINT}</p>
      </fieldset>
      <div className="modal__actions">
        <button type="button" className="button" onClick={onClose}>
          Close
        </button>
        <button
          type="submit"
          className="button button--primary"
          disabled={settings === null}
        >
          Start
        </button>
      </div>
    </form>
  );
}

/** A finished run: what it added, what's left, and Keep or Discard. */
function DoneScreen({
  result,
  canDiscard,
  onKeep,
  onDiscard,
  onRunAgain,
  onShowViolations,
}: {
  result: AutorouteResult;
  canDiscard: boolean;
  onKeep: () => void;
  onDiscard: () => void;
  onRunAgain: () => void;
  onShowViolations: () => void;
}) {
  return (
    <>
      <p className="modal__message" role="status">
        {resultSummary(result)}
      </p>
      {result.timedOut && (
        <p className="field__hint field__hint--warning">{TIMED_OUT}</p>
      )}
      <ViolationList violations={result.violations} />
      {!canDiscard && <p className="field__hint">{DISCARD_GONE}</p>}
      <div className="modal__actions">
        {result.violations.length > 0 && (
          <button
            type="button"
            className="button modal__action--start"
            onClick={onShowViolations}
          >
            Show in DRC Panel
          </button>
        )}
        <button type="button" className="button" onClick={onRunAgain}>
          Run Again
        </button>
        <button
          type="button"
          className="button"
          disabled={!canDiscard}
          onClick={onDiscard}
        >
          Discard
        </button>
        <button
          type="button"
          className="button button--primary"
          data-autofocus
          onClick={onKeep}
        >
          Keep
        </button>
      </div>
    </>
  );
}

/**
 * The Autoroute dialog for `project`'s board. Closing it while a run is going
 * only hides it; the run keeps going and the status bar shows it.
 */
export function AutorouteDialog({
  autoroute,
  project,
  onDiscard,
  onShowViolations,
  onClose,
}: AutorouteDialogProps) {
  const { run } = autoroute;
  const bodyRef = useRef<HTMLDivElement>(null);
  const firstScreen = useRef(true);

  useEffect(() => {
    // Modal focuses the first screen; later screens move focus themselves.
    if (firstScreen.current) {
      firstScreen.current = false;
      return;
    }
    bodyRef.current?.querySelector<HTMLElement>("[data-autofocus]")?.focus();
  }, [run.status]);

  const blocked = run.status === "idle" ? preflightMessage(project) : null;
  const canDiscard = project.history.undoLabel === AUTOROUTE_UNDO_LABEL;

  let body: ReactNode = null;
  if (blocked !== null) {
    body = (
      <>
        <p className="modal__message">{blocked}</p>
        <BlockedActions onClose={onClose} />
      </>
    );
  } else {
    switch (run.status) {
      case "idle":
        body = <SettingsForm autoroute={autoroute} onClose={onClose} />;
        break;
      case "running":
        body = (
          <RunningScreen
            autoroute={autoroute}
            phase={run.phase}
            onClose={onClose}
          />
        );
        break;
      case "done":
        body = (
          <DoneScreen
            result={run.result}
            canDiscard={canDiscard}
            onKeep={onClose}
            onDiscard={onDiscard}
            onRunAgain={autoroute.reset}
            onShowViolations={onShowViolations}
          />
        );
        break;
      case "cancelled":
      case "stale":
        body = (
          <NotAppliedScreen
            stale={run.status === "stale"}
            autoroute={autoroute}
            onClose={onClose}
          />
        );
        break;
      case "failed":
        body = (
          <>
            <ErrorMessage error={run.error} />
            <EndedActions onRunAgain={autoroute.reset} onClose={onClose} />
          </>
        );
        break;
    }
  }

  return (
    <Modal title={TITLE} onDismiss={onClose}>
      <div ref={bodyRef}>{body}</div>
      <div className="visually-hidden" aria-live="polite">
        {autoroute.announcement}
      </div>
    </Modal>
  );
}
