/**
 * Tests of autorouting's settings and wording: the typed limits and their
 * ranges, why a board can't be routed yet, elapsed time, the kept log, and the
 * summaries of a finished run.
 */
import { describe, expect, it } from "vitest";
import {
  MAX_LOG_LINES,
  appendLog,
  defaultSettingsTexts,
  errorCount,
  finishedAnnouncement,
  formatElapsed,
  maxThreads,
  preflightMessage,
  readSettings,
  resultSummary,
  unroutedCount,
} from "./autoroute";
import type { AutorouteResult } from "./bindings/AutorouteResult";
import type { DrcViolation } from "./bindings/DrcViolation";
import type { OutlineGraphic } from "./bindings/OutlineGraphic";
import { projectSnapshot, resistorFootprint } from "./testData";

const OUTLINE: OutlineGraphic[] = [
  {
    uuid: "outline-1",
    geometry: { type: "rect", start: [0, 0], end: [50_000_000, 40_000_000] },
    widthNm: 50_000,
  },
];

/** A violation of `rule` with `severity` at the board's origin. */
function violation(
  rule: string,
  severity: DrcViolation["severity"],
): DrcViolation {
  return {
    id: `${rule}-${severity}`,
    rule,
    severity,
    message: `${rule} problem`,
    position: [0, 0],
    layer: null,
    uuids: [],
  };
}

/** A finished run that added `tracksAdded` tracks and left `violations`. */
function result(overrides: Partial<AutorouteResult> = {}): AutorouteResult {
  return {
    timedOut: false,
    elapsedSeconds: 252,
    tracksAdded: 214,
    viasAdded: 63,
    violations: [],
    ...overrides,
  };
}

describe("readSettings", () => {
  it("reads the default limits on a computer with eight CPUs", () => {
    const read = readSettings(defaultSettingsTexts(8), 8);
    expect(read.settings).toEqual({
      maxPasses: 100,
      maxThreads: 4,
      timeoutMinutes: 10,
    });
    expect(read.messages).toEqual({});
  });

  it("caps threads at the CPUs the computer has", () => {
    expect(defaultSettingsTexts(2).maxThreads).toBe("2");
    expect(maxThreads(512)).toBe(256);
    const read = readSettings(
      { maxPasses: "100", maxThreads: "3", timeoutMinutes: "10" },
      2,
    );
    expect(read.settings).toBeNull();
    expect(read.messages.maxThreads).toBe("Enter a whole number from 1 to 2.");
  });

  it("refuses limits that aren't whole numbers in range", () => {
    const read = readSettings(
      { maxPasses: "0", maxThreads: "1.5", timeoutMinutes: "121" },
      8,
    );
    expect(read.settings).toBeNull();
    expect(read.messages).toEqual({
      maxPasses: "Enter a whole number from 1 to 1000.",
      maxThreads: "Enter a whole number from 1 to 8.",
      timeoutMinutes: "Enter a whole number from 1 to 120.",
    });
  });

  it("accepts limits with spaces around them", () => {
    const read = readSettings(
      { maxPasses: " 1000 ", maxThreads: "1", timeoutMinutes: "120" },
      8,
    );
    expect(read.settings).toEqual({
      maxPasses: 1000,
      maxThreads: 1,
      timeoutMinutes: 120,
    });
  });
});

describe("preflightMessage", () => {
  it("asks for an outline, then footprints, then something to route", () => {
    expect(preflightMessage(projectSnapshot())).toMatch(/no outline/);
    const outlined = projectSnapshot({ boardOutline: OUTLINE });
    expect(preflightMessage(outlined)).toMatch(/no footprints/);
    const placed = projectSnapshot({
      boardOutline: OUTLINE,
      footprints: [resistorFootprint()],
    });
    expect(preflightMessage(placed)).toMatch(/already routed/);
  });

  it("lets a board with unrouted connections be routed", () => {
    const project = projectSnapshot({
      boardOutline: OUTLINE,
      footprints: [resistorFootprint()],
      ratsnest: [
        { net: "GND", from: [19_175_000, 20_000_000], to: [30_000_000, 0] },
      ],
    });
    expect(preflightMessage(project)).toBeNull();
  });
});

describe("formatElapsed and appendLog", () => {
  it("shows minutes and seconds", () => {
    expect(formatElapsed(0)).toBe("0:00");
    expect(formatElapsed(9.9)).toBe("0:09");
    expect(formatElapsed(252)).toBe("4:12");
    expect(formatElapsed(3725)).toBe("62:05");
    expect(formatElapsed(-4)).toBe("0:00");
  });

  it("keeps only the newest log lines", () => {
    let lines: string[] = [];
    for (let index = 0; index < MAX_LOG_LINES + 2; index += 1) {
      lines = appendLog(lines, `line ${index}`);
    }
    expect(lines).toHaveLength(MAX_LOG_LINES);
    expect(lines[0]).toBe("line 2");
    expect(lines.at(-1)).toBe(`line ${MAX_LOG_LINES + 1}`);
  });
});

describe("resultSummary", () => {
  it("reports a board with every connection routed", () => {
    expect(resultSummary(result())).toBe(
      "Every connection is routed. Added 214 tracks and 63 vias in 4:12.",
    );
  });

  it("counts the connections still to route and the errors", () => {
    const finished = result({
      tracksAdded: 1,
      viasAdded: 1,
      violations: [
        violation("unconnected", "warning"),
        violation("clearance", "error"),
      ],
    });
    expect(unroutedCount(finished)).toBe(1);
    expect(errorCount(finished)).toBe(1);
    expect(resultSummary(finished)).toBe(
      "Added 1 track and 1 via in 4:12. 1 connection still to route.",
    );
    expect(finishedAnnouncement(finished)).toBe(
      "Autorouting finished. Added 1 track and 1 via in 4:12. 1 connection still to route.",
    );
  });
});
