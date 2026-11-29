/**
 * Tests of the fabrication export's layer list, readiness warnings, and summaries.
 */
import { describe, expect, it } from "vitest";
import type { FabricationReadiness } from "./bindings/FabricationReadiness";
import {
  bundleName,
  exportSummary,
  fabricationLayers,
  outputHint,
  readinessWarnings,
} from "./fabrication";

/** A board with an outline, footprints, and nothing wrong. */
function readyBoard(): FabricationReadiness {
  return {
    hasOutline: true,
    drcErrors: 0,
    drcWarnings: 0,
    unannotated: [],
    outsideOutline: [],
    footprints: 4,
  };
}

describe("fabricationLayers", () => {
  it("lists copper top to bottom, then the technical layers", () => {
    const layers = fabricationLayers(4);
    expect(layers.map((layer) => layer.name)).toEqual([
      "F.Cu",
      "In1.Cu",
      "In2.Cu",
      "B.Cu",
      "F.Mask",
      "B.Mask",
      "F.Paste",
      "B.Paste",
      "F.SilkS",
      "B.SilkS",
      "Edge.Cuts",
    ]);
  });

  it("shows silkscreen layers by their KiCad names", () => {
    const labels = fabricationLayers(2).map((layer) => layer.label);
    expect(labels).toContain("F.Silkscreen");
    expect(labels).toContain("B.Silkscreen");
    expect(labels).not.toContain("F.SilkS");
  });
});

describe("readinessWarnings", () => {
  it("has nothing to say about a ready board", () => {
    expect(readinessWarnings(readyBoard())).toEqual([]);
  });

  it("names every problem in order", () => {
    const warnings = readinessWarnings({
      hasOutline: false,
      drcErrors: 1,
      drcWarnings: 3,
      unannotated: ["R?", "C?"],
      outsideOutline: ["J1"],
      footprints: 0,
    });
    expect(warnings).toEqual([
      "The board has no Edge.Cuts outline. The board house cannot cut its shape.",
      "Design rules check found 1 error and 3 warnings.",
      "Unannotated footprints: R?, C?",
      "Footprints outside the board outline: J1",
      "The board has no footprints.",
    ]);
  });
});

describe("summaries", () => {
  it("names the zip bundle after the project", () => {
    expect(bundleName("amp")).toBe("amp-fab.zip");
    expect(outputHint("C:\\work\\amp\\fab", "amp", true)).toBe(
      "Writes the package to C:\\work\\amp\\fab and amp-fab.zip",
    );
    expect(outputHint("C:\\work\\amp\\fab", "amp", false)).toBe(
      "Writes the package to C:\\work\\amp\\fab",
    );
  });

  it("counts the files an export wrote", () => {
    const report = {
      directory: "C:\\work\\amp\\fab",
      files: ["amp-F_Cu.gtl"],
      zip: null,
    };
    expect(exportSummary(report)).toBe("Wrote 1 file to C:\\work\\amp\\fab.");
    const bundled = { ...report, files: ["a", "b"], zip: "amp-fab.zip" };
    expect(exportSummary(bundled)).toBe(
      "Wrote 2 files and amp-fab.zip to C:\\work\\amp\\fab.",
    );
  });
});
