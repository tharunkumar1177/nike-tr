/**
 * Circuit generation for the open project: the description being written,
 * the running request and the progress it reports, the circuit that passed,
 * and merging it into the schematic.
 */
import { useEffect, useRef, useState } from "react";
import {
  type AskConsent,
  EMPTY_GENERATION_LOG,
  type GenerationLog,
  type GenerationState,
  passedAnnouncement,
  progressAnnouncement,
  recordProgress,
  requestWithConsent,
} from "./ai";
import type { AiGenerationProgress } from "./bindings/AiGenerationProgress";
import {
  AI_GENERATION_EVENT,
  cancelAiRequest,
  describeIpcError,
  generateCircuit,
  mergeAiCandidate,
  subscribe,
  toErrorReport,
} from "./ipc";

const IDLE: GenerationState = { status: "idle" };
const RUNNING: GenerationState = { status: "running" };
const STOPPED: GenerationState = { status: "stopped" };
const MERGED: GenerationState = { status: "merged" };

/** What the Generate Circuit panel shows and the actions it offers. */
export interface AiGeneration {
  prompt: string;
  setPrompt: (prompt: string) => void;
  state: GenerationState;
  log: GenerationLog;
  /** The document changed since the circuit that passed was generated. */
  stale: boolean;
  merging: boolean;
  running: boolean;
  /** Read by screen readers as a generation moves on. */
  announcement: string;
  generate: () => void;
  stop: () => void;
  merge: () => void;
  discard: () => void;
  copyLog: (log: string) => void;
}

/**
 * The generation state of the project open at `directory`, now at
 * `revision`. Switching projects forgets the generation; `askConsent` asks
 * before the description first goes to an endpoint.
 */
export function useAiGeneration(
  revision: number,
  directory: string,
  askConsent: AskConsent,
): AiGeneration {
  const requestRef = useRef(0);
  const runningRef = useRef(false);
  const logRef = useRef<GenerationLog>(EMPTY_GENERATION_LOG);
  const directoryRef = useRef(directory);
  const [prompt, setPrompt] = useState("");
  const [state, setState] = useState<GenerationState>(IDLE);
  const [log, setLog] = useState<GenerationLog>(EMPTY_GENERATION_LOG);
  const [merging, setMerging] = useState(false);
  const [announcement, setAnnouncement] = useState("");

  /** Replaces the attempts shown. */
  const showLog = (next: GenerationLog) => {
    logRef.current = next;
    setLog(next);
  };

  useEffect(() => {
    const onProgress = (progress: AiGenerationProgress) => {
      if (!runningRef.current) {
        return;
      }
      const previous = logRef.current;
      const next = recordProgress(previous, progress);
      logRef.current = next;
      setLog(next);
      const spoken = progressAnnouncement(previous.current, progress);
      if (spoken !== null) {
        setAnnouncement(spoken);
      }
    };
    return subscribe(AI_GENERATION_EVENT, onProgress);
  }, []);

  useEffect(() => {
    if (directory === directoryRef.current) {
      return;
    }
    directoryRef.current = directory;
    requestRef.current += 1;
    runningRef.current = false;
    logRef.current = EMPTY_GENERATION_LOG;
    setLog(EMPTY_GENERATION_LOG);
    setState(IDLE);
    setPrompt("");
  }, [directory]);

  const generate = () => {
    const description = prompt;
    const ticket = ++requestRef.current;
    runningRef.current = true;
    showLog(EMPTY_GENERATION_LOG);
    setState(RUNNING);
    setAnnouncement("Generation started.");
    const request = () => generateCircuit(description);
    requestWithConsent(request, askConsent).then(
      (candidate) => {
        if (ticket !== requestRef.current) {
          return;
        }
        runningRef.current = false;
        if (candidate === null) {
          setState(IDLE);
          setAnnouncement("Generation not sent.");
          return;
        }
        setState({ status: "passed", candidate });
        setAnnouncement(passedAnnouncement(candidate));
      },
      (error: unknown) => {
        if (ticket !== requestRef.current) {
          return;
        }
        runningRef.current = false;
        const report = toErrorReport(error);
        if (report.kind === "aiCancelled") {
          setState(STOPPED);
          setAnnouncement("Generation stopped.");
        } else {
          setState({ status: "failed", error: report });
          setAnnouncement(`Generation failed: ${report.message}`);
        }
      },
    );
  };

  const stop = () => {
    cancelAiRequest().catch((error: unknown) =>
      setAnnouncement(`Couldn't stop: ${describeIpcError(error)}`),
    );
  };

  const merge = () => {
    if (state.status !== "passed") {
      return;
    }
    const { candidate } = state;
    const ticket = ++requestRef.current;
    setMerging(true);
    mergeAiCandidate(candidate.id, candidate.baseRevision)
      .then(
        () => {
          if (ticket !== requestRef.current) {
            return;
          }
          showLog(EMPTY_GENERATION_LOG);
          setState(MERGED);
          setPrompt("");
          setAnnouncement("Circuit merged into the schematic.");
        },
        (error: unknown) => {
          if (ticket !== requestRef.current) {
            return;
          }
          const report = toErrorReport(error);
          setState({ status: "failed", error: report });
          setAnnouncement(`Merge failed: ${report.message}`);
        },
      )
      .finally(() => setMerging(false));
  };

  const discard = () => {
    requestRef.current += 1;
    showLog(EMPTY_GENERATION_LOG);
    setState(IDLE);
    setAnnouncement("Generated circuit discarded.");
  };

  const copyLog = (text: string) => {
    navigator.clipboard.writeText(text).then(
      () => setAnnouncement("Log copied."),
      (error: unknown) =>
        setAnnouncement(`Couldn't copy: ${describeIpcError(error)}`),
    );
  };

  const stale =
    state.status === "passed" && state.candidate.baseRevision !== revision;
  return {
    prompt,
    setPrompt,
    state,
    log,
    stale,
    merging,
    running: state.status === "running",
    announcement,
    generate,
    stop,
    merge,
    discard,
    copyLog,
  };
}
