# AI design

## Outcome or responsibility

The user can design with an LLM as an alternative entry point. They can describe a circuit and receive a verified, editable schematic, ask for a review of their design, and get explanations of ERC, DRC, and simulation results. The model writes a code-like circuit DSL, never geometry. Placement and routing remain classical algorithms.

## Current verified status

**Status:** Partial

Slice 10 (the assistant) is implemented: endpoint, model, and key settings, consent per endpoint, the design review with cited parts and nets, and streamed explanations of ERC, DRC, and simulation results. Its Rust and Vitest tests pass in CI on branch `slice-10-ai-assistant`. Slice 11 (prompt to circuit, the DSL, and the verification loop) is Planned.

## Architecture dependencies

- [AI generation with verification](../architecture.md#ai-generation-with-verification)
- [Secrets and network](../architecture.md#secrets-and-network)
- [IPC contract](../architecture.md#ipc-contract)
- [Design document ownership](../architecture.md#design-document-ownership)
- [Error and recovery](../architecture.md#error-and-recovery)

## Local rules and implications

### AI generation with verification

The DSL is a small declarative language for components, nets, and simulation assertions, compiled by `crates/ai`. A candidate design is offered to the user only after it compiles, passes ERC, and passes its assertions. The user can see the failure log from each retry. The retry limit is configurable and defaults to 3. (Planned for slice 11.)

### Secrets and network

- `crates/ai/src/endpoint.rs` normalizes the endpoint: it trims it, drops a trailing `/` and `/chat/completions`, and refuses what the contract forbids. `src-tauri/src/ai.rs` keeps the endpoint, the model, and the consented endpoints in `settings.json` under `ai`, and the key in the credential store through `keyring`.
- The client (`crates/ai/src/client.rs`) has a 15 s connect timeout and a 180 s read timeout, follows no redirects, sends `Authorization: Bearer` only when a key is saved, caps a reply at 4 MiB, and masks the key in any error text it returns.
- Consent is checked in Rust before any request that carries project data (`project_model`). The UI asks with the consent dialog when the request fails with `aiConsentRequired`, records the answer, and sends the request once more (`requestWithConsent` in `ui/src/ai.ts`). Testing the connection sends no project data and needs no consent.

### Design review and explanations

- `crates/ai/src/context.rs` writes the design as text in a fixed order: the project, the ERC and DRC violations, the parts (power symbols left out), the board footprints with no symbol, and the nets with their pins. It stops at the size limit and says how much it left out.
- The review asks for a strict JSON schema in `response_format`. When the endpoint refuses that with HTTP 400 or 422, it asks once more without it and reads the first JSON object in the reply. At most 30 findings and 20 citations each are kept, and over-long text is cut.
- Citations are resolved in Rust (`resolve` in `crates/ai/src/review.rs`): a part goes to its schematic symbol, or else to its board footprint; a net goes to the first pin on it. A name with no match keeps no location, and its chip in the panel is disabled. Jumping switches to the item's view and centers it; it does not select it yet.
- An explanation streams as `ai-chunk` events. An ERC or DRC topic is named by its violation id and checked again, so a fixed violation fails with "no longer reported". A simulation topic carries the error the panel shows, cut to 64, 2000, and 16,000 characters.
- One AI request runs at a time (`AiState` in `src-tauri/src/ai.rs`). Starting a review, an explanation, or a connection test cancels the one before, and that panel shows its cancelled state.

### Design document ownership

Merging generated output is one undoable command (slice 11). Review and explanation are read-only: no AI command edits the document.

### Error and recovery

Each `AiError` maps to its `AppError` kind in `src-tauri/src/ai.rs`, with the HTTP status read into the message: 404 means no such model or a wrong URL, 5xx a service error, 401 a rejected key, 403 a key that may not use the model, and 429 the Retry-After seconds. The panels offer AI Settings for `aiNotConfigured`, `aiAuth`, `invalidEdit`, and `settings`, and a retry for everything else (`aiErrorAction`).

## Related blueprints

### Required

- [schematic-capture](schematic-capture.md) — the ERC, the netlist, and the symbols that citations resolve to, and the merge target.
- [board-layout](board-layout.md) — the DRC violations and footprints the review reads and cites.
- [circuit-simulation](circuit-simulation.md) — the simulation failures explained, and headless runs for assertions.

### Impact checks

- [component-library](component-library.md) — when part search is exposed to the model as a tool.

## Relevant implementation and tests

- `crates/ai` — the endpoint, the SSE reader, the OpenAI-compatible client, the design context, the review, and the explanation request. Unit tests in each module; `crates/ai/tests/client.rs` runs the client against a real HTTP server on a loopback port (key sent or omitted, streaming in pieces, a server that ignores streaming, a mid-stream error, 401 with the key masked, 429 with Retry-After, 503, the model list, a malformed reply, cancelling a stalled stream, a refused connection, and the review's retry without the schema).
- `src-tauri/src/ai.rs` — the IPC commands, the one-request slot, the error mapping, and the key store. Tests cover the error kinds, consent and model checks, topic deserialization, simulation clipping, and, on Windows, a key round trip through the real Credential Manager.
- `src-tauri/src/settings.rs` — `AiPreferences`, with a round-trip and consent test.
- `src-tauri/src/shell.rs` — Tools menu items `design-review` (needs a project) and `ai-settings` (always on).
- `ui/src/ai.ts` and `ui/src/ai.test.ts` — the consent retry, error actions, and announcements.
- `ui/src/components/AiSettingsDialog.tsx`, `AiConsentDialog.tsx`, and `AiSettingsDialog.test.tsx`.
- `ui/src/components/AiReviewPanel.tsx`, `AiExplainPanel.tsx`, and `AiReviewPanel.test.tsx`.
- `ui/src/components/EditorShell.tsx` — owns the review and explanation state, the chunk subscription, and the consent prompt; the Explain buttons in `RulesPanel.tsx` and `SimPanel.tsx`.
- Wireframes: [assets/wireframes/ai-assistant.txt](../assets/wireframes/ai-assistant.txt).

## Acceptance or verification criteria

- [x] Endpoint and key settings are saved, and the key never appears in project files or logs. Verified by the settings round trip, the Windows credential store test, and the 401 test that checks the key is masked.
- [x] Design review cites the specific components and nets it comments on, with jump-to-location. Verified by the `resolve` tests in `crates/ai/src/review.rs` and the panel test that jumps to a cited part.
- [x] Explanations of ERC, DRC, and simulation results stream into the panel and can be stopped. Verified by the streaming and cancel tests in `crates/ai/tests/client.rs` and the explanation panel tests.
- [ ] Prompt-to-circuit produces a schematic only after it compiles, passes ERC, and passes its assertions. Failures are visible. (Slice 11.)
- [ ] The DSL compiler has unit tests covering valid input, syntax errors, and unknown parts. (Slice 11.)

## Remaining gaps and unknowns

- No test runs against a real hosted or local model, so the quality of reviews and how well models follow the JSON schema are unverified. The tolerant retry covers servers that refuse the schema.
- Jumping to a citation centers it but does not select it; selecting needs a selection request on both canvases.
- The panels and dialogs need a manual check in the installed app, including the Credential Manager entry.
- The key store is tested on Windows only; macOS and Linux get their test in slice 13.
- A connection test shares the one-request slot, so it cancels a running review or explanation.
- Explanations are shown as plain text; Markdown from the model is not rendered.
- Whether an AI suggestion for initial board placement is worth adding is undecided, and it is deferred until after slice 11.
