/**
 * The Fabrication Outputs dialog: checks the board for what a board house might
 * reject, lets the user pick the Gerber layers and files to write and the output
 * folder, writes the package, and lists what it wrote.
 */
import { open } from "@tauri-apps/plugin-dialog";
import {
  type FormEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import type { FabricationReadiness } from "../bindings/FabricationReadiness";
import type { FabricationReport } from "../bindings/FabricationReport";
import {
  defaultOutputFolder,
  exportSummary,
  fabricationLayers,
  outputHint,
  readinessWarnings,
} from "../fabrication";
import {
  type ErrorReport,
  checkFabricationReadiness,
  exportFabrication,
  openFolder,
  toErrorReport,
} from "../ipc";
import { Modal } from "./Modal";

type CheckState =
  | { status: "checking" }
  | { status: "ready"; readiness: FabricationReadiness }
  | { status: "failed"; error: ErrorReport };

type ExportState =
  | { status: "idle" }
  | { status: "exporting" }
  | { status: "failed"; error: ErrorReport };

const CHECKING = "Checking the board...";
const EXPORTING = "Exporting fabrication package...";
const READY = "The board is ready to export.";

/** An error message with its optional detail, announced as an alert. */
function ErrorMessage({ error }: { error: ErrorReport }) {
  return (
    <div role="alert">
      <p className="form__error">{error.message}</p>
      {error.detail && <p className="modal__detail">{error.detail}</p>}
    </div>
  );
}

interface FileChoices {
  drill: boolean;
  bom: boolean;
  placement: boolean;
  bundle: boolean;
}

const ALL_FILES: FileChoices = {
  drill: true,
  bom: true,
  placement: true,
  bundle: true,
};

const FILE_LABELS: { key: keyof FileChoices; label: string }[] = [
  { key: "drill", label: "Drill files (plated and non-plated)" },
  { key: "bom", label: "Bill of materials (CSV)" },
  { key: "placement", label: "Pick and place files (CSV, one per side)" },
];

interface FabricationDialogProps {
  /** The open project's name, which names every file. */
  projectName: string;
  /** The open project's folder; the package goes in its `fab` folder by default. */
  projectDirectory: string;
  copperLayers: number;
  onClose: () => void;
}

/** Checks the board, then exports the fabrication package the user chooses. */
export function FabricationDialog({
  projectName,
  projectDirectory,
  copperLayers,
  onClose,
}: FabricationDialogProps) {
  const folderId = useId();
  const layers = fabricationLayers(copperLayers);
  const [check, setCheck] = useState<CheckState>({ status: "checking" });
  const [exportState, setExportState] = useState<ExportState>({
    status: "idle",
  });
  const [report, setReport] = useState<FabricationReport | null>(null);
  const [openError, setOpenError] = useState<ErrorReport | null>(null);
  const [selected, setSelected] = useState<string[]>(() =>
    layers.map((layer) => layer.name),
  );
  const [files, setFiles] = useState(ALL_FILES);
  const [folder, setFolder] = useState(() =>
    defaultOutputFolder(projectDirectory),
  );
  const [browseError, setBrowseError] = useState<ErrorReport | null>(null);
  const [announcement, setAnnouncement] = useState(CHECKING);
  const ticketRef = useRef(0);

  /** Runs the readiness check; replies to an older request are dropped. */
  const runCheck = useCallback(() => {
    const ticket = ++ticketRef.current;
    setCheck({ status: "checking" });
    setAnnouncement(CHECKING);
    checkFabricationReadiness().then(
      (readiness) => {
        if (ticket === ticketRef.current) {
          setCheck({ status: "ready", readiness });
          const count = readinessWarnings(readiness).length;
          const noun = count === 1 ? "warning" : "warnings";
          setAnnouncement(
            count === 0 ? READY : `The board has ${count} ${noun}.`,
          );
        }
      },
      (failure: unknown) => {
        if (ticket === ticketRef.current) {
          setCheck({ status: "failed", error: toErrorReport(failure) });
          setAnnouncement("");
        }
      },
    );
  }, []);

  useEffect(() => {
    runCheck();
    return () => {
      ticketRef.current += 1;
    };
  }, [runCheck]);

  const exporting = exportState.status === "exporting";
  const nothingSelected =
    selected.length === 0 && !files.drill && !files.bom && !files.placement;
  const canExport =
    check.status === "ready" &&
    !exporting &&
    folder.length > 0 &&
    !nothingSelected;

  /** Turns the layer `name` on or off, keeping the stack order. */
  const toggleLayer = (name: string, on: boolean) => {
    const next = new Set(selected);
    if (on) {
      next.add(name);
    } else {
      next.delete(name);
    }
    setSelected(
      layers.map((layer) => layer.name).filter((layer) => next.has(layer)),
    );
  };

  const browse = async () => {
    try {
      const picked = await open({
        directory: true,
        title: "Choose Output Folder",
        ...(folder ? { defaultPath: folder } : {}),
      });
      if (typeof picked === "string") {
        setFolder(picked);
        setBrowseError(null);
      }
    } catch (failure) {
      setBrowseError(toErrorReport(failure));
    }
  };

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!canExport) {
      return;
    }
    const ticket = ++ticketRef.current;
    setExportState({ status: "exporting" });
    setAnnouncement(EXPORTING);
    exportFabrication({ directory: folder, layers: selected, ...files }).then(
      (written) => {
        if (ticket === ticketRef.current) {
          setReport(written);
          setAnnouncement(exportSummary(written));
        }
      },
      (failure: unknown) => {
        if (ticket === ticketRef.current) {
          setExportState({ status: "failed", error: toErrorReport(failure) });
          setAnnouncement("");
        }
      },
    );
  };

  const reveal = (directory: string) => {
    setOpenError(null);
    openFolder(directory).catch((failure: unknown) =>
      setOpenError(toErrorReport(failure)),
    );
  };

  const closeButton = (
    <button type="button" className="button" onClick={onClose}>
      Close
    </button>
  );

  let content: ReactNode;
  if (report) {
    const written = report.zip ? [...report.files, report.zip] : report.files;
    content = (
      <>
        <p className="modal__message" role="status">
          {exportSummary(report)}
        </p>
        <ul className="board-update__rows fabrication__files">
          {written.map((name) => (
            <li key={name} className="board-update__row">
              {name}
            </li>
          ))}
        </ul>
        {openError && <ErrorMessage error={openError} />}
        <div className="modal__actions">
          {closeButton}
          <button
            type="button"
            className="button button--primary"
            onClick={() => reveal(report.directory)}
          >
            Open Folder
          </button>
        </div>
      </>
    );
  } else if (check.status === "failed") {
    content = (
      <>
        <ErrorMessage error={check.error} />
        <div className="modal__actions">
          {closeButton}
          <button
            type="button"
            className="button button--primary"
            onClick={runCheck}
          >
            Retry
          </button>
        </div>
      </>
    );
  } else {
    const warnings =
      check.status === "ready" ? readinessWarnings(check.readiness) : [];
    content = (
      <form className="form" onSubmit={submit} noValidate aria-busy={exporting}>
        {check.status === "checking" && (
          <p className="modal__message" role="status">
            {CHECKING}
          </p>
        )}
        {warnings.map((warning) => (
          <p key={warning} className="field__hint field__hint--warning">
            {warning}
          </p>
        ))}
        <fieldset className="form__section" disabled={exporting}>
          <legend className="form__legend">Gerber layers</legend>
          <div className="fabrication__layers">
            {layers.map((layer, index) => (
              <label key={layer.name} className="board-update__option">
                <input
                  type="checkbox"
                  checked={selected.includes(layer.name)}
                  data-autofocus={index === 0 ? true : undefined}
                  onChange={(event) =>
                    toggleLayer(layer.name, event.target.checked)
                  }
                />
                {layer.label}
              </label>
            ))}
          </div>
        </fieldset>
        <fieldset className="form__section" disabled={exporting}>
          <legend className="form__legend">Files</legend>
          {FILE_LABELS.map(({ key, label }) => (
            <label key={key} className="board-update__option">
              <input
                type="checkbox"
                checked={files[key]}
                onChange={(event) =>
                  setFiles({ ...files, [key]: event.target.checked })
                }
              />
              {label}
            </label>
          ))}
        </fieldset>
        <fieldset className="form__section" disabled={exporting}>
          <legend className="form__legend">Output</legend>
          <div className="field">
            <label className="field__label" htmlFor={folderId}>
              Output folder
            </label>
            <div className="field__row">
              <input
                id={folderId}
                className="input"
                value={folder}
                placeholder="Choose a folder"
                readOnly
              />
              <button
                type="button"
                className="button"
                onClick={() => void browse()}
              >
                Browse...
              </button>
            </div>
          </div>
          <label className="board-update__option">
            <input
              type="checkbox"
              checked={files.bundle}
              onChange={(event) =>
                setFiles({ ...files, bundle: event.target.checked })
              }
            />
            Bundle as a zip file
          </label>
          {folder && (
            <p className="field__hint">
              {outputHint(folder, projectName, files.bundle)}
            </p>
          )}
        </fieldset>
        {nothingSelected && (
          <p className="field__hint field__hint--warning">
            Choose at least one layer or file.
          </p>
        )}
        {browseError && <ErrorMessage error={browseError} />}
        {exportState.status === "failed" && (
          <ErrorMessage error={exportState.error} />
        )}
        {exporting && (
          <p className="modal__message" role="status">
            {EXPORTING}
          </p>
        )}
        <div className="modal__actions">
          <button type="button" className="button" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            className="button button--primary"
            disabled={!canExport}
          >
            Export
          </button>
        </div>
      </form>
    );
  }

  return (
    <Modal title="Fabrication Outputs" onDismiss={onClose}>
      {content}
      <div className="visually-hidden" aria-live="polite">
        {announcement}
      </div>
    </Modal>
  );
}
