/**
 * Tests of the AI assistant's shared logic: the consent retry, the action each
 * error offers, and the text screen readers and titles show.
 */
import { describe, expect, it, vi } from "vitest";
import {
  aiErrorAction,
  explainLabel,
  requestWithConsent,
  reviewSummary,
  simulationTopic,
} from "./ai";
import type { AiFindingSeverity } from "./bindings/AiFindingSeverity";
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
