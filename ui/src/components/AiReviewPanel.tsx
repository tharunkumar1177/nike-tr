/**
 * The AI design review panel docked below the canvas: runs the review, lists
 * its findings grouped by severity, and jumps to the parts and nets a finding
 * cites.
 */
import type { ReactNode } from "react";
import {
  REVIEW_GROUPS,
  type ReviewState,
  aiErrorAction,
  reviewHeadline,
} from "../ai";
import type { AiCitation } from "../bindings/AiCitation";
import type { AiFinding } from "../bindings/AiFinding";
import type { AiFindingSeverity } from "../bindings/AiFindingSeverity";
import type { AiLocation } from "../bindings/AiLocation";
import type { AiSettings } from "../bindings/AiSettings";
import {
  ErrorIcon,
  InfoIcon,
  LibraryIcon,
  RatsnestIcon,
  RemoveIcon,
  WarningIcon,
} from "./icons";

const TITLE = "AI Design Review";
const INTRO =
  "Get a second look at this design. The review reads the parts, the nets, and the ERC and DRC results.";
const UNCONFIGURED =
  "Set an AI endpoint and model in AI Settings to review this design.";
const TRUNCATED =
  "The design was too large to send whole; some parts and nets were left out.";
const NOT_FOUND = "Not found in the current design";

/** Jumps to a cited item on its canvas. */
type Jump = (location: AiLocation) => void;

/** The icon of a finding's severity. */
function SeverityIcon({ severity }: { severity: AiFindingSeverity }) {
  switch (severity) {
    case "error":
      return <ErrorIcon />;
    case "warning":
      return <WarningIcon />;
    case "suggestion":
      return <InfoIcon />;
  }
}

interface CitationChipProps {
  citation: AiCitation;
  onJump: Jump;
}

/** A part or net a finding cites; disabled when the design has no such item. */
function CitationChip({ citation, onJump }: CitationChipProps) {
  const { location } = citation;
  return (
    <button
      type="button"
      className="ai-chip"
      disabled={location === null}
      title={location === null ? NOT_FOUND : undefined}
      aria-label={`Show ${citation.kind} ${citation.name}`}
      onClick={() => location && onJump(location)}
    >
      {citation.kind === "part" ? <LibraryIcon /> : <RatsnestIcon />}
      {citation.name}
    </button>
  );
}

interface FindingRowProps {
  finding: AiFinding;
  onJump: Jump;
}

/** One finding: its summary, its detail, and the items it cites. */
function FindingRow({ finding, onJump }: FindingRowProps) {
  const { severity } = finding;
  return (
    <li className="erc-row ai-finding">
      <span className={`erc-row__icon erc-row__icon--${severity}`}>
        <SeverityIcon severity={severity} />
      </span>
      <span className="erc-row__text">
        <span className="erc-row__message">{finding.summary}</span>
        {finding.detail && (
          <span className="erc-row__detail">{finding.detail}</span>
        )}
        {finding.citations.length > 0 && (
          <span className="ai-citations">
            {finding.citations.map((citation, index) => (
              <CitationChip
                key={`${citation.kind}:${citation.name}:${index}`}
                citation={citation}
                onJump={onJump}
              />
            ))}
          </span>
        )}
      </span>
    </li>
  );
}

interface FindingListProps {
  findings: AiFinding[];
  onJump: Jump;
}

/** A review's findings, grouped by severity. */
function FindingList({ findings, onJump }: FindingListProps) {
  if (findings.length === 0) {
    return (
      <p className="erc-panel__state" role="status">
        The review found nothing to report.
      </p>
    );
  }
  return (
    <div className="ai-review__list">
      {REVIEW_GROUPS.map(({ severity, title }) => {
        const members = findings.filter(
          (finding) => finding.severity === severity,
        );
        if (members.length === 0) {
          return null;
        }
        return (
          <section key={severity} aria-label={title}>
            <h3 className="erc-panel__group">
              {`${title} (${members.length})`}
            </h3>
            <ul className="ai-review__findings">
              {members.map((finding) => (
                <FindingRow
                  key={finding.id}
                  finding={finding}
                  onJump={onJump}
                />
              ))}
            </ul>
          </section>
        );
      })}
    </div>
  );
}

interface AiReviewPanelProps {
  /** `null` while the settings load. */
  settings: AiSettings | null;
  review: ReviewState;
  /** The document changed since the review ran. */
  stale: boolean;
  /** Read by screen readers when a review starts or ends. */
  announcement: string;
  onRun: () => void;
  onCancel: () => void;
  onOpenSettings: () => void;
  /** Shows a cited item on its canvas. */
  onJump: Jump;
  onClose: () => void;
}

/** The design review panel. */
export function AiReviewPanel({
  settings,
  review,
  stale,
  announcement,
  onRun,
  onCancel,
  onOpenSettings,
  onJump,
  onClose,
}: AiReviewPanelProps) {
  const configured =
    settings === null || (settings.endpoint !== "" && settings.model !== "");
  const running = review.status === "running";
  const done = review.status === "done" ? review.review : null;
  const settingsButton = (
    <button type="button" className="button" onClick={onOpenSettings}>
      AI Settings
    </button>
  );
  const runButton = (primary: boolean) => (
    <button
      type="button"
      className={primary ? "button button--primary" : "button"}
      onClick={onRun}
    >
      Run Review
    </button>
  );

  let content: ReactNode;
  switch (review.status) {
    case "idle":
      content = configured ? (
        <div className="erc-panel__state">
          <p className="erc-panel__note">{INTRO}</p>
          {settings && (
            <p className="erc-panel__note ai-endpoint">
              {`Sends to ${settings.endpoint}`}
            </p>
          )}
          {runButton(true)}
        </div>
      ) : (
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
      break;
    case "running": {
      const model = settings ? ` with ${settings.model}` : "";
      content = (
        <p className="erc-panel__state" role="status">
          {`Reviewing the design${model}...`}
        </p>
      );
      break;
    }
    case "cancelled":
      content = (
        <p className="erc-panel__state" role="status">
          Review cancelled.
        </p>
      );
      break;
    case "failed": {
      const { error } = review;
      const action = aiErrorAction(error);
      content = (
        <div className="erc-panel__state" role="alert">
          <p className="form__error">{error.message}</p>
          {error.detail && <p className="erc-panel__note">{error.detail}</p>}
          {action === "settings" ? settingsButton : runButton(true)}
        </div>
      );
      break;
    }
    case "done":
      content = (
        <FindingList findings={review.review.findings} onJump={onJump} />
      );
      break;
  }

  return (
    <section className="erc-panel" aria-label={TITLE}>
      <header className="erc-panel__header">
        <h2 className="erc-panel__title">{TITLE}</h2>
        {done && stale && (
          <span className="erc-panel__badge">Out of date</span>
        )}
        <div className="erc-panel__actions">
          {settingsButton}
          {running ? (
            <button type="button" className="button" onClick={onCancel}>
              Cancel
            </button>
          ) : (
            review.status !== "idle" && configured && runButton(stale)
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
      {done && (
        <p className="sim-panel__notice sim-panel__notice--info ai-endpoint">
          {reviewHeadline(done)}
        </p>
      )}
      {done?.truncated && (
        <p className="sim-panel__notice sim-panel__notice--warning">
          <WarningIcon />
          {TRUNCATED}
        </p>
      )}
      <div className="erc-panel__content">{content}</div>
      <div className="visually-hidden" aria-live="polite">
        {announcement}
      </div>
    </section>
  );
}
