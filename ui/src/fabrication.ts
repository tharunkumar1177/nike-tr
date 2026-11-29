/**
 * The fabrication export's choices and wording: the layers a package can hold, with
 * the names KiCad shows for them, the warnings about a board that isn't ready, and
 * the summaries of what an export writes.
 */
import type { FabricationReadiness } from "./bindings/FabricationReadiness";
import type { FabricationReport } from "./bindings/FabricationReport";
import { copperLayerNames } from "./boardSetup";
import { joinPath } from "./paths";

/** A layer the export can plot: its board layer name and the name shown for it. */
export interface FabricationLayer {
  name: string;
  label: string;
}

/** The layers that aren't copper, in the order the core writes them. */
const TECHNICAL_LAYERS: FabricationLayer[] = [
  { name: "F.Mask", label: "F.Mask" },
  { name: "B.Mask", label: "B.Mask" },
  { name: "F.Paste", label: "F.Paste" },
  { name: "B.Paste", label: "B.Paste" },
  { name: "F.SilkS", label: "F.Silkscreen" },
  { name: "B.SilkS", label: "B.Silkscreen" },
  { name: "Edge.Cuts", label: "Edge.Cuts" },
];

/** The folder the package goes to unless the user picks another. */
export const DEFAULT_OUTPUT_FOLDER = "fab";

/** Every layer a board with `copper` copper layers can plot, top copper first. */
export function fabricationLayers(copper: number): FabricationLayer[] {
  const copperLayers = copperLayerNames(copper).map((name) => ({
    name,
    label: name,
  }));
  return [...copperLayers, ...TECHNICAL_LAYERS];
}

/** The default output folder inside the project folder `directory`. */
export function defaultOutputFolder(directory: string): string {
  return joinPath(directory, DEFAULT_OUTPUT_FOLDER);
}

/** The name of the zip bundle of the project `name`, as the core writes it. */
export function bundleName(name: string): string {
  return `${name}-fab.zip`;
}

/** `count` and `noun`, with the noun pluralized when needed. */
function countOf(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}

/** What the board house might reject, one sentence each; empty when nothing. */
export function readinessWarnings(readiness: FabricationReadiness): string[] {
  const warnings: string[] = [];
  if (!readiness.hasOutline) {
    warnings.push(
      "The board has no Edge.Cuts outline. The board house cannot cut its shape.",
    );
  }
  if (readiness.drcErrors > 0 || readiness.drcWarnings > 0) {
    const errors = countOf(readiness.drcErrors, "error");
    const warningCount = countOf(readiness.drcWarnings, "warning");
    warnings.push(`Design rules check found ${errors} and ${warningCount}.`);
  }
  if (readiness.unannotated.length > 0) {
    warnings.push(
      `Unannotated footprints: ${readiness.unannotated.join(", ")}`,
    );
  }
  if (readiness.outsideOutline.length > 0) {
    warnings.push(
      `Footprints outside the board outline: ${readiness.outsideOutline.join(", ")}`,
    );
  }
  if (readiness.footprints === 0) {
    warnings.push("The board has no footprints.");
  }
  return warnings;
}

/** The hint under the output folder: where the package goes, and the zip if any. */
export function outputHint(
  folder: string,
  name: string,
  bundle: boolean,
): string {
  const zip = bundle ? ` and ${bundleName(name)}` : "";
  return `Writes the package to ${folder}${zip}`;
}

/** The sentence that reports a finished export. */
export function exportSummary(report: FabricationReport): string {
  const files = countOf(report.files.length, "file");
  const written = report.zip ? `${files} and ${report.zip}` : files;
  return `Wrote ${written} to ${report.directory}.`;
}
