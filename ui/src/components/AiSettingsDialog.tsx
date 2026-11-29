/**
 * The AI Settings dialog: the OpenAI-compatible endpoint and model, how many
 * attempts circuit generation makes, the API key kept in the system
 * credential store, and a connection test that lists the endpoint's models
 * without sending project data.
 */
import { type FormEvent, useEffect, useId, useRef, useState } from "react";
import {
  AI_ENDPOINT_PRESETS,
  MAX_GENERATION_ATTEMPTS,
  MIN_GENERATION_ATTEMPTS,
  parseGenerationAttempts,
} from "../ai";
import type { AiSettings } from "../bindings/AiSettings";
import {
  type ErrorReport,
  cancelAiRequest,
  clearAiKey,
  editAiSettings,
  getAiSettings,
  setAiKey,
  testAiConnection,
  toErrorReport,
} from "../ipc";
import { Modal } from "./Modal";

const ENDPOINT_HINT =
  "An OpenAI-compatible URL. It must use HTTPS unless the server runs on this computer.";
const PRIVACY_NOTE =
  "Design reviews, explanations, and circuit generation send the project's parts, nets, and ERC and DRC results to this endpoint, and generation also sends your circuit description. The key stays in the system credential store.";
const NO_KEY_HINT = "Local servers such as Ollama and LM Studio need no key.";
const ATTEMPTS_HINT =
  "How many times circuit generation retries after a failure, from 1 to 10.";
const ATTEMPTS_ERROR = "Enter a number from 1 to 10.";

/** Which action is waiting for the core. */
type Pending = "save" | "key" | "test";

/** An error message with its optional detail, announced as an alert. */
function ErrorMessage({ error }: { error: ErrorReport }) {
  return (
    <div role="alert">
      <p className="form__error">{error.message}</p>
      {error.detail && <p className="modal__detail">{error.detail}</p>}
    </div>
  );
}

interface AiSettingsDialogProps {
  onClose: () => void;
}

/** Edits the AI assistant's endpoint, model, and API key. */
export function AiSettingsDialog({ onClose }: AiSettingsDialogProps) {
  const endpointId = useId();
  const modelId = useId();
  const modelsId = useId();
  const keyId = useId();
  const attemptsId = useId();
  const attemptsHintId = useId();
  const [saved, setSaved] = useState<AiSettings | null>(null);
  const [loadError, setLoadError] = useState<ErrorReport | null>(null);
  const [endpoint, setEndpoint] = useState("");
  const [model, setModel] = useState("");
  const [attempts, setAttempts] = useState("");
  const [key, setKey] = useState("");
  const [models, setModels] = useState<string[] | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  const [error, setError] = useState<ErrorReport | null>(null);
  const [status, setStatus] = useState("");
  const testingRef = useRef(false);

  useEffect(() => {
    let current = true;
    getAiSettings().then(
      (settings) => {
        if (current) {
          setSaved(settings);
          setEndpoint(settings.endpoint);
          setModel(settings.model);
          setAttempts(String(settings.generationRetries));
        }
      },
      (failure: unknown) => {
        if (current) {
          setLoadError(toErrorReport(failure));
        }
      },
    );
    return () => {
      current = false;
    };
  }, []);

  useEffect(() => {
    return () => {
      // A connection test left running would hold the one AI request slot.
      if (testingRef.current) {
        cancelAiRequest().catch(() => undefined);
      }
    };
  }, []);

  const attemptsValue = parseGenerationAttempts(attempts);
  const generationRetries = attemptsValue ?? saved?.generationRetries ?? 0;
  const dirty =
    saved === null ||
    endpoint.trim() !== saved.endpoint ||
    model.trim() !== saved.model ||
    generationRetries !== saved.generationRetries;

  /** Shows the settings as the core saved them. */
  const adopt = (settings: AiSettings) => {
    setSaved(settings);
    setEndpoint(settings.endpoint);
    setModel(settings.model);
    setAttempts(String(settings.generationRetries));
  };

  /** Saves the endpoint, model, and generation attempts when they changed. */
  const saveSettings = async (): Promise<AiSettings> => {
    if (!dirty && saved !== null) {
      return saved;
    }
    const settings = await editAiSettings({
      endpoint: endpoint.trim(),
      model: model.trim(),
      generationRetries,
    });
    adopt(settings);
    return settings;
  };

  /** Runs `action`, showing its error and keeping the dialog busy meanwhile. */
  const run = (kind: Pending, action: () => Promise<void>) => {
    setPending(kind);
    setError(null);
    setStatus("");
    action()
      .catch((failure: unknown) => setError(toErrorReport(failure)))
      .finally(() => setPending(null));
  };

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    run("save", async () => {
      await saveSettings();
      onClose();
    });
  };

  const saveKey = () => {
    run("key", async () => {
      await saveSettings();
      adopt(await setAiKey(key));
      setKey("");
      setStatus("The API key is saved.");
    });
  };

  const clearKey = () => {
    run("key", async () => {
      adopt(await clearAiKey());
      setStatus("The API key is deleted.");
    });
  };

  const test = () => {
    run("test", async () => {
      await saveSettings();
      testingRef.current = true;
      try {
        const listed = await testAiConnection();
        setModels(listed);
        const noun = listed.length === 1 ? "model" : "models";
        setStatus(`Connected. The server lists ${listed.length} ${noun}.`);
      } finally {
        testingRef.current = false;
      }
    });
  };

  if (loadError) {
    return (
      <Modal title="AI Settings" onDismiss={onClose}>
        <ErrorMessage error={loadError} />
        <div className="modal__actions">
          <button type="button" className="button" onClick={onClose}>
            Close
          </button>
        </div>
      </Modal>
    );
  }

  const busy = saved === null || pending !== null;
  const attemptsInvalid = saved !== null && attemptsValue === null;
  const hasEndpoint = endpoint.trim().length > 0;
  const keySaved = saved !== null && saved.hasKey && !dirty;
  let consentNote = "";
  if (saved !== null && !dirty && saved.endpoint !== "") {
    consentNote = saved.consented
      ? "You allowed sending project data to this endpoint."
      : "You are asked before project data first goes to this endpoint.";
  }

  return (
    <Modal title="AI Settings" onDismiss={onClose}>
      <form className="form" onSubmit={submit} noValidate aria-busy={busy}>
        <fieldset className="form__section" disabled={busy}>
          <legend className="form__legend">Endpoint</legend>
          <div className="field">
            <label className="field__label" htmlFor={endpointId}>
              Endpoint URL
            </label>
            <input
              id={endpointId}
              className="input ai-endpoint"
              value={endpoint}
              placeholder="https://api.openai.com/v1"
              spellCheck={false}
              autoComplete="off"
              data-autofocus
              onChange={(event) => setEndpoint(event.target.value)}
            />
            <p className="field__hint">{ENDPOINT_HINT}</p>
            <div className="ai-settings__presets">
              {AI_ENDPOINT_PRESETS.map((preset) => (
                <button
                  key={preset.endpoint}
                  type="button"
                  className="button"
                  onClick={() => setEndpoint(preset.endpoint)}
                >
                  {preset.label}
                </button>
              ))}
            </div>
          </div>
          <div className="field">
            <label className="field__label" htmlFor={modelId}>
              Model
            </label>
            <input
              id={modelId}
              className="input"
              value={model}
              placeholder="gpt-4o-mini"
              spellCheck={false}
              autoComplete="off"
              list={models === null ? undefined : modelsId}
              onChange={(event) => setModel(event.target.value)}
            />
            {models !== null && (
              <datalist id={modelsId}>
                {models.map((name) => (
                  <option key={name} value={name} />
                ))}
              </datalist>
            )}
          </div>
        </fieldset>
        <fieldset className="form__section" disabled={busy}>
          <legend className="form__legend">Circuit generation</legend>
          <div className="field">
            <label className="field__label" htmlFor={attemptsId}>
              Generation attempts
            </label>
            <input
              id={attemptsId}
              className="input ai-settings__attempts"
              type="number"
              inputMode="numeric"
              min={MIN_GENERATION_ATTEMPTS}
              max={MAX_GENERATION_ATTEMPTS}
              step={1}
              value={attempts}
              aria-invalid={attemptsInvalid}
              aria-describedby={attemptsHintId}
              onChange={(event) => setAttempts(event.target.value)}
            />
            <p id={attemptsHintId} className="field__hint">
              {ATTEMPTS_HINT}
            </p>
            {attemptsInvalid && (
              <p className="form__error" role="alert">
                {ATTEMPTS_ERROR}
              </p>
            )}
          </div>
        </fieldset>
        <fieldset className="form__section" disabled={busy}>
          <legend className="form__legend">API key</legend>
          <div className="field">
            <label className="field__label" htmlFor={keyId}>
              {keySaved ? "Replace API key" : "API key"}
            </label>
            <div className="field__row">
              <input
                id={keyId}
                className="input"
                type="password"
                value={key}
                spellCheck={false}
                autoComplete="off"
                onChange={(event) => setKey(event.target.value)}
              />
              <button
                type="button"
                className="button"
                disabled={!hasEndpoint || key.trim().length === 0}
                onClick={saveKey}
              >
                Save Key
              </button>
            </div>
            {keySaved ? (
              <div className="field__row">
                <p className="field__hint">A key is saved for this endpoint.</p>
                <button type="button" className="button" onClick={clearKey}>
                  Clear Key
                </button>
              </div>
            ) : (
              <p className="field__hint">{NO_KEY_HINT}</p>
            )}
          </div>
        </fieldset>
        <p className="field__hint">{PRIVACY_NOTE}</p>
        {consentNote && <p className="field__hint">{consentNote}</p>}
        <div className="field__row">
          <button
            type="button"
            className="button"
            disabled={busy || !hasEndpoint}
            onClick={test}
          >
            Test Connection
          </button>
          {pending === "test" && (
            <p className="field__hint" role="status">
              Connecting...
            </p>
          )}
        </div>
        {status && (
          <p className="modal__message" role="status">
            {status}
          </p>
        )}
        {error && <ErrorMessage error={error} />}
        <div className="modal__actions">
          <button type="button" className="button" onClick={onClose}>
            Close
          </button>
          <button
            type="submit"
            className="button button--primary"
            disabled={busy || attemptsInvalid}
          >
            Save
          </button>
        </div>
      </form>
    </Modal>
  );
}
