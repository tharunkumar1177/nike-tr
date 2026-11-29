/**
 * Asks before project data first goes to an AI endpoint: names the endpoint
 * and what is sent, and records the user's consent for that endpoint.
 */
import { useState } from "react";
import { type ErrorReport, recordAiConsent, toErrorReport } from "../ipc";
import { Modal } from "./Modal";

const WHAT_IS_SENT =
  "Tron will send this project's parts, nets, and ERC and DRC results to:";
const KEY_NOTE =
  "Your API key is only used to sign in to this endpoint. You are asked once for each endpoint.";

interface AiConsentDialogProps {
  /** The endpoint that would receive the project data. */
  endpoint: string;
  /** The consent is recorded; the request may go ahead. */
  onAllowed: () => void;
  onCancel: () => void;
}

/** The consent dialog shown before the first project request to an endpoint. */
export function AiConsentDialog({
  endpoint,
  onAllowed,
  onCancel,
}: AiConsentDialogProps) {
  const [recording, setRecording] = useState(false);
  const [error, setError] = useState<ErrorReport | null>(null);

  const allow = () => {
    setRecording(true);
    setError(null);
    recordAiConsent().then(onAllowed, (failure: unknown) => {
      setRecording(false);
      setError(toErrorReport(failure));
    });
  };

  return (
    <Modal
      title="Share Project Data?"
      onDismiss={recording ? () => undefined : onCancel}
    >
      <p className="modal__message">{WHAT_IS_SENT}</p>
      <p className="modal__message ai-endpoint">{endpoint}</p>
      <p className="modal__detail">{KEY_NOTE}</p>
      {error && (
        <div role="alert">
          <p className="form__error">{error.message}</p>
          {error.detail && <p className="modal__detail">{error.detail}</p>}
        </div>
      )}
      <div className="modal__actions">
        <button
          type="button"
          className="button"
          disabled={recording}
          onClick={onCancel}
        >
          Cancel
        </button>
        <button
          type="button"
          className="button button--primary"
          disabled={recording}
          data-autofocus
          onClick={allow}
        >
          Allow and Continue
        </button>
      </div>
    </Modal>
  );
}
