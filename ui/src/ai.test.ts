/**
 * Tests of the AI assistant's shared logic: the consent retry, the action each
 * error offers, and the text screen readers and titles show.
 */
import { describe, expect, it, vi } from "vitest";
import {
  EMPTY_GENERATION_LOG,
  aiErrorAction,
  candidateBounds,
  explainLabel,
  generationHeadline,
  measuredText,
  parseGenerationAttempts,
  phaseLabel,
  previewSummary,
  progressAnnouncement,
  recordProgress,
  requestWithConsent,
  reviewSummary,
  simulationTopic,
} from "./ai";
import type { AiAttempt } from "./bindings/AiAttempt";
import type { AiCandidate } from "./bindings/AiCandidate";
import type { AiFindingSeverity } from "./bindings/AiFindingSeverity";
import type { AiGenerationProgress } from "./bindings/AiGenerationProgress";
import type { AiPhase } from "./bindings/AiPhase";
import type { AiReview } from "./bindings/AiReview";
import type { AppErrorKind } from "./bindings/AppErrorKind";

const ENDPOINT = "http://localhost:11434/v1";

/** An error as the core reports it. */
function coreError(kind: AppErrorKind, detail: string | null = null) {
  return Object.assign(new Error(`${kind} failed`), { kind, detail });
}

/** A review by the local endpoint with findings of `severities`. */
function reviewOf(...severities: AiFindingSeverity[]): AiReview {
  const findings = severities.map((severity, index) => ({
    id: `finding-${index + 1}`,
    severity,
    summary: "Check the output stage",
    detail: "",
    citations: [],
  }));
  return { endpoint: ENDPOINT, findings, truncated: false };
}

describe("requestWithConsent", () => {
  it("asks for consent and runs the request again once allowed", async () => {
    let attempts = 0;
    const request = () => {
      attempts += 1;
      return attempts === 1
        ? Promise.reject(coreError("aiConsentRequired", ENDPOINT))
        : Promise.resolve("reviewed");
    };
    const askConsent = vi.fn(() => Promise.resolve(true));
    const result = await requestWithConsent(request, askConsent);
    expect(result).toBe("reviewed");
    expect(askConsent).toHaveBeenCalledWith(ENDPOINT);
    expect(attempts).toBe(2);
  });

  it("sends nothing more when the user declines", async () => {
    let attempts = 0;
    const request = () => {
      attempts += 1;
      return Promise.reject(coreError("aiConsentRequired", ENDPOINT));
    };
    const askConsent = vi.fn(() => Promise.resolve(false));
    const result = await requestWithConsent(request, askConsent);
    expect(result).toBeNull();
    expect(attempts).toBe(1);
  });

  it("passes other errors on without asking", async () => {
    const failure = coreError("aiNetwork");
    const request = () => Promise.reject(failure);
    const askConsent = vi.fn(() => Promise.resolve(true));
    const outcome = requestWithConsent(request, askConsent);
    await expect(outcome).rejects.toBe(failure);
    expect(askConsent).not.toHaveBeenCalled();
  });
});

describe("aiErrorAction", () => {
  it("sends setup problems to the settings and offers a retry otherwise", () => {
    const action = (kind: AppErrorKind) =>
      aiErrorAction({ kind, message: "", detail: null });
    expect(action("aiNotConfigured")).toBe("settings");
    expect(action("aiAuth")).toBe("settings");
    expect(action("aiRateLimited")).toBe("retry");
    expect(action("aiMalformed")).toBe("retry");
    expect(action("aiCancelled")).toBeNull();
  });
});

describe("reviewSummary", () => {
  it("counts the findings of each severity", () => {
    const review = reviewOf("error", "error", "warning", "suggestion");
    const summary =
      "Design review complete: 2 errors, 1 warning, 1 suggestion.";
    expect(reviewSummary(review)).toBe(summary);
  });

  it("says when there is nothing to report", () => {
    const summary = "Design review complete: no findings.";
    expect(reviewSummary(reviewOf())).toBe(summary);
  });
});

describe("explainLabel", () => {
  it("keeps short labels and cuts long ones to 80 characters", () => {
    expect(explainLabel("Pin not connected")).toBe("Pin not connected");
    const cut = explainLabel("x".repeat(100));
    expect(Array.from(cut)).toHaveLength(80);
    expect(cut.endsWith("…")).toBe(true);
  });
});

describe("simulationTopic", () => {
  it("carries the failure's kind, message, and detail", () => {
    const message = "The operating point did not converge.";
    const topic = simulationTopic({
      kind: "simConvergence",
      message,
      detail: "Q1",
    });
    expect(topic).toEqual({
      type: "simulation",
      kind: "simConvergence",
      message,
      detail: "Q1",
    });
  });
});

/** A progress event of attempt `attempt` of three. */
function progressOf(
  attempt: number,
  phase: AiPhase,
  message = "",
): AiGenerationProgress {
  return { attempt, maxAttempts: 3, phase, message };
}

/** A candidate with one resistor, one wire, one label, and one flag. */
function candidateOf(attempts: AiAttempt[]): AiCandidate {
  return {
    id: "c0ffee00-0000-4000-8000-000000000001",
    baseRevision: 7,
    endpoint: ENDPOINT,
    prompt: "A divider.",
    maxAttempts: 3,
    attempts,
    assertions: [],
    definitions: {},
    instances: [
      {
        uuid: "c0ffee00-0000-4000-8000-000000000002",
        libId: "Device:R",
        xNm: 50_000_000,
        yNm: 40_000_000,
        rotation: 0,
        mirror: null,
        reference: null,
        value: null,
        pins: [],
      },
    ],
    wires: [
      {
        uuid: "c0ffee00-0000-4000-8000-000000000003",
        start: [45_000_000, 30_000_000],
        end: [45_000_000, 35_000_000],
      },
    ],
    junctions: [],
    labels: [
      {
        uuid: "c0ffee00-0000-4000-8000-000000000004",
        text: "OUT",
        shape: null,
        position: [60_000_000, 30_000_000],
        rotation: 0,
      },
    ],
    noConnects: [
      {
        uuid: "c0ffee00-0000-4000-8000-000000000005",
        position: [52_000_000, 48_000_000],
      },
    ],
  };
}

describe("circuit generation", () => {
  it("records each failure under the phase it failed in", () => {
    let log = EMPTY_GENERATION_LOG;
    log = recordProgress(log, progressOf(1, "requesting"));
    log = recordProgress(log, progressOf(1, "compiling"));
    log = recordProgress(log, progressOf(1, "failed", "could not be read"));
    expect(log.current).toBeNull();
    expect(log.attempts).toEqual([
      { number: 1, phase: "compiling", log: "could not be read" },
    ]);
    log = recordProgress(log, progressOf(2, "checkingErc"));
    expect(log.current?.phase).toBe("checkingErc");
    expect(log.attempts).toHaveLength(1);
  });

  it("announces only new attempts and phases", () => {
    const compiling = progressOf(1, "compiling");
    expect(progressAnnouncement(null, compiling)).toBe(
      "Attempt 1 of 3: compiling the circuit.",
    );
    expect(progressAnnouncement(compiling, compiling)).toBeNull();
    const failed = progressOf(1, "failed");
    expect(progressAnnouncement(compiling, failed)).toBe(
      "Attempt 1 of 3 failed.",
    );
    expect(phaseLabel("simulating")).toBe("Running assertions");
  });

  it("names the passing attempt and what the preview shows", () => {
    const candidate = candidateOf([
      { number: 1, phase: "compiling", log: "" },
      { number: 2, phase: "passed", log: "" },
    ]);
    expect(generationHeadline(candidate)).toBe(
      `Generated by ${ENDPOINT}: passed on attempt 2 of 3.`,
    );
    expect(previewSummary(candidate)).toBe(
      "Preview of the generated circuit: 1 symbol, 1 wire, 1 label.",
    );
  });

  it("bounds every item of a candidate", () => {
    const bounds = candidateBounds(candidateOf([]));
    expect(bounds).toEqual({
      minX: 45_000_000,
      minY: 30_000_000,
      maxX: 60_000_000,
      maxY: 48_000_000,
    });
  });

  it("reads measured values and attempt counts", () => {
    expect(measuredText(2.4999999, "V")).toBe("measured 2.5 V");
    expect(measuredText(-0.00035355, "A")).toBe("measured -0.0003536 A");
    expect(parseGenerationAttempts(" 4 ")).toBe(4);
    expect(parseGenerationAttempts("0")).toBeNull();
    expect(parseGenerationAttempts("11")).toBeNull();
    expect(parseGenerationAttempts("2.5")).toBeNull();
    expect(parseGenerationAttempts("")).toBeNull();
  });
});
