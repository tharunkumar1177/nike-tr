/**
 * Tests of the AI design review and explanation panels: their states, the
 * findings grouped by severity, jumping to cited items, and the actions each
 * error offers.
 */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ExplainState, ReviewState } from "../ai";
import type { AiLocation } from "../bindings/AiLocation";
import type { AiReview } from "../bindings/AiReview";
import type { AiSettings } from "../bindings/AiSettings";
import { AiExplainPanel } from "./AiExplainPanel";
import { AiReviewPanel } from "./AiReviewPanel";

const ENDPOINT = "http://localhost:11434/v1";

const SETTINGS: AiSettings = {
  endpoint: ENDPOINT,
  model: "llama3.2",
  hasKey: false,
  consented: true,
  generationRetries: 3,
};

const R3_LOCATION: AiLocation = {
  view: "schematic",
  position: [25_400_000, 12_700_000],
  uuids: ["5f0c1d2e-0000-4000-8000-000000000003"],
};

const REVIEW: AiReview = {
  endpoint: ENDPOINT,
  truncated: true,
  findings: [
    {
      id: "finding-1",
      severity: "suggestion",
      summary: "Add bulk capacitance near U1",
      detail: "The supply has only a 100 nF capacitor.",
      citations: [{ kind: "part", name: "U1", location: null }],
    },
    {
      id: "finding-2",
      severity: "error",
      summary: "The output is shorted to ground",
      detail: "R3 ties /OUT directly to GND.",
      citations: [{ kind: "part", name: "R3", location: R3_LOCATION }],
    },
  ],
};

/** The callbacks of a review panel, as mocks. */
function reviewCallbacks() {
  return {
    onRun: vi.fn(),
    onCancel: vi.fn(),
    onOpenSettings: vi.fn(),
    onJump: vi.fn(),
    onClose: vi.fn(),
  };
}

/** Renders the review panel showing `review`. */
function renderReview(review: ReviewState, settings = SETTINGS) {
  const callbacks = reviewCallbacks();
  render(
    <AiReviewPanel
      settings={settings}
      review={review}
      stale={false}
      announcement=""
      {...callbacks}
    />,
  );
  return callbacks;
}

afterEach(() => {
  cleanup();
});

describe("AiReviewPanel", () => {
  it("lists findings by severity and jumps to the parts they cite", () => {
    const { onJump } = renderReview({
      status: "done",
      review: REVIEW,
      revision: 3,
    });
    const headings = screen.getAllByRole("heading", { level: 3 });
    const titles = headings.map((heading) => heading.textContent);
    expect(titles).toEqual(["Errors (1)", "Suggestions (1)"]);
    const headline = `Reviewed by ${ENDPOINT}: 2 findings.`;
    expect(screen.getByText(headline)).toBeTruthy();
    const truncated = /too large to send whole/;
    expect(screen.getByText(truncated)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Show part R3" }));
    expect(onJump).toHaveBeenCalledWith(R3_LOCATION);
    const missing = screen.getByRole<HTMLButtonElement>("button", {
      name: "Show part U1",
    });
    expect(missing.disabled).toBe(true);
  });

  it("sends an unconfigured assistant to the settings", () => {
    const unset = { ...SETTINGS, endpoint: "", model: "" };
    const { onOpenSettings } = renderReview({ status: "idle" }, unset);
    expect(screen.queryByRole("button", { name: "Run Review" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open AI Settings" }));
    expect(onOpenSettings).toHaveBeenCalled();
  });

  it("offers Cancel while the review runs", () => {
    const { onCancel } = renderReview({ status: "running" });
    const status = screen.getByRole("status");
    expect(status.textContent).toBe("Reviewing the design with llama3.2...");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalled();
  });

  it("offers a retry after a rate limit", () => {
    const message = "The AI endpoint is busy. Try again in 30 seconds.";
    const error = { kind: "aiRateLimited" as const, message, detail: null };
    const { onRun } = renderReview({ status: "failed", error });
    expect(screen.getByRole("alert").textContent).toContain(message);
    const runs = screen.getAllByRole("button", { name: "Run Review" });
    fireEvent.click(runs[0] as HTMLElement);
    expect(onRun).toHaveBeenCalled();
  });
});

/** Renders the explanation panel showing `explain`. */
function renderExplain(explain: ExplainState) {
  const callbacks = {
    onStop: vi.fn(),
    onCopy: vi.fn(),
    onRetry: vi.fn(),
    onOpenSettings: vi.fn(),
    onClose: vi.fn(),
  };
  render(<AiExplainPanel explain={explain} announcement="" {...callbacks} />);
  return callbacks;
}

const STREAMING: ExplainState = {
  topic: { type: "erc", id: "pin_not_connected:R1:2" },
  label: "Pin not connected",
  status: "streaming",
  text: "Pin 2 of R1 ",
  error: null,
};

describe("AiExplainPanel", () => {
  it("shows the explanation so far and stops it", () => {
    const { onStop } = renderExplain(STREAMING);
    const title = screen.getByRole("heading", { level: 2 });
    expect(title.textContent).toBe("Explain: Pin not connected");
    const text = screen.getByRole("document", { name: "Explanation" });
    expect(text.textContent).toBe("Pin 2 of R1 ");
    expect(text.getAttribute("aria-busy")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(onStop).toHaveBeenCalled();
  });

  it("asks again and copies a finished explanation", () => {
    const done: ExplainState = {
      ...STREAMING,
      status: "done",
      text: "Pin 2 of R1 is not connected to anything.",
    };
    const { onRetry, onCopy } = renderExplain(done);
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(onCopy).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Ask Again" }));
    expect(onRetry).toHaveBeenCalled();
  });

  it("sends a rejected key to the settings", () => {
    const message = "The AI endpoint rejected the API key.";
    const failed: ExplainState = {
      ...STREAMING,
      status: "failed",
      text: "",
      error: { kind: "aiAuth", message, detail: null },
    };
    const { onOpenSettings } = renderExplain(failed);
    expect(screen.getByRole("alert").textContent).toContain(message);
    fireEvent.click(screen.getByRole("button", { name: "AI Settings" }));
    expect(onOpenSettings).toHaveBeenCalled();
  });
});
