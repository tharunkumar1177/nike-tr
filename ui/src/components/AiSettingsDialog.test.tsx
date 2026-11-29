/**
 * Tests of the AI Settings and consent dialogs against a mocked core: what
 * they load and save, the key and connection test, and their failures.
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
import type { AiSettings } from "../bindings/AiSettings";
import { AiConsentDialog } from "./AiConsentDialog";
import { AiSettingsDialog } from "./AiSettingsDialog";

type Args = Record<string, unknown>;
type Handlers = Record<string, (args: Args) => unknown>;

const ENDPOINT = "http://localhost:11434/v1";

const UNSET: AiSettings = {
  endpoint: "",
  model: "",
  hasKey: false,
  consented: false,
  generationRetries: 3,
};

const LOCAL: AiSettings = {
  endpoint: ENDPOINT,
  model: "llama3.2",
  hasKey: false,
  consented: false,
  generationRetries: 3,
};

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

/** An error as the core reports it. */
function coreError(kind: string, message: string) {
  return Object.assign(new Error(message), { kind, detail: null });
}

/** The text field labeled `name`. */
function field(name: string): HTMLInputElement {
  return screen.getByLabelText<HTMLInputElement>(name);
}

/** The button named `name`. */
function button(name: string): HTMLButtonElement {
  return screen.getByRole<HTMLButtonElement>("button", { name });
}

/** Waits for the dialog to load the saved settings. */
async function waitForLoad() {
  await waitFor(() => expect(button("Save").disabled).toBe(false));
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("AiSettingsDialog", () => {
  it("saves the trimmed endpoint and model, then closes", async () => {
    const calls = mockCore({
      get_ai_settings: () => UNSET,
      edit_ai_settings: () => LOCAL,
    });
    const onClose = vi.fn();
    render(<AiSettingsDialog onClose={onClose} />);
    await waitForLoad();
    fireEvent.click(button("Use Ollama"));
    expect(field("Endpoint URL").value).toBe(ENDPOINT);
    fireEvent.change(field("Model"), { target: { value: " llama3.2 " } });
    fireEvent.click(button("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const edit = calls.find((call) => call.cmd === "edit_ai_settings");
    expect(edit?.args).toEqual({
      settings: { endpoint: ENDPOINT, model: "llama3.2", generationRetries: 3 },
    });
  });

  it("saves the attempts and refuses a number out of range", async () => {
    const calls = mockCore({
      get_ai_settings: () => LOCAL,
      edit_ai_settings: () => ({ ...LOCAL, generationRetries: 5 }),
    });
    const onClose = vi.fn();
    render(<AiSettingsDialog onClose={onClose} />);
    await waitForLoad();
    const attempts = field("Generation attempts");
    expect(attempts.value).toBe("3");
    fireEvent.change(attempts, { target: { value: "11" } });
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toBe("Enter a number from 1 to 10.");
    expect(button("Save").disabled).toBe(true);
    fireEvent.change(attempts, { target: { value: "5" } });
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(button("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const edit = calls.find((call) => call.cmd === "edit_ai_settings");
    expect(edit?.args).toEqual({
      settings: { endpoint: ENDPOINT, model: "llama3.2", generationRetries: 5 },
    });
  });

  it("keeps the dialog open and shows a refused endpoint", async () => {
    const message = "Use https:// for an endpoint on another computer.";
    mockCore({
      get_ai_settings: () => UNSET,
      edit_ai_settings: () => {
        throw coreError("invalidEdit", message);
      },
    });
    const onClose = vi.fn();
    render(<AiSettingsDialog onClose={onClose} />);
    await waitForLoad();
    const endpoint = { target: { value: "http://example.com/v1" } };
    fireEvent.change(field("Endpoint URL"), endpoint);
    fireEvent.click(button("Save"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(message);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("saves and clears the key without showing it again", async () => {
    const calls = mockCore({
      get_ai_settings: () => LOCAL,
      set_ai_key: () => ({ ...LOCAL, hasKey: true }),
      clear_ai_key: () => LOCAL,
    });
    render(<AiSettingsDialog onClose={vi.fn()} />);
    await waitForLoad();
    fireEvent.change(field("API key"), { target: { value: "sk-local" } });
    fireEvent.click(button("Save Key"));
    const saved = "A key is saved for this endpoint.";
    expect(await screen.findByText(saved)).toBeTruthy();
    expect(field("Replace API key").value).toBe("");
    const set = calls.find((call) => call.cmd === "set_ai_key");
    expect(set?.args).toEqual({ key: "sk-local" });
    expect(calls.some((call) => call.cmd === "edit_ai_settings")).toBe(false);

    fireEvent.click(button("Clear Key"));
    expect(await screen.findByText("The API key is deleted.")).toBeTruthy();
    expect(screen.queryByText(saved)).toBeNull();
  });

  it("tests the connection and offers the listed models", async () => {
    mockCore({
      get_ai_settings: () => LOCAL,
      test_ai_connection: () => ["llama3.2", "qwen2.5"],
    });
    render(<AiSettingsDialog onClose={vi.fn()} />);
    await waitForLoad();
    fireEvent.click(button("Test Connection"));
    const status = "Connected. The server lists 2 models.";
    expect(await screen.findByText(status)).toBeTruthy();
    const options = document.querySelectorAll("option");
    const names = Array.from(options, (option) => option.value);
    expect(names).toEqual(["llama3.2", "qwen2.5"]);
  });

  it("shows a rejected key from the connection test", async () => {
    const message = "The AI endpoint rejected the API key.";
    mockCore({
      get_ai_settings: () => LOCAL,
      test_ai_connection: () => {
        throw coreError("aiAuth", message);
      },
    });
    render(<AiSettingsDialog onClose={vi.fn()} />);
    await waitForLoad();
    fireEvent.click(button("Test Connection"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(message);
  });
});

describe("AiConsentDialog", () => {
  it("records consent before the request goes ahead", async () => {
    const calls = mockCore({
      record_ai_consent: () => ({ ...LOCAL, consented: true }),
    });
    const onAllowed = vi.fn();
    render(
      <AiConsentDialog
        endpoint={ENDPOINT}
        onAllowed={onAllowed}
        onCancel={vi.fn()}
      />,
    );
    expect(screen.getByText(ENDPOINT)).toBeTruthy();
    fireEvent.click(button("Allow and Continue"));
    await waitFor(() => expect(onAllowed).toHaveBeenCalled());
    expect(calls.map((call) => call.cmd)).toEqual(["record_ai_consent"]);
  });

  it("records nothing when cancelled", () => {
    const calls = mockCore({});
    const onCancel = vi.fn();
    render(
      <AiConsentDialog
        endpoint={ENDPOINT}
        onAllowed={vi.fn()}
        onCancel={onCancel}
      />,
    );
    fireEvent.click(button("Cancel"));
    expect(onCancel).toHaveBeenCalled();
    expect(calls).toEqual([]);
  });
});
