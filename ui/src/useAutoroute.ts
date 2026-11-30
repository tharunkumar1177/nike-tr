/**
 * Autorouting of the open board: the limits typed for the next run, the run
 * in progress with its phase, elapsed time, and log, and how it ended. A run
 * keeps going while its dialog is hidden; switching projects cancels it.
 */
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  type AutorouteRun,
  type SettingsTexts,
  appendLog,
  cpuCount,
  defaultSettingsTexts,
  finishedAnnouncement,
  phaseLabel,
} from "./autoroute";
import type { AutoroutePhase } from "./bindings/AutoroutePhase";
import type { AutorouteProgress } from "./bindings/AutorouteProgress";
import type { AutorouteResult } from "./bindings/AutorouteResult";
import type { AutorouteSettings } from "./bindings/AutorouteSettings";
import {
  AUTOROUTE_PROGRESS_EVENT,
  cancelAutorouting,
  describeIpcError,
  startAutorouting,
  subscribe,
  toErrorReport,
} from "./ipc";

const IDLE: AutorouteRun = { status: "idle" };
const TICK_MS = 1000;

/** What the Autoroute dialog and the status bar show, and what they can do. */
export interface Autoroute {
  run: AutorouteRun;
  running: boolean;
  /** The router's log lines, newest last. */
  log: string[];
  /** Seconds since the running run started; 0 otherwise. */
  elapsedSeconds: number;
  texts: SettingsTexts;
  setTexts: (texts: SettingsTexts) => void;
  cpus: number;
  /** Read by screen readers as a run moves on; never the log lines. */
  announcement: string;
  start: (settings: AutorouteSettings) => void;
  cancel: () => void;
  /** Forgets how the last run ended, so the dialog offers a new one. */
  reset: () => void;
}

/**
 * The autorouting of the project open at `directory`. `onFinished` gets the
 * result of each run that added its routes to the board.
 */
export function useAutoroute(
  directory: string | null,
  onFinished: (result: AutorouteResult) => void,
): Autoroute {
  const [cpus] = useState(cpuCount);
  const [texts, setTexts] = useState<SettingsTexts>(() =>
    defaultSettingsTexts(cpus),
  );
  const [run, setRun] = useState<AutorouteRun>(IDLE);
  const [log, setLog] = useState<string[]>([]);
  const [now, setNow] = useState(() => performance.now());
  const [announcement, setAnnouncement] = useState("");
  const ticketRef = useRef(0);
  const runningRef = useRef(false);
  const phaseRef = useRef<AutoroutePhase>("exporting");
  const directoryRef = useRef(directory);
  const onFinishedRef = useRef(onFinished);
  useLayoutEffect(() => {
    onFinishedRef.current = onFinished;
  });

  useEffect(() => {
    const onProgress = (progress: AutorouteProgress) => {
      if (!runningRef.current) {
        return;
      }
      const { message, phase } = progress;
      if (message !== null) {
        setLog((lines) => appendLog(lines, message));
      }
      if (phase === phaseRef.current) {
        return;
      }
      phaseRef.current = phase;
      setAnnouncement(`${phaseLabel(phase)}.`);
      setRun((current) =>
        current.status === "running" ? { ...current, phase } : current,
      );
    };
    return subscribe(AUTOROUTE_PROGRESS_EVENT, onProgress);
  }, []);

  const running = run.status === "running";
  useEffect(() => {
    if (!running) {
      return;
    }
    const timer = window.setInterval(() => setNow(performance.now()), TICK_MS);
    return () => window.clearInterval(timer);
  }, [running]);

  useEffect(() => {
    if (directory === directoryRef.current) {
      return;
    }
    directoryRef.current = directory;
    ticketRef.current += 1;
    if (runningRef.current) {
      runningRef.current = false;
      void cancelAutorouting().catch(() => undefined);
    }
    setRun(IDLE);
    setLog([]);
  }, [directory]);

  const start = (settings: AutorouteSettings) => {
    if (runningRef.current) {
      return;
    }
    const ticket = ++ticketRef.current;
    const startedMs = performance.now();
    runningRef.current = true;
    phaseRef.current = "exporting";
    setLog([]);
    setNow(startedMs);
    setRun({ status: "running", phase: "exporting", startedMs });
    setAnnouncement("Autorouting started.");
    startAutorouting(settings).then(
      (result) => {
        if (ticket !== ticketRef.current) {
          return;
        }
        runningRef.current = false;
        setRun({ status: "done", result });
        setAnnouncement(finishedAnnouncement(result));
        onFinishedRef.current(result);
      },
      (error: unknown) => {
        if (ticket !== ticketRef.current) {
          return;
        }
        runningRef.current = false;
        const report = toErrorReport(error);
        if (report.kind === "autorouteCancelled") {
          setRun({ status: "cancelled" });
          setAnnouncement("Autorouting cancelled. The board was not changed.");
        } else if (report.kind === "autorouteStale") {
          setRun({ status: "stale" });
          setAnnouncement(report.message);
        } else {
          setRun({ status: "failed", error: report });
          setAnnouncement(`Autorouting failed: ${report.message}`);
        }
      },
    );
  };

  const cancel = () => {
    cancelAutorouting().catch((error: unknown) =>
      setAnnouncement(`Couldn't cancel: ${describeIpcError(error)}`),
    );
  };

  const reset = () => {
    if (!runningRef.current) {
      setRun(IDLE);
    }
  };

  const elapsedSeconds =
    run.status === "running" ? Math.max(0, (now - run.startedMs) / 1000) : 0;
  return {
    run,
    running,
    log,
    elapsedSeconds,
    texts,
    setTexts,
    cpus,
    announcement,
    start,
    cancel,
    reset,
  };
}
