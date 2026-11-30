/**
 * Autorouting's settings and wording: the limits a run takes and how typed
 * limits are checked, why a board can't be routed yet, the names of a run's
 * phases, the log it keeps, and the summaries of a finished run.
 */
import type { AutoroutePhase } from "./bindings/AutoroutePhase";
import type { AutorouteResult } from "./bindings/AutorouteResult";
import type { AutorouteSettings } from "./bindings/AutorouteSettings";
import type { ProjectSnapshot } from "./bindings/ProjectSnapshot";
import type { ErrorReport } from "./ipc";

/** The most log lines a run keeps; older ones drop off the top. */
export const MAX_LOG_LINES = 500;
/** The most passes, threads, and minutes the core accepts. */
const MAX_PASSES = 1000;
const MAX_THREADS = 256;
const MAX_MINUTES = 120;
/** The DRC rule key of a connection the ratsnest still has to join. */
export const UNCONNECTED_RULE = "unconnected";
/** The undo step a finished run adds to the board. */
export const AUTOROUTE_UNDO_LABEL = "Apply Autorouting";

/** A run of the autorouter and where it stands. */
export type AutorouteRun =
  | { status: "idle" }
  | { status: "running"; phase: AutoroutePhase; startedMs: number }
  | { status: "done"; result: AutorouteResult }
  | { status: "cancelled" }
  | { status: "stale" }
  | { status: "failed"; error: ErrorReport };

/** The typed limits of a run, as the fields hold them. */
export interface SettingsTexts {
  maxPasses: string;
  maxThreads: string;
  timeoutMinutes: string;
}

type SettingsKey = keyof SettingsTexts;

/** The settings, `null` while a field doesn't read, and each field's message. */
export interface ReadSettings {
  settings: AutorouteSettings | null;
  messages: Partial<Record<SettingsKey, string>>;
}

/** The CPUs this computer reports, at least one. */
export function cpuCount(): number {
  const reported = navigator.hardwareConcurrency;
  return Number.isInteger(reported) && reported > 0 ? reported : 4;
}

/** The most threads a run may take on a computer with `cpus` CPUs. */
export function maxThreads(cpus: number): number {
  return Math.min(Math.max(cpus, 1), MAX_THREADS);
}

/** The fields' first values: 100 passes on up to four threads for 10 minutes. */
export function defaultSettingsTexts(cpus: number): SettingsTexts {
  return {
    maxPasses: "100",
    maxThreads: String(Math.min(4, maxThreads(cpus))),
    timeoutMinutes: "10",
  };
}

/** `text` as a whole number from 1 to `max`, or `null`. */
function wholeNumber(text: string, max: number): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) {
    return null;
  }
  const value = Number(trimmed);
  return value >= 1 && value <= max ? value : null;
}

/** The message for a field that must hold a whole number from 1 to `max`. */
function rangeMessage(max: number): string {
  return `Enter a whole number from 1 to ${max}.`;
}

/** The settings typed in `texts` on a computer with `cpus` CPUs. */
export function readSettings(texts: SettingsTexts, cpus: number): ReadSettings {
  const limits: Record<SettingsKey, number> = {
    maxPasses: MAX_PASSES,
    maxThreads: maxThreads(cpus),
    timeoutMinutes: MAX_MINUTES,
  };
  const messages: ReadSettings["messages"] = {};
  const values = {} as AutorouteSettings;
  for (const key of Object.keys(limits) as SettingsKey[]) {
    const value = wholeNumber(texts[key], limits[key]);
    if (value === null) {
      messages[key] = rangeMessage(limits[key]);
    }
    values[key] = value ?? 0;
  }
  const valid = Object.keys(messages).length === 0;
  return { settings: valid ? values : null, messages };
}

/** Why `project`'s board can't be autorouted yet, or `null` when it can. */
export function preflightMessage(project: ProjectSnapshot): string | null {
  if (project.boardOutline.length === 0) {
    return "The board has no outline. Draw one with Tools > Board Outline... first.";
  }
  if (project.footprints.length === 0) {
    return "The board has no footprints. Run Tools > Update Board from Schematic first.";
  }
  if (project.ratsnest.length === 0) {
    return "Every connection is already routed. There is nothing to autoroute.";
  }
  return null;
}

/** What a phase is called while it runs. */
export function phaseLabel(phase: AutoroutePhase): string {
  switch (phase) {
    case "exporting":
      return "Exporting the board";
    case "routing":
      return "Routing";
    case "optimizing":
      return "Optimizing";
    case "saving":
      return "Saving the routes";
    case "importing":
      return "Importing the routes";
  }
}

/** `seconds` as `m:ss`, with minutes past 59 kept as they are. */
export function formatElapsed(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  const minutes = Math.floor(whole / 60);
  const rest = String(whole % 60).padStart(2, "0");
  return `${minutes}:${rest}`;
}

/** `lines` with `line` added, keeping the last {@link MAX_LOG_LINES}. */
export function appendLog(lines: readonly string[], line: string): string[] {
  const next = [...lines, line];
  return next.length > MAX_LOG_LINES ? next.slice(-MAX_LOG_LINES) : next;
}

/** `count` and `noun`, with the noun pluralized when needed. */
function countOf(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}

/** The connections a finished run left unrouted. */
export function unroutedCount(result: AutorouteResult): number {
  const unrouted = result.violations.filter(
    (item) => item.rule === UNCONNECTED_RULE,
  );
  return unrouted.length;
}

/** The design rule errors on the board after a finished run. */
export function errorCount(result: AutorouteResult): number {
  return result.violations.filter((item) => item.severity === "error").length;
}

/** The sentence that reports a finished run. */
export function resultSummary(result: AutorouteResult): string {
  const elapsed = formatElapsed(result.elapsedSeconds);
  const added = `Added ${countOf(result.tracksAdded, "track")} and ${countOf(result.viasAdded, "via")}`;
  const unrouted = unroutedCount(result);
  if (unrouted === 0) {
    return `Every connection is routed. ${added} in ${elapsed}.`;
  }
  return `${added} in ${elapsed}. ${countOf(unrouted, "connection")} still to route.`;
}

/** What screen readers hear when a run finishes. */
export function finishedAnnouncement(result: AutorouteResult): string {
  return `Autorouting finished. ${resultSummary(result)}`;
}
