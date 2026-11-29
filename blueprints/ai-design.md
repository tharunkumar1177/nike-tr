# AI design

## Outcome or responsibility

The user can design with an LLM as an alternative entry point. They can describe a circuit and receive a verified, editable schematic, ask for a review of their design, and get explanations of ERC, DRC, and simulation results. The model writes a code-like circuit DSL, never geometry. Placement and routing remain classical algorithms.

## Current verified status

**Status:** Partial

Slice 10 (the assistant) is implemented: endpoint, model, and key settings, consent per endpoint, the design review with cited parts and nets, and streamed explanations of ERC, DRC, and simulation results. Its Rust and Vitest tests pass in CI on branch `slice-10-ai-assistant`. Slice 11 (prompt to circuit, the DSL, and the verification loop) is implemented on branch `slice-11-ai-generation`; its CI verification is pending.

## Architecture dependencies

- [AI generation with verification](../architecture.md#ai-generation-with-verification)
- [Secrets and network](../architecture.md#secrets-and-network)
- [IPC contract](../architecture.md#ipc-contract)
- [Design document ownership](../architecture.md#design-document-ownership)
- [Error and recovery](../architecture.md#error-and-recovery)

## Local rules and implications

### AI generation with verification

The DSL is a small declarative language for components, nets, and simulation assertions, compiled by `crates/ai`. A candidate design is offered to the user only after it compiles, passes ERC, and passes its assertions. The user can see the failure log from each retry. The retry limit is configurable and defaults to 3.

- `crates/ai/src/dsl.rs` parses one statement per line: parts (`R`, `C`, `L`, `V`, `I`, or a library symbol `<lib>:<name>`), the nets that join their pins, one analysis, and the assertions. It reads the first fenced block of the reply and allows at most 60 parts, 120 nets, and 20 assertions. Every error names its line and column so the log can go back to the model as is.
- `crates/ai/src/circuit.rs` resolves each part through `PartLibrary` (in the app, the downloaded symbol index), gives it the next free reference, and lays the parts out on a grid to the right of the existing design. Each connected pin gets a short wire stub and a local label with its net's name, a net named like a power symbol (`GND`, `+5V`, ...) gets that power symbol, and an unused pin gets a no-connect flag. So a net named like an existing label or power symbol joins that net. `apply` adds everything inside `Session::batch`, so the merge is one undo step, "Merge Generated Circuit".
- `crates/ai/src/check.rs` runs ERC on a copy of the design with the candidate merged and counts only violations the design did not already have, at most 20 of them in the log. It then simulates the candidate on its own and measures each assertion (a value at the operating point, a value at a time, or the minimum, maximum, average, RMS, or peak-to-peak of a transient waveform).
- `crates/ai/src/generate.rs` runs the loop. The system message carries the language reference and the first user message the description and the design context; each failure adds the model's reply and the attempt's log (cut to 6000 characters) to the conversation. It reports the phase of each attempt and stops at the configured number of attempts (clamped to 1 through 10), failing with every attempt's log.
- `src-tauri/src/ai.rs` holds one candidate with the revision it was generated against. `merge_ai_candidate` refuses a different id or a changed revision with `aiCandidateStale`, applies the candidate through `AppState::edit_at`, and drops it. Generation uses the same simulator settings as the interactive simulation, because the ngspice engine is shared by the whole process.
- The UI (`ui/src/useAiGeneration.ts` and `AiGeneratePanel.tsx`) shows each attempt's phase and log as events arrive, previews a passing candidate on its own canvas, and marks it out of date as soon as the document revision moves. Merge is then disabled and the panel offers Generate Again.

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

Merging a generated circuit is the only AI edit, and it is one undoable command. Review, explanation, and generation itself are read-only: the candidate is checked on a copy of the design.

### Error and recovery

Each `AiError` maps to its `AppError` kind in `src-tauri/src/ai.rs`, with the HTTP status read into the message: 404 means no such model or a wrong URL, 5xx a service error, 401 a rejected key, 403 a key that may not use the model, and 429 the Retry-After seconds. The panels offer AI Settings for `aiNotConfigured`, `aiAuth`, `invalidEdit`, and `settings`, and a retry for everything else (`aiErrorAction`). A generation whose attempts all fail returns `aiMalformed` with the last log as the detail; the generation panel also offers Download Library for `libraryNotReady` and Generate Again for `aiCandidateStale`.

## Related blueprints

### Required

- [schematic-capture](schematic-capture.md) — the ERC, the netlist, and the symbols that citations resolve to, and the merge target.
- [board-layout](board-layout.md) — the DRC violations and footprints the review reads and cites.
- [circuit-simulation](circuit-simulation.md) — the simulation failures explained, and headless runs for assertions.

### Impact checks

- [component-library](component-library.md) — generated library parts resolve through `symbol_definition_named` in the index; part search is not yet exposed to the model as a tool.

## Relevant implementation and tests

- `crates/ai` — the endpoint, the SSE reader, the OpenAI-compatible client, the design context, the review, and the explanation request. Unit tests in each module; `crates/ai/tests/client.rs` runs the client against a real HTTP server on a loopback port (key sent or omitted, streaming in pieces, a server that ignores streaming, a mid-stream error, 401 with the key masked, 429 with Retry-After, 503, the model list, a malformed reply, cancelling a stalled stream, a refused connection, and the review's retry without the schema).
- `src-tauri/src/ai.rs` — the IPC commands, the one-request slot, the error mapping, and the key store. Tests cover the error kinds, consent and model checks, topic deserialization, simulation clipping, and, on Windows, a key round trip through the real Credential Manager.
- `src-tauri/src/settings.rs` — `AiPreferences`, with a round-trip and consent test.
- `src-tauri/src/shell.rs` — Tools menu items `design-review` (needs a project) and `ai-settings` (always on).
- `ui/src/ai.ts` and `ui/src/ai.test.ts` — the consent retry, error actions, and announcements.
- `ui/src/components/AiSettingsDialog.tsx`, `AiConsentDialog.tsx`, and `AiSettingsDialog.test.tsx`.
- `ui/src/components/AiReviewPanel.tsx`, `AiExplainPanel.tsx`, and `AiReviewPanel.test.tsx`.
- `ui/src/components/EditorShell.tsx` — owns the review and explanation state, the chunk subscription, and the consent prompt; the Explain buttons in `RulesPanel.tsx` and `SimPanel.tsx`.
- `crates/ai/src/dsl.rs`, `circuit.rs`, `check.rs`, and `generate.rs` — the language, the compiler and merge, the checks, and the loop, with unit tests for parsing, syntax errors with their line and column, fenced replies, log cutting, and the first message. `crates/ai/tests/circuit.rs` compiles circuits against the real KiCad symbol fixtures (a divider, a merge that is one undo step and passes ERC and simulation, a second circuit placed further right with new references that joins an existing net by name, named pins and no-connect flags, unknown parts named by line, and a pin on two nets). `crates/ai/tests/generate.rs` runs the loop against a loopback HTTP server that plays the model (failures fed back until a circuit passes, attempts running out, and transient statistics).
- `crates/core/src/session.rs` — `Session::batch`, one undo step for many edits, rolled back when one fails. `crates/library/src/index.rs` — `symbol_definition_named`.
- `src-tauri/src/ai.rs` — `generate_circuit`, `merge_ai_candidate`, and the `ai-generation` event, with tests for the prompt bounds, the exhausted error and its detail, and the IPC names. `src-tauri/src/settings.rs` — `generationRetries`, defaulted for older settings files.
- `ui/src/useAiGeneration.ts`, `ui/src/components/AiGeneratePanel.tsx`, and `AiGeneratePanel.test.tsx`; the generation helpers in `ui/src/ai.ts`; the attempts field in `AiSettingsDialog.tsx`; `fitToBounds` in `ui/src/viewport.ts`; Tools menu item `generate-circuit` (needs a project).
- Wireframes: [assets/wireframes/ai-assistant.txt](../assets/wireframes/ai-assistant.txt) and [assets/wireframes/ai-generation.txt](../assets/wireframes/ai-generation.txt).

## Acceptance or verification criteria

- [x] Endpoint and key settings are saved, and the key never appears in project files or logs. Verified by the settings round trip, the Windows credential store test, and the 401 test that checks the key is masked.
- [x] Design review cites the specific components and nets it comments on, with jump-to-location. Verified by the `resolve` tests in `crates/ai/src/review.rs` and the panel test that jumps to a cited part.
- [x] Explanations of ERC, DRC, and simulation results stream into the panel and can be stopped. Verified by the streaming and cancel tests in `crates/ai/tests/client.rs` and the explanation panel tests.
- [ ] Prompt-to-circuit produces a schematic only after it compiles, passes ERC, and passes its assertions. Failures are visible. Covered by the loop tests in `crates/ai/tests/generate.rs` and the panel tests; CI verification pending.
- [ ] The DSL compiler has unit tests covering valid input, syntax errors, and unknown parts. Covered by the `dsl.rs` tests and `crates/ai/tests/circuit.rs`; CI verification pending.
- [ ] Merging a generated circuit is one undo step and is refused after the schematic changes. Covered by the merge test in `crates/ai/tests/circuit.rs`, the `Session::batch` tests, and the stale panel test; CI verification pending.

## Remaining gaps and unknowns

- No test runs against a real hosted or local model, so the quality of reviews and how well models follow the JSON schema are unverified. The tolerant retry covers servers that refuse the schema.
- Jumping to a citation centers it but does not select it; selecting needs a selection request on both canvases.
- The panels and dialogs need a manual check in the installed app, including the Credential Manager entry.
- The key store is tested on Windows only; macOS and Linux get their test in slice 13.
- A connection test shares the one-request slot, so it cancels a running review or explanation.
- Explanations are shown as plain text; Markdown from the model is not rendered.
- Whether an AI suggestion for initial board placement is worth adding is undecided, and it is deferred until after slice 11.
- Generation places single-unit library parts only; a multi-unit symbol is refused with its line.
- Assertions can simulate only `R`, `C`, `L`, `V`, and `I` parts and library symbols with a simulation model; others fail the simulation phase with the part named.
- Assertions run on the candidate alone, not on the merged design, so loading from existing circuitry is not simulated.
- A generated net joins the design only by a local label or power symbol name; it cannot attach to an existing pin directly, and the view does not center on the merged block.
- No test runs generation against a real model, so how often models write valid DSL in three attempts is unmeasured.
