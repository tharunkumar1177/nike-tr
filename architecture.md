# Tron System Architecture

## Purpose and authority

This document owns the shared contracts of Tron, a local-first desktop application for schematic capture, circuit simulation, PCB layout, fabrication output, and AI-assisted design. Every rule here binds two or more responsibilities. Responsibility-local rules live in the [blueprint manifest](blueprints/README.md).

Authority order when sources disagree: inspected code and tests for current behavior, then this document for intended shared behavior, then blueprints. Every contract below is **intended** until a blueprint cites code and tests that enforce it.

## System boundaries

Tron is a single-user desktop application. Projects are files on the user's disk.

External actors:

- **User** — edits designs through the desktop UI.
- **Filesystem** — project files, the cached component library, and application settings.
- **GitHub Actions** — the only build authority. It produces installers, lockfiles, and the library index asset.
- **Library asset host** — GitHub Releases of this repository serve the prebuilt component library index.
- **LLM provider** — a user-configured HTTPS endpoint, either a hosted API with the user's own key or a local OpenAI-compatible server. Tron ships no key and has no backend of its own.

Excluded: user accounts, cloud project storage, real-time collaboration, telemetry, and any hosted Tron service.

## Component model

Tron is built as a Tauri 2 application: a Rust workspace plus a React and TypeScript UI.

| Component | Language | Owns |
|---|---|---|
| `crates/core` | Rust | The design document, the command and undo model, S-expression read and write, geometry, ERC, DRC |
| `crates/library` | Rust | The SQLite symbol and footprint index: building it in CI, then querying and caching it at runtime |
| `crates/sim` | Rust | SPICE netlist export and the `libngspice` FFI session |
| `crates/ai` | Rust | The LLM HTTP client, the circuit DSL compiler, and the verification loop |
| `crates/fab` | Rust | Gerber, Excellon, BOM, and pick-and-place writers |
| `src-tauri` | Rust | The application shell: IPC command handlers, windows, settings, and wiring the crates together |
| `ui` | TypeScript, React | Rendering, input handling, panels, and dialogs. It holds no authoritative design state |

Dependency direction: `ui` talks to `src-tauri` over IPC only. `src-tauri` depends on every crate. `sim`, `fab`, and `ai` depend on `core`. `ai` is intended to also depend on `sim` and `library` for circuit generation (slice 11); today it depends on `core` only. `core` depends on no other Tron crate.

## Shared contracts

### Design document ownership

- One design document per project holds both the logical view (schematic) and the physical view (board). The two are linked by stable identifiers, not by position.
- Only `crates/core` mutates the document, and only by applying a **command**. A command is a serializable, invertible edit. Undo and redo replay command inverses.
- Every other component reads the document through `core` APIs or receives copies. The UI never holds the source of truth.
- Every schematic symbol instance, board footprint, net, wire, track, via, and zone has a UUID that persists across save and load.

### Coordinate and unit representation

- Every physical length and position is an `i64` count of **nanometers**. One user-facing millimeter equals 1,000,000 units.
- The schematic and the board use separate coordinate spaces with the same unit. X grows to the right and Y grows downward, matching KiCad.
- Angles are stored as `i32` tenths of a degree, normalized to `[0, 3600)`.
- Floating point is allowed only for rendering and for simulation values. It is never written back into document geometry. The one exception is pad positions at arbitrary angles: they are computed with floating-point trigonometry and rounded to the nearest nanometer when the command runs, so the document stays integer.
- Simulation quantities use SI base units as `f64`: volts, amperes, seconds, and hertz.

### File format

- Projects are saved as KiCad-compatible S-expression files: `.kicad_sch` for the schematic and `.kicad_pcb` for the board. A `tron.json` project manifest records Tron-only settings, including the simulation analysis settings (`.op`, `.tran`, and `.ac` parameters). Changing an analysis setting is an undoable command that marks the project unsaved. KiCad does not see these settings.
- Tron reads and writes two parts of the KiCad `.kicad_pro` JSON: the ERC section (rule severities and violation exclusions) and the board design rules (`board.design_settings.rules`, plus the clearance, track width, via diameter, and via drill of the `Default` net class). Every other key is kept and written back unchanged. Changing a severity, an exclusion, or a design rule is an undoable command that marks the project unsaved, like any document edit.
- Every write is atomic: write to a temporary file in the same directory, flush it, then rename it over the target.
- Unknown S-expression nodes are kept and written back unchanged, so a round trip never loses data Tron doesn't understand.
- Tron edits the `.kicad_pcb` and writes it in the KiCad 10 form: format `20260206` with `generator_version "10.0"`, KiCad 10's layer IDs, and nets referenced by name on pads, tracks, vias, and zones, with no numbered net table. Older boards are upgraded when they are read. Tron manages the board's `(layers)` table and `setup.stackup`.
- Tron types the board's `segment`, `via`, and `zone` nodes. Arcs stay raw. Routes Tron writes are straight `segment` nodes and through vias from `F.Cu` to `B.Cu`. Zones Tron adds are on one copper layer. A fill is written as `filled_polygon` nodes, each one outline without holes, and editing a zone's settings drops its fill.
- A board is saved only if every typed coordinate fits KiCad's 32-bit nanometer range.

### IPC contract

- The UI calls named Tauri commands that take typed request payloads and return `Result<T, AppError>`.
- Document changes reach the UI as batched **diff events** with a monotonically increasing document revision. The UI drops any diff whose base revision doesn't match its own and asks for a fresh snapshot.
- Large reads are scoped to the viewport. Full-document serialization over IPC is forbidden in edit loops.
- Simulation result vectors stay in Rust. The UI fetches only the signals and the x range it shows, capped at a point budget, and Rust reduces the data by min-max decimation so peaks survive.
- Measurements and cursor readouts are computed in Rust over the full-resolution vectors, never from the decimated samples the UI holds.
- An AC run's vectors are complex. The UI asks for a real quantity of them (magnitude in dB, or unwrapped phase in degrees), and Rust reduces, measures, and interpolates it on log frequency. An AC quantity has no average or RMS.
- The project snapshot carries the whole board: footprints with their pads at board positions (with each pad's shape, size, angle, corner radius, and drill) and their board-space bounds, the outline, the stackup, the ratsnest, every track, via, and zone (with its filled polygons), and the design rules. Pad shapes and bounds come from the footprint's own children through `tron_library::kicad_mod::placed_geometry`; the bounds use the courtyard, or the pads and graphics when there is none. A diff carries every footprint, the outline, or the stackup when they change, every track, via, and zone when any of them changes, and the design rules when they change. For the ratsnest it carries only the nets whose pads or copper changed, and the UI replaces those nets' lines.
- `route_track(route)` commits a finished interactive route as one "Route Track" undo step. A route is its net, track width, via size, the pieces in drawing order, and the via positions. `crates/core/src/route.rs` refuses a route with no pieces or more than 1024 pieces or vias, a width or via size outside (0, 25 mm], a drill not smaller than its via, a layer the board lacks, a coordinate outside KiCad's range, a piece of zero length or at an angle other than 0, 45, or 90 degrees, pieces that don't join end to start, a layer change without a via at that corner, a via off the route's corners, and a net the board doesn't have. `delete_routes(uuids)` removes tracks, vias, and zones as one undo step. `edit_design_rules(rules)` stores the rules as one undo step; every rule must be greater than 0 and at most 25 mm, and each drill smaller than its via.
- `add_zone(zone, outline)` adds an unfilled zone and `edit_zone(uuid, zone)` replaces a zone's settings, as one undo step each. Zone settings are the net (none for a keepout area), name, layer, priority, pad connection, clearance, minimum width, thermal relief gap and spoke width, and whether it is a keepout. Core refuses an outline that `outline.rs` would refuse for the board, a layer or net the board lacks, a name longer than 256 characters or with a line break, a priority above 1000, a clearance outside [0, 25 mm], and other lengths outside (0, 25 mm]. `fill_zones` and `unfill_zones` fill or clear every zone as one undo step each, and record nothing when no zone changes. Fills are never recomputed silently.
- `run_drc` checks the whole board and returns its violations sorted by rule, then message. Each violation carries an id that is stable across runs (its rule and items), its rule key, a severity (unrouted connections are warnings, everything else is an error), a message with the measured and required sizes in millimeters, a board position, its copper layer or none, and the UUIDs involved. DRC never edits the document.
- `check_fabrication_readiness` runs DRC and reports what a board house might reject: whether the board has an `Edge.Cuts` outline, the DRC error and warning counts (unrouted connections count as warnings), the references that are empty or end in `?`, the references whose origin lies outside the outline, and the footprint count. `export_fabrication(settings)` writes the chosen Gerber layers, drill files, bill of materials, and pick-and-place files of the open document, unsaved edits included, into an absolute output folder, creating it if needed and writing each file atomically, plus `<name>-fab.zip` when asked, and returns the file names in the order written. An unknown layer or an empty selection fails with `invalidEdit`, and a write failure fails with `io`. `open_folder(path)` shows a folder in the system file manager. Neither command edits the document.
- Updating the board from the schematic takes two commands. `plan_board_update` returns a review stamped with the document revision. `apply_board_update(base_revision)` applies it as one undo step, and fails with `boardUpdateConflict` if the document changed after the review.
- `move_footprints(uuids, dx_nm, dy_nm)` and `transform_footprints(uuids, transform)` edit footprints as one undo step each. A transform is `{ type: "rotate", steps }` (counterclockwise quarter turns) or `{ type: "flip" }`. While a footprint is dragged, the UI moves the ratsnest ends on its pads locally, and the diff after the drop carries Rust's recomputed nets.
- `edit_board_outline(points)` replaces every `Edge.Cuts` graphic with one closed `gr_poly` (0.05 mm stroke) as one undo step. `crates/core/src/outline.rs` drops repeated corners and refuses fewer than three, more than 1024, coordinates outside KiCad's 32-bit range, a zero area, and crossing or touching edges. The UI checks the same rules before sending.
- `edit_stackup(copper_layers)` takes an even count from 2 to 8 and rewrites `(layers)`, `setup.stackup`, and `general.thickness` in place as one undo step, using KiCad's default stackup. Copper layers that remain keep their user names and types; non-copper layers, the copper finish, and other `setup` keys are kept. Dropping an inner layer that any item still uses is refused with that layer's name, and the same count is a no-op.
- The AI assistant's commands never edit the document, except `merge_ai_candidate`. `get_ai_settings`, `edit_ai_settings(settings)`, `set_ai_key(key)`, `clear_ai_key`, and `record_ai_consent` read and change the AI settings and return `AiSettings` (the endpoint, the model, whether a key is saved, whether the user consented to this endpoint, and `generationRetries`, the attempts a circuit generation makes, from 1 to 10 and 3 by default), never the key itself. `test_ai_connection` lists the endpoint's models and sends no project data. `review_design` returns findings, each with a severity (`error`, `warning`, or `suggestion`), a summary, a detail, and the parts and nets it cites; Rust looks every citation up in the design after the reply arrives and attaches its view, position, and UUIDs, or no location when the design has no such item. `explain_finding(topic)` explains an ERC or DRC violation, named by its id and checked again on the current design, or a simulation failure, and sends the text as `ai-chunk` events while the model writes it before returning it whole. `generate_circuit(prompt)` runs the generation loop described under [AI generation with verification](#ai-generation-with-verification), sends `ai-generation` events (`{ attempt, maxAttempts, phase, message }`, where a `failed` phase carries that attempt's log) while it runs, and returns an `AiCandidate`: an id, the revision it was generated against, the attempts with their logs, the assertion results, and the circuit's symbols, wires, labels, and no-connect flags in the snapshot's shapes, at the positions a merge places them. Rust keeps the last candidate. `merge_ai_candidate(candidate_id, base_revision)` applies it as one undo step, "Merge Generated Circuit", and fails with `aiCandidateStale` when the document has moved past that revision or the candidate is no longer kept. Only one AI request runs at a time: starting one cancels the one before, and `cancel_ai_request` cancels it, so it fails with `aiCancelled`.
- `start_autorouting(settings)` routes the board with the bundled freerouting and adds its tracks and vias as one undo step, "Apply Autorouting", refilling filled zones in the same step. `settings` are the run's limits (`maxPasses` 1 to 1000, `maxThreads` 1 to 256, `timeoutMinutes` 1 to 120), which are not saved. While it runs it sends `autoroute-progress` events (`{ phase, message }`, with each line of the router's log), and it returns `AutorouteResult`: whether the time limit ran out, the elapsed seconds, the tracks and vias added, and the board's DRC violations afterwards, where connections still to route are `unconnected` warnings. The routes are reviewed on the board itself, and discarding them is undoing that step. `cancel_autorouting` stops a run. Only one run goes at a time.
- Request and response types are defined in Rust and exported to TypeScript, so the two sides cannot drift.

### Connectivity and netlist

- `core` alone derives nets from schematic connectivity: pins, wires, junctions, labels, and power symbols.
- Items connect only where their connection points share exactly the same nanometer coordinate: pin ends, wire endpoints, junctions, and label anchors. A wire endpoint on another wire's interior connects only through a junction, which the wiring commands insert automatically. Labels with the same text, and power symbols with the same `Value`, join their nets across the sheet.
- A net takes its name from its highest-priority driver, in KiCad's order: global label, then power symbol, then local label, then a pin. Nets driven only by pins get KiCad's automatic names, such as `Net-(R1-Pad1)`, and a lone pin gets `unconnected-(R1-Pad1)`. A KiCad-exported netlist fixture is the authority for tie-breaks and automatic names. Comparison covers net names and their pin sets, not the `.net` file's bytes.
- The netlist is the one interface between the logical and physical views, and also the input to `sim` and `ai` verification.
- Updating the board from the schematic is an explicit user command that applies a reviewable diff. It never runs silently.
- On the board, two copper items of the same net connect when their copper shapes touch on a shared copper layer. Pads, tracks, vias, and zone fills all count. The ratsnest joins each net's connected clusters with a minimum spanning tree.

### Error and recovery

- All fallible operations return `AppError { kind, message, detail }`. `kind` is a stable machine-readable enum that the UI maps to user-facing copy.
- No silent failure: every error is either shown to the user or handled with a documented fallback.
- A simulation is checked before ngspice runs. A missing ground, a symbol with no simulation model, and a missing analysis are each their own error kind, and each names the symbol or setting involved.
- An AI request fails with one of its own kinds: `aiNotConfigured` (no endpoint or model), `aiConsentRequired` (the detail is the endpoint awaiting consent), `aiNetwork` (unreachable, an HTTP error, or a failure mid-stream), `aiRateLimited` (the message gives the server's Retry-After), `aiAuth` (HTTP 401 or 403), `aiMalformed` (a reply that can't be read, or a generation whose every attempt failed; the detail is the last attempt's log), `aiCancelled`, and `aiCandidateStale` (a generated circuit merged after the document changed). A refused endpoint URL fails with `invalidEdit`, and a credential store failure with `settings`.
- Autorouting fails with `autorouteEngineNotFound` (the detail lists where the router was looked for), `autorouteRunning`, `autorouteCancelled`, `autorouteFailed` (a board that can't be exported, such as one with curved tracks, a router error, or a session that can't be imported; the detail is the router's log), or `autorouteStale` (the board changed during the run). In each case the board is unchanged.
- A crash or failed write leaves the last saved file intact, as the atomic write guarantees.
- External processes and engines (ngspice, LLM calls, freerouting) run off the UI thread and can be cancelled.

### Secrets and network

- LLM API keys are stored only in the operating system credential store, never in project files or logs. Each key is saved under the service `Tron AI` with the normalized endpoint as its user name, and error messages mask it.
- Tron makes network calls only to the configured LLM endpoint and the library asset host, and only after a user action or consent.
- An endpoint must use HTTPS unless its host is on this computer (`localhost` or a loopback address). It may not carry credentials, a query, or a fragment, and redirects are not followed.
- Project content is sent to an LLM only when the user invokes an AI feature, and the UI shows which endpoint will receive it. Before the first project request to an endpoint, the user consents to that endpoint; changing the endpoint asks again. The endpoint, the model, and the consented endpoints are saved in the per-user settings file.
- What is sent is a plain-text description of the design (parts, nets, and the ERC and DRC results), capped at 64 KiB for a review and 16 KiB for an explanation or a generation, and marked as cut when it doesn't fit. A generation also sends the user's description, at most 4000 characters, and each failed attempt's log, at most 6000 characters.

## Cross-cutting flows

### Simulate a schematic

The user starts a simulation. `core` derives the netlist, `sim` exports a SPICE deck and runs it in `libngspice` on a worker thread, results stream back as typed vectors, and the UI plots them. Simulation never mutates the document.

### Schematic to board

The user runs "Update board". `core` matches each symbol to the footprint whose `path` ends in its UUID and diffs the netlist against the board. Footprint definitions come from the component library index. The UI shows the proposed additions, removals, replacements, text and pad-net changes, and the symbols that can't be placed, and the user accepts. `core` then applies a single undoable command. New footprints are packed in rows below the board outline.

### AI generation with verification

The user describes a circuit. `ai` asks the model for circuit DSL source, compiles it into a candidate document fragment laid out to the right of the existing schematic, runs ERC through `core` on the design with the candidate merged in, and runs the simulation assertions through `sim` on the candidate alone. Only ERC errors the design didn't already have count against it. Failures go back to the model for a bounded number of retries. Only a candidate that passes is offered to the user, who merges it as a single undoable command. A DSL net named like an existing label or power symbol joins that net.

## Verification boundaries

- Rust unit tests cover `core` invariants: commands and their inverses, coordinate math, S-expression round trips, ERC, and DRC.
- Golden-file tests cover file format and fabrication writers.
- `sim` integration tests run real ngspice in CI against known circuits with analytically known answers.
- UI component tests run in Vitest. IPC types are checked by generating TypeScript bindings in CI and failing on any diff.
- The Windows installer build in CI is the release gate. Nothing is built or verified locally.

## Build and dependency policy

- GitHub Actions is the only build authority. Lockfiles (`Cargo.lock`, `package-lock.json`) are generated in CI and committed from CI artifacts, never written by hand.
- Dependency versions are declared explicitly and checked against crates.io and npm.
- `core` uses `spade` for the ratsnest's Delaunay triangulation, `rstar` for the R-Tree over copper that connectivity and DRC query, and `i_overlay`'s 64-bit integer polygon booleans and offsetting for zone fill.
- `ai` speaks the OpenAI-compatible chat completions API over the workspace's `reqwest` (rustls, streaming), and its tests run against a real HTTP server on a loopback port. `src-tauri` stores keys with `keyring` 4.2.0, which uses the Windows Credential Manager.
- `fab` uses `zip` with deflate through `flate2`'s pure-Rust `zlib-rs` backend for the bundle. Its tests read Gerbers back with `gerber_parser`, a reader independent of Tron's writer.
- Third-party binaries (`libngspice`, and freerouting's standalone command-line build, which needs no Java runtime) are downloaded in CI from pinned URLs with pinned SHA-256 checksums. Freerouting is GPL-licensed and runs only as a separate process, with its license bundled beside it.

## Blueprints

See [the blueprint manifest](blueprints/README.md).
