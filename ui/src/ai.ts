/**
 * The AI assistant's shared logic: the state of a review, an explanation, and
 * a circuit generation, what to offer after each error, asking for consent
 * before project data leaves the computer, the local server presets, and what
 * screen readers hear.
 */
import type { AiAttempt } from "./bindings/AiAttempt";
import type { AiCandidate } from "./bindings/AiCandidate";
import type { AiFindingSeverity } from "./bindings/AiFindingSeverity";
import type { AiGenerationProgress } from "./bindings/AiGenerationProgress";
import type { AiPhase } from "./bindings/AiPhase";
import type { AiReview } from "./bindings/AiReview";
import type { AiTopic } from "./bindings/AiTopic";
import { type ErrorReport, toErrorReport } from "./ipc";
import type { Bounds } from "./libraryPreview";
import { instanceBounds, instancePose } from "./symbols";

/** A local server the settings dialog can fill in. */
export interface EndpointPreset {
  label: string;
  endpoint: string;
}

export const AI_ENDPOINT_PRESETS: readonly EndpointPreset[] = [
  { label: "Use Ollama", endpoint: "http://localhost:11434/v1" },
  { label: "Use LM Studio", endpoint: "http://localhost:1234/v1" },
];

/** The longest violation message an explanation's title shows. */
const MAX_LABEL_CHARS = 80;

/** The latest design review, as the review panel shows it. */
export type ReviewState =
  | { status: "idle" }
  | { status: "running" }
  | { status: "done"; review: AiReview; revision: number }
  | { status: "cancelled" }
  | { status: "failed"; error: ErrorReport };

/** The latest explanation, as the explanation panel shows it. */
export interface ExplainState {
  topic: AiTopic;
  /** What the explanation is about, for its title. */
  label: string;
  status: "streaming" | "done" | "cancelled" | "failed";
  text: string;
  error: ErrorReport | null;
}

/** One severity's group of findings in the review panel. */
export interface ReviewGroup {
  severity: AiFindingSeverity;
  title: string;
}

/** The review groups in the order the panel lists them. */
export const REVIEW_GROUPS: readonly ReviewGroup[] = [
  { severity: "error", title: "Errors" },
  { severity: "warning", title: "Warnings" },
  { severity: "suggestion", title: "Suggestions" },
];

/** What fixes an AI error: the settings, trying again, or nothing. */
export type AiErrorAction = "settings" | "retry" | null;

/** The action a failed AI request offers. */
export function aiErrorAction(error: ErrorReport): AiErrorAction {
  switch (error.kind) {
    case "aiCancelled":
      return null;
    case "aiNotConfigured":
    case "aiAuth":
    case "invalidEdit":
    case "settings":
      return "settings";
    default:
      return "retry";
  }
}

/**
 * Asks whether project data may go to `endpoint`, and resolves once the user
 * answered: `true` after the consent is recorded.
 */
export type AskConsent = (endpoint: string) => Promise<boolean>;

/**
 * Runs `request`. When the endpoint needs the user's consent first, asks for
 * it and runs the request once more; resolves with `null` when the user
 * declines.
 */
export async function requestWithConsent<T>(
  request: () => Promise<T>,
  askConsent: AskConsent,
): Promise<T | null> {
  try {
    return await request();
  } catch (error) {
    const report = toErrorReport(error);
    if (report.kind !== "aiConsentRequired") {
      throw error;
    }
    const allowed = await askConsent(report.detail ?? "");
    return allowed ? request() : null;
  }
}

/** `count` and `noun`, with the noun plural unless the count is one. */
function countOf(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}

/** What screen readers hear when a review finishes. */
export function reviewSummary(review: AiReview): string {
  if (review.findings.length === 0) {
    return "Design review complete: no findings.";
  }
  const counts = REVIEW_GROUPS.map(({ severity }) => {
    const count = review.findings.filter(
      (finding) => finding.severity === severity,
    ).length;
    return countOf(count, severity);
  });
  return `Design review complete: ${counts.join(", ")}.`;
}

/** The second line of the review panel's header. */
export function reviewHeadline(review: AiReview): string {
  const total = countOf(review.findings.length, "finding");
  return `Reviewed by ${review.endpoint}: ${total}.`;
}

/** `text` cut to fit an explanation's title. */
export function explainLabel(text: string): string {
  const characters = Array.from(text);
  if (characters.length <= MAX_LABEL_CHARS) {
    return text;
  }
  return `${characters.slice(0, MAX_LABEL_CHARS - 1).join("")}…`;
}

/** The explanation topic of a failed simulation. */
export function simulationTopic(error: ErrorReport): AiTopic {
  return {
    type: "simulation",
    kind: error.kind ?? "unknown",
    message: error.message,
    detail: error.detail,
  };
}

/** The fewest and most attempts a circuit generation may make. */
export const MIN_GENERATION_ATTEMPTS = 1;
export const MAX_GENERATION_ATTEMPTS = 10;

/** The latest circuit generation, as the Generate Circuit panel shows it. */
export type GenerationState =
  | { status: "idle" }
  | { status: "running" }
  | { status: "passed"; candidate: AiCandidate }
  | { status: "failed"; error: ErrorReport }
  | { status: "stopped" }
  | { status: "merged" };

/**
 * What a running generation has reported: the attempts that finished, and
 * the step the current one is at.
 */
export interface GenerationLog {
  attempts: AiAttempt[];
  current: AiGenerationProgress | null;
}

export const EMPTY_GENERATION_LOG: GenerationLog = {
  attempts: [],
  current: null,
};

/** How each phase of an attempt reads in the panel. */
const PHASE_LABELS: Record<AiPhase, string> = {
  requesting: "Asking the model",
  compiling: "Compiling the circuit",
  checkingErc: "Checking electrical rules",
  simulating: "Running assertions",
  failed: "Failed",
  passed: "Passed",
};

/** The label of an attempt's phase. */
export function phaseLabel(phase: AiPhase): string {
  return PHASE_LABELS[phase];
}

/**
 * Adds one progress event to `log`. A failure ends the current attempt,
 * recorded under the phase it failed in, with the event's message as its log.
 */
export function recordProgress(
  log: GenerationLog,
  progress: AiGenerationProgress,
): GenerationLog {
  if (progress.phase !== "failed") {
    return { attempts: log.attempts, current: progress };
  }
  const { current } = log;
  const sameAttempt = current !== null && current.attempt === progress.attempt;
  const failedIn = sameAttempt ? current.phase : "requesting";
  const attempt: AiAttempt = {
    number: progress.attempt,
    phase: failedIn,
    log: progress.message,
  };
  return { attempts: [...log.attempts, attempt], current: null };
}

/**
 * What screen readers hear when a generation moves on, or `null` when the
 * step is neither a new attempt nor a new phase.
 */
export function progressAnnouncement(
  previous: AiGenerationProgress | null,
  progress: AiGenerationProgress,
): string | null {
  if (
    previous !== null &&
    previous.attempt === progress.attempt &&
    previous.phase === progress.phase
  ) {
    return null;
  }
  const attempt = `Attempt ${progress.attempt} of ${progress.maxAttempts}`;
  if (progress.phase === "failed") {
    return `${attempt} failed.`;
  }
  return `${attempt}: ${phaseLabel(progress.phase).toLowerCase()}.`;
}

/** The attempt that passed: the last one the candidate lists. */
function passingAttempt(candidate: AiCandidate): number {
  const last = candidate.attempts.at(-1);
  return last ? last.number : candidate.attempts.length;
}

/** The line under the panel's header once a circuit passed. */
export function generationHeadline(candidate: AiCandidate): string {
  const passed = passingAttempt(candidate);
  return `Generated by ${candidate.endpoint}: passed on attempt ${passed} of ${candidate.maxAttempts}.`;
}

/** What screen readers hear when a circuit passed. */
export function passedAnnouncement(candidate: AiCandidate): string {
  return `Generation passed on attempt ${passingAttempt(candidate)} of ${candidate.maxAttempts}.`;
}

/** The accessible label of a candidate's preview. */
export function previewSummary(candidate: AiCandidate): string {
  const symbols = countOf(candidate.instances.length, "symbol");
  const wires = countOf(candidate.wires.length, "wire");
  const labels = countOf(candidate.labels.length, "label");
  return `Preview of the generated circuit: ${symbols}, ${wires}, ${labels}.`;
}

/** A measured value with up to four significant digits, and its unit. */
export function measuredText(measured: number, unit: string): string {
  const value = Number.isFinite(measured)
    ? String(Number(measured.toPrecision(4)))
    : String(measured);
  return `measured ${value} ${unit}`;
}

/** `bounds` grown to hold the point `[x, y]`. */
function include(bounds: Bounds | null, x: number, y: number): Bounds {
  if (bounds === null) {
    return { minX: x, minY: y, maxX: x, maxY: y };
  }
  return {
    minX: Math.min(bounds.minX, x),
    minY: Math.min(bounds.minY, y),
    maxX: Math.max(bounds.maxX, x),
    maxY: Math.max(bounds.maxY, y),
  };
}

/**
 * The box around a candidate's symbols, wires, labels, and flags, in
 * nanometers, or `null` when it has none.
 */
export function candidateBounds(candidate: AiCandidate): Bounds | null {
  let bounds: Bounds | null = null;
  for (const instance of candidate.instances) {
    const preview = candidate.definitions[instance.libId];
    const box = preview
      ? instanceBounds(preview, instancePose(instance))
      : null;
    if (box) {
      bounds = include(bounds, box.minX, box.minY);
      bounds = include(bounds, box.maxX, box.maxY);
    } else {
      bounds = include(bounds, instance.xNm, instance.yNm);
    }
  }
  for (const wire of candidate.wires) {
    bounds = include(bounds, wire.start[0], wire.start[1]);
    bounds = include(bounds, wire.end[0], wire.end[1]);
  }
  for (const item of [...candidate.labels, ...candidate.noConnects]) {
    bounds = include(bounds, item.position[0], item.position[1]);
  }
  return bounds;
}

/**
 * The number of generation attempts `text` sets, or `null` unless it is a
 * whole number from 1 to 10.
 */
export function parseGenerationAttempts(text: string): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) {
    return null;
  }
  const value = Number(trimmed);
  return value >= MIN_GENERATION_ATTEMPTS && value <= MAX_GENERATION_ATTEMPTS
    ? value
    : null;
}
