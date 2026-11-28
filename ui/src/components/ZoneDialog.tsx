/**
 * The Zone Properties dialog: the net, layer, name, and priority of a copper
 * zone, how it joins pads of its net, its clearance, minimum width, and
 * thermal relief sizes in millimeters, or that it is a keepout area. Opens
 * on a new outline to add the zone, or on a placed zone to edit it, as one
 * undo step either way.
 */
import { type FormEvent, useId, useState } from "react";
import type { BoardZone } from "../bindings/BoardZone";
import type { ZoneConnection } from "../bindings/ZoneConnection";
import type { ZoneProperties } from "../bindings/ZoneProperties";
import type { ErrorReport } from "../ipc";
import {
  type ZoneFieldKey,
  type ZoneFields,
  readZoneFields,
  sameZoneProperties,
  zoneFields,
  zoneProperties,
} from "../zone";
import { Modal } from "./Modal";

const KEEPOUT_HINT = "Keepout areas are never filled.";

/** The pad connection choices, in KiCad's order. */
const CONNECTIONS: { value: ZoneConnection; label: string }[] = [
  { value: "thermal", label: "Thermal reliefs" },
  {
    value: "thermalThroughHoleOnly",
    label: "Thermal reliefs for through-hole pads",
  },
  { value: "solid", label: "Solid" },
  { value: "none", label: "Not connected" },
];

/** The millimeter fields: their key and label. */
const LENGTHS: { key: ZoneFieldKey; label: string }[] = [
  { key: "clearance", label: "Clearance (mm)" },
  { key: "minThickness", label: "Minimum width (mm)" },
  { key: "thermalGap", label: "Thermal relief gap (mm)" },
  { key: "thermalSpoke", label: "Thermal spoke width (mm)" },
];

/** The on-screen keyboard each typed field asks for. */
const INPUT_MODES: Record<ZoneFieldKey, "text" | "numeric" | "decimal"> = {
  name: "text",
  priority: "numeric",
  clearance: "decimal",
  minThickness: "decimal",
  thermalGap: "decimal",
  thermalSpoke: "decimal",
};

interface ZoneDialogProps {
  /** The zone to edit, or `null` to add one. */
  zone: BoardZone | null;
  /** The layer a new zone goes on. */
  layer: string;
  /** The net a new zone pours, if any. */
  net: string | null;
  /** The board's copper layers, top to bottom. */
  layers: string[];
  /** The board's nets, sorted. */
  nets: string[];
  /** Resolves to `null` on success, or the error to show in the dialog. */
  onApply: (zone: ZoneProperties) => Promise<ErrorReport | null>;
  onCancel: () => void;
}

/** The Zone Properties dialog for a new or a placed zone. */
export function ZoneDialog({
  zone,
  layer,
  net,
  layers,
  nets,
  onApply,
  onCancel,
}: ZoneDialogProps) {
  const idPrefix = useId();
  const [fields, setFields] = useState<ZoneFields>(() =>
    zoneFields(zone, layer, net),
  );
  const [error, setError] = useState<ErrorReport | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const read = readZoneFields(fields);
  const changed =
    read.zone !== null &&
    (zone === null || !sameZoneProperties(read.zone, zoneProperties(zone)));
  const netChoices =
    fields.net !== "" && !nets.includes(fields.net)
      ? [fields.net, ...nets]
      : nets;

  /** Replaces some fields and clears the last apply error. */
  const update = (patch: Partial<ZoneFields>) => {
    setFields({ ...fields, ...patch });
    setError(null);
  };

  /** Replaces one typed field and clears the last apply error. */
  const setText = (key: ZoneFieldKey, value: string) => {
    const next = { ...fields };
    next[key] = value;
    setFields(next);
    setError(null);
  };

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (read.zone === null || !changed || submitting) {
      return;
    }
    setSubmitting(true);
    const failure = await onApply(read.zone);
    if (failure) {
      setError(failure);
      setSubmitting(false);
    }
  };

  /** A labelled text input with its validation message. */
  const textInput = (key: ZoneFieldKey, label: string, disabled: boolean) => {
    const id = `${idPrefix}-${key}`;
    const message = read.messages[key];
    return (
      <div key={key} className="field field--inline field--wide-label">
        <label className="field__label" htmlFor={id}>
          {label}
        </label>
        <div className="field">
          <input
            id={id}
            className="input"
            value={fields[key]}
            inputMode={INPUT_MODES[key]}
            spellCheck={false}
            autoComplete="off"
            disabled={disabled}
            aria-invalid={message ? true : undefined}
            aria-describedby={message ? `${id}-error` : undefined}
            onChange={(event) => setText(key, event.target.value)}
          />
          {message && (
            <span id={`${id}-error`} className="form__error">
              {message}
            </span>
          )}
        </div>
      </div>
    );
  };

  const copper = !fields.keepout;
  return (
    <Modal
      title={zone === null ? "Add Zone" : "Zone Properties"}
      onDismiss={onCancel}
    >
      <form
        className="form"
        onSubmit={(event) => void submit(event)}
        noValidate
      >
        <fieldset className="form__section">
          <legend className="form__legend">Zone</legend>
          <div className="field field--inline field--wide-label">
            <label className="field__label" htmlFor={`${idPrefix}-layer`}>
              Layer
            </label>
            <select
              id={`${idPrefix}-layer`}
              className="input"
              value={fields.layer}
              data-autofocus
              onChange={(event) => update({ layer: event.target.value })}
            >
              {layers.map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </select>
          </div>
          <div className="field field--inline field--wide-label">
            <label className="field__label" htmlFor={`${idPrefix}-net`}>
              Net
            </label>
            <select
              id={`${idPrefix}-net`}
              className="input"
              value={copper ? fields.net : ""}
              disabled={!copper}
              onChange={(event) => update({ net: event.target.value })}
            >
              <option value="">No net</option>
              {netChoices.map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </select>
          </div>
          {textInput("name", "Name", false)}
          {textInput("priority", "Priority", !copper)}
          <label className="board-update__option">
            <input
              type="checkbox"
              checked={fields.keepout}
              onChange={(event) => update({ keepout: event.target.checked })}
            />
            Keepout area: keeps out tracks, vias, pads, and copper pours
          </label>
          {!copper && <p className="modal__detail">{KEEPOUT_HINT}</p>}
        </fieldset>
        <fieldset className="form__section" disabled={!copper}>
          <legend className="form__legend">Pad connections</legend>
          {CONNECTIONS.map(({ value, label }) => (
            <label key={value} className="board-update__option">
              <input
                type="radio"
                name={`${idPrefix}-connection`}
                checked={fields.connection === value}
                onChange={() => update({ connection: value })}
              />
              {label}
            </label>
          ))}
        </fieldset>
        <fieldset className="form__section">
          <legend className="form__legend">Sizes</legend>
          {LENGTHS.map(({ key, label }) => textInput(key, label, !copper))}
        </fieldset>
        {error && (
          <div role="alert">
            <p className="form__error">{error.message}</p>
            {error.detail && <p className="modal__detail">{error.detail}</p>}
          </div>
        )}
        <div className="modal__actions">
          <button
            type="submit"
            className="button button--primary"
            disabled={read.zone === null || !changed || submitting}
          >
            {zone === null ? "Add" : "Apply"}
          </button>
          <button type="button" className="button" onClick={onCancel}>
            Cancel
          </button>
        </div>
      </form>
    </Modal>
  );
}
