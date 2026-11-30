/**
 * Tests of the Autoroute dialog: a board that can't be routed yet, the run
 * limits and their checks, the run in progress, a finished run with Keep,
 * Discard, and its violations, and the runs that added nothing.
 */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  AUTOROUTE_UNDO_LABEL,
  type AutorouteRun,
  defaultSettingsTexts,
} from "../autoroute";
import type { AutorouteResult } from "../bindings/AutorouteResult";
import type { OutlineGraphic } from "../bindings/OutlineGraphic";
import type { ProjectSnapshot } from "../bindings/ProjectSnapshot";
import { projectSnapshot, resistorFootprint } from "../testData";
import type { Autoroute } from "../useAutoroute";
import { AutorouteDialog } from "./AutorouteDialog";

const OUTLINE: OutlineGraphic[] = [
  {
    uuid: "outline-1",
    geometry: { type: "rect", start: [0, 0], end: [50_000_000, 40_000_000] },
    widthNm: 50_000,
  },
];

const ROUTABLE = projectSnapshot({
  boardOutline: OUTLINE,
  footprints: [resistorFootprint()],
  ratsnest: [
    { net: "GND", from: [19_175_000, 20_000_000], to: [30_000_000, 0] },
  ],
});

const ROUTED = projectSnapshot({
  revision: 2,
  boardOutline: OUTLINE,
  footprints: [resistorFootprint()],
  history: {
    dirty: true,
    canUndo: true,
    canRedo: false,
    undoLabel: AUTOROUTE_UNDO_LABEL,
    redoLabel: null,
  },
});

const RESULT: AutorouteResult = {
  timedOut: false,
  elapsedSeconds: 252,
  tracksAdded: 214,
  viasAdded: 63,
  violations: [
    {
      id: "unconnected-1",
      rule: "unconnected",
      severity: "warning",
      message: "GND is not connected to R1 pad 1",
      position: [19_175_000, 20_000_000],
      layer: "F.Cu",
      uuids: [],
    },
  ],
};

/** The hook's state for a run that is `run`, with spies for its actions. */
function autorouteState(
  run: AutorouteRun,
  overrides: Partial<Autoroute> = {},
): Autoroute {
  return {
    run,
    running: run.status === "running",
    log: [],
    elapsedSeconds: 0,
    texts: defaultSettingsTexts(8),
    setTexts: vi.fn(),
    cpus: 8,
    announcement: "",
    start: vi.fn(),
    cancel: vi.fn(),
    reset: vi.fn(),
    ...overrides,
  };
}

/** Renders the dialog for `project` with spies for its callbacks. */
function renderDialog(autoroute: Autoroute, project: ProjectSnapshot) {
  const callbacks = {
    onDiscard: vi.fn(),
    onShowViolations: vi.fn(),
    onClose: vi.fn(),
  };
  render(
    <AutorouteDialog autoroute={autoroute} project={project} {...callbacks} />,
  );
  return callbacks;
}

afterEach(cleanup);

describe("AutorouteDialog", () => {
  it("explains why a board without an outline can't be routed", () => {
    const callbacks = renderDialog(
      autorouteState({ status: "idle" }),
      projectSnapshot(),
    );
    expect(screen.getByText(/The board has no outline/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(callbacks.onClose).toHaveBeenCalledOnce();
  });

  it("starts a run with the typed limits", () => {
    const autoroute = autorouteState({ status: "idle" });
    renderDialog(autoroute, ROUTABLE);
    expect(screen.getByText("This computer has 8 CPUs.")).toBeTruthy();
    expect(document.activeElement).toBe(
      screen.getByLabelText("Maximum passes"),
    );
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    expect(autoroute.start).toHaveBeenCalledWith({
      maxPasses: 100,
      maxThreads: 4,
      timeoutMinutes: 10,
    });
  });

  it("refuses limits out of range", () => {
    const texts = { ...defaultSettingsTexts(8), timeoutMinutes: "500" };
    const autoroute = autorouteState({ status: "idle" }, { texts });
    renderDialog(autoroute, ROUTABLE);
    const field = screen.getByLabelText("Time limit (minutes)");
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(
      screen.getByText("Enter a whole number from 1 to 120."),
    ).toBeTruthy();
    const start = screen.getByRole("button", { name: "Start" });
    expect((start as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Threads"), {
      target: { value: "2" },
    });
    expect(autoroute.setTexts).toHaveBeenCalledWith({
      ...texts,
      maxThreads: "2",
    });
  });

  it("shows the running phase and log, and cancels", () => {
    const autoroute = autorouteState(
      { status: "running", phase: "routing", startedMs: 0 },
      { log: ["Resolved 14 of 38 nets"], elapsedSeconds: 151 },
    );
    renderDialog(autoroute, ROUTABLE);
    expect(screen.getByText("Routing · 2:31")).toBeTruthy();
    expect(screen.getByLabelText("Router log").textContent).toBe(
      "Resolved 14 of 38 nets",
    );
    fireEvent.click(screen.getByRole("button", { name: "Cancel Autorouting" }));
    expect(autoroute.cancel).toHaveBeenCalledOnce();
  });

  it("reports a finished run and keeps or discards it", () => {
    const callbacks = renderDialog(
      autorouteState({ status: "done", result: RESULT }),
      ROUTED,
    );
    expect(
      screen.getByText(
        "Added 214 tracks and 63 vias in 4:12. 1 connection still to route.",
      ),
    ).toBeTruthy();
    expect(screen.getByText("GND is not connected to R1 pad 1")).toBeTruthy();
    expect(screen.getByText("Warnings (1)")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show in DRC Panel" }));
    expect(callbacks.onShowViolations).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(callbacks.onDiscard).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Keep" }));
    expect(callbacks.onClose).toHaveBeenCalledOnce();
  });

  it("won't discard once the board changed after the run", () => {
    const edited = {
      ...ROUTED,
      history: { ...ROUTED.history, undoLabel: "Move Footprints" },
    };
    const clean = { ...RESULT, violations: [], timedOut: true };
    renderDialog(autorouteState({ status: "done", result: clean }), edited);
    const discard = screen.getByRole("button", { name: "Discard" });
    expect((discard as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Use Edit > Undo to remove/)).toBeTruthy();
    expect(screen.getByText(/The time limit ran out/)).toBeTruthy();
    expect(screen.getByText("No design rule violations.")).toBeTruthy();
    expect(
      screen.queryByRole("button", { name: "Show in DRC Panel" }),
    ).toBeNull();
  });

  it("says a cancelled or stale run left the board unchanged", () => {
    const autoroute = autorouteState({ status: "cancelled" });
    renderDialog(autoroute, ROUTABLE);
    expect(
      screen.getByText("Autorouting cancelled. The board was not changed."),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Run Again" }));
    expect(autoroute.reset).toHaveBeenCalledOnce();
    cleanup();
    renderDialog(autorouteState({ status: "stale" }), ROUTABLE);
    expect(screen.getByText(/The board changed while/)).toBeTruthy();
  });

  it("shows a failure with the router's log", () => {
    const error = {
      kind: "autorouteFailed" as const,
      message: "The autorouter stopped with an error.",
      detail: "ERROR board.dsn: unexpected token",
    };
    renderDialog(autorouteState({ status: "failed", error }), ROUTABLE);
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain(
      "The autorouter stopped with an error.",
    );
    expect(alert.textContent).toContain("ERROR board.dsn: unexpected token");
  });

  it("reads the hook's announcement to screen readers", () => {
    const autoroute = autorouteState(
      { status: "running", phase: "exporting", startedMs: 0 },
      { announcement: "Autorouting started." },
    );
    renderDialog(autoroute, ROUTABLE);
    expect(screen.getByText("Autorouting started.")).toBeTruthy();
  });
});
