/**
 * Tests of the Fabrication Outputs dialog against a mocked core: the readiness
 * warnings, the export request it sends, the report it shows, and its failures.
 */
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FabricationReadiness } from "../bindings/FabricationReadiness";
import type { FabricationReport } from "../bindings/FabricationReport";
import { FabricationDialog } from "./FabricationDialog";

type Args = Record<string, unknown>;
type Handlers = Record<string, (args: Args) => unknown>;

const FOLDER = "C:\\work\\amp\\fab";

const READY: FabricationReadiness = {
  hasOutline: true,
  drcErrors: 0,
  drcWarnings: 0,
  unannotated: [],
  outsideOutline: [],
  footprints: 2,
};

const REPORT: FabricationReport = {
  directory: FOLDER,
  files: ["amp-F_Cu.gtl", "amp-bom.csv"],
  zip: "amp-fab.zip",
};

/** Every checkbox that adds a layer or file to the package. */
const PACKAGE_CHOICES = [
  "F.Cu",
  "B.Cu",
  "F.Mask",
  "B.Mask",
  "F.Paste",
  "B.Paste",
  "F.Silkscreen",
  "B.Silkscreen",
  "Edge.Cuts",
  "Drill files (plated and non-plated)",
  "Bill of materials (CSV)",
  "Pick and place files (CSV, one per side)",
];

/** Mocks the core with `handlers`; returns every command it received. */
function mockCore(handlers: Handlers) {
  const calls: { cmd: string; args: Args }[] = [];
  mockIPC((cmd, args) => {
    const payload = (args ?? {}) as Args;
    calls.push({ cmd, args: payload });
    const handler = handlers[cmd];
    if (!handler) {
      throw new Error(`unexpected command ${cmd}`);
    }
    return handler(payload);
  });
  return calls;
}

/** Renders the dialog for the two-layer project `amp` in `C:\work\amp`. */
function renderDialog() {
  const onClose = vi.fn();
  render(
    <FabricationDialog
      projectName="amp"
      projectDirectory="C:\work\amp"
      copperLayers={2}
      onClose={onClose}
    />,
  );
  return { onClose };
}

/** The checkbox labeled `name`. */
function checkbox(name: string): HTMLInputElement {
  return screen.getByRole<HTMLInputElement>("checkbox", { name });
}

/** The Export button. */
function exportButton(): HTMLButtonElement {
  return screen.getByRole<HTMLButtonElement>("button", { name: "Export" });
}

/** Waits for the readiness check to finish and Export to turn on. */
async function waitForReady() {
  await waitFor(() => expect(exportButton().disabled).toBe(false));
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("FabricationDialog", () => {
  it("exports the chosen layers into the project's fab folder", async () => {
    const calls = mockCore({
      check_fabrication_readiness: () => READY,
      export_fabrication: () => REPORT,
      open_folder: () => null,
    });
    renderDialog();
    await waitForReady();
    expect(checkbox("F.Cu").checked).toBe(true);
    expect(checkbox("F.Silkscreen").checked).toBe(true);
    expect(checkbox("Bundle as a zip file").checked).toBe(true);
    const folder = screen.getByLabelText<HTMLInputElement>("Output folder");
    expect(folder.value).toBe(FOLDER);
    const hint = `Writes the package to ${FOLDER} and amp-fab.zip`;
    expect(screen.getByText(hint)).toBeTruthy();

    fireEvent.click(checkbox("B.Paste"));
    fireEvent.click(exportButton());

    const summary = `Wrote 2 files and amp-fab.zip to ${FOLDER}.`;
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toBe(summary),
    );
    expect(screen.getByText("amp-fab.zip")).toBeTruthy();
    const request = calls.find((call) => call.cmd === "export_fabrication");
    expect(request?.args).toEqual({
      settings: {
        directory: FOLDER,
        layers: [
          "F.Cu",
          "B.Cu",
          "F.Mask",
          "B.Mask",
          "F.Paste",
          "F.SilkS",
          "B.SilkS",
          "Edge.Cuts",
        ],
        drill: true,
        bom: true,
        placement: true,
        bundle: true,
      },
    });

    fireEvent.click(screen.getByRole("button", { name: "Open Folder" }));
    const opened = () => calls.find((call) => call.cmd === "open_folder");
    await waitFor(() => expect(opened()).toBeDefined());
    expect(opened()?.args).toEqual({ path: FOLDER });
  });

  it("warns about what the board house might reject", async () => {
    mockCore({
      check_fabrication_readiness: () => ({
        ...READY,
        hasOutline: false,
        drcErrors: 2,
        drcWarnings: 1,
        unannotated: ["R?"],
      }),
    });
    renderDialog();
    const drc = "Design rules check found 2 errors and 1 warning.";
    expect(await screen.findByText(drc)).toBeTruthy();
    const outline =
      "The board has no Edge.Cuts outline. The board house cannot cut its shape.";
    expect(screen.getByText(outline)).toBeTruthy();
    expect(screen.getByText("Unannotated footprints: R?")).toBeTruthy();
    expect(exportButton().disabled).toBe(false);
  });

  it("can't export with nothing selected", async () => {
    mockCore({ check_fabrication_readiness: () => READY });
    renderDialog();
    await waitForReady();
    for (const name of PACKAGE_CHOICES) {
      fireEvent.click(checkbox(name));
    }
    expect(exportButton().disabled).toBe(true);
    const hint = "Choose at least one layer or file.";
    expect(screen.getByText(hint)).toBeTruthy();
  });

  it("shows a failed export and keeps the choices", async () => {
    const message = `Could not write to ${FOLDER}.`;
    mockCore({
      check_fabrication_readiness: () => READY,
      export_fabrication: () => {
        throw Object.assign(new Error(message), {
          kind: "io",
          detail: "Access is denied.",
        });
      },
    });
    renderDialog();
    await waitForReady();
    fireEvent.click(exportButton());
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(message);
    expect(alert.textContent).toContain("Access is denied.");
    expect(exportButton().disabled).toBe(false);
    expect(checkbox("F.Cu").checked).toBe(true);
  });

  it("retries a failed check", async () => {
    let attempts = 0;
    mockCore({
      check_fabrication_readiness: () => {
        attempts += 1;
        if (attempts === 1) {
          throw Object.assign(new Error("No project is open."), {
            kind: "noProject",
          });
        }
        return READY;
      },
    });
    renderDialog();
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("No project is open.");
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitForReady();
    expect(attempts).toBe(2);
  });
});
