/**
 * The AI assistant's shared logic: the state of a review and an explanation,
 * what to offer after each error, asking for consent before project data
 * leaves the computer, the local server presets, and what screen readers hear.
 */
import type { AiFindingSeverity } from "./bindings/AiFindingSeverity";
import type { AiReview } from "./bindings/AiReview";
import type { AiTopic } from "./bindings/AiTopic";
import { type ErrorReport, toErrorReport } from "./ipc";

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
