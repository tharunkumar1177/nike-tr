/**
 * The AI explanation panel docked below the canvas: shows an explanation of a
 * rules check violation or a simulation failure as the model writes it, and
 * lets the user stop, copy, or ask again.
 */
import { useEffect, useRef } from "react";
import { type ExplainState, aiErrorAction } from "../ai";
import { RemoveIcon } from "./icons";

/** How close to the bottom, in CSS pixels, still counts as following along. */
const FOLLOW_SLACK_PX = 16;

interface AiExplainPanelProps {
  explain: ExplainState;
  /** Read by screen readers when an explanation starts or ends. */
  announcement: string;
  onStop: () => void;
  onCopy: () => void;
  onRetry: () => void;
  onOpenSettings: () => void;
  onClose: () => void;
}

/** The explanation panel. */
export function AiExplainPanel({
  explain,
  announcement,
  onStop,
  onCopy,
  onRetry,
  onOpenSettings,
  onClose,
}: AiExplainPanelProps) {
  const textRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const streaming = explain.status === "streaming";
  const title = `Explain: ${explain.label}`;

  useEffect(() => {
    const text = textRef.current;
    if (explain.text === "") {
      followRef.current = true;
    }
    if (text && followRef.current) {
      text.scrollTop = text.scrollHeight;
    }
  }, [explain.text]);

  const onScroll = () => {
    const text = textRef.current;
    if (text) {
      const below = text.scrollHeight - text.scrollTop - text.clientHeight;
      followRef.current = below <= FOLLOW_SLACK_PX;
    }
  };

  const action = explain.error ? aiErrorAction(explain.error) : null;
  const placeholder = streaming ? "Waiting for the model..." : "";
  const shown = explain.text || placeholder;
  return (
    <section className="erc-panel" aria-label="AI explanation">
      <header className="erc-panel__header">
        <h2 className="erc-panel__title ai-explain__title" title={title}>
          {title}
        </h2>
        <div className="erc-panel__actions">
          {streaming ? (
            <button type="button" className="button" onClick={onStop}>
              Stop
            </button>
          ) : (
            <button type="button" className="button" onClick={onRetry}>
              Ask Again
            </button>
          )}
          <button
            type="button"
            className="button"
            disabled={explain.text.length === 0}
            onClick={onCopy}
          >
            Copy
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="Close AI explanation"
            onClick={onClose}
          >
            <RemoveIcon />
          </button>
        </div>
      </header>
      {explain.status === "cancelled" && (
        <p className="sim-panel__notice sim-panel__notice--info" role="status">
          Explanation stopped.
        </p>
      )}
      {explain.error && (
        <div className="sim-panel__notice ai-explain__error" role="alert">
          <span className="form__error">{explain.error.message}</span>
          {explain.error.detail && (
            <span className="erc-row__detail">{explain.error.detail}</span>
          )}
          {action === "settings" && (
            <button type="button" className="button" onClick={onOpenSettings}>
              AI Settings
            </button>
          )}
        </div>
      )}
      <div
        ref={textRef}
        className="erc-panel__content ai-explain__text"
        role="document"
        aria-label="Explanation"
        aria-busy={streaming}
        tabIndex={0}
        onScroll={onScroll}
      >
        {shown}
      </div>
      <div className="visually-hidden" aria-live="polite">
        {announcement}
      </div>
    </section>
  );
}
