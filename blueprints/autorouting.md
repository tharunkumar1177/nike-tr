# Autorouting

## Outcome or responsibility

The user can autoroute a placed board. Tron exports a Specctra DSN file, runs the bundled freerouting engine, and imports the resulting SES session as tracks and vias. The routes are added as one undo step, and the user reviews them on the board and keeps them or discards them.

## Current verified status

**Status:** Implemented

Slice 12 is implemented, and its Rust and Vitest tests pass in CI on branch `slice-12-autorouting`, including a real freerouting 2.6.0 run on the reference board and the Windows installer build with freerouting bundled.

## Architecture dependencies

- [Error and recovery](../architecture.md#error-and-recovery)
- [Build and dependency policy](../architecture.md#build-and-dependency-policy)
- [Design document ownership](../architecture.md#design-document-ownership)
- [IPC contract](../architecture.md#ipc-contract)

## Local rules and implications

### Export, route, import

- `crates/autoroute/src/dsn.rs` writes the board in the dialect KiCad's exporter writes for freerouting: micrometers at a resolution of 10, the Y axis up, and quoted names. Each footprint is its own image placed at the origin, with pins at their board positions, so nothing has to be unrotated on import. Pads are written as the copper DRC measures, rule areas and outline holes become keepouts, zones are left out, and existing tracks and vias are exported as protected wiring. A board with curved tracks is refused, since the router can't keep them.
- `crates/autoroute/src/engine.rs` runs freerouting's command-line build headless in a working folder Tron owns, with the run's passes, threads, and timeout on its command line and its settings and data kept in that folder, not the user's profile. Log lines are passed on as progress and start phases; freerouting 2.6.0 announces stages as "Auto-routing stage started" and "Optimization stage started", and older wordings are still read. A cancelled run is stopped, and a run that outlives its timeout by a grace period is killed.
- `crates/autoroute/src/ses.rs` reads only the session's `routes`, rounding exact decimals to the nanometer and turning the Y axis back down. `import.rs` leaves out copper that only repeats a track or via already on the board, and refuses a session that doesn't return every protected item.
- `Session::apply_routing` in `crates/core/src/session.rs` checks the routes with `route::check_routing` (layers, widths, via sizes, nets, and at most 100,000 of each) and adds them in one batch, "Apply Autorouting", refilling zones that were filled.

### Error and recovery

`src-tauri/src/autoroute.rs` runs one route at a time and records the board's revision before exporting. If the revision has moved when the session comes back, the result is dropped with `autorouteStale`. Failure and cancellation leave the board untouched. Dropping a run's record also cancels its router.

### Build and dependency policy

The user approved bundling freerouting 2.6.0's standalone command-line build for Windows (about 22 MB, no Java runtime) in place of a JRE plus the JAR, and an installer about 50 to 60 MB larger. CI downloads the archive and the GPL license text from pinned URLs, checks their SHA-256s, and stages `freerouting-cli.exe`, `LICENSE`, and a `SOURCE.txt` pointing at the upstream source in `src-tauri/resources/freerouting/`, which is git-ignored. At run time the app looks for `TRON_FREEROUTING` first, then the bundled resource; the Rust test job sets `TRON_FREEROUTING` to the downloaded build.

### Design document ownership

The imported routing is applied as a single undoable command. Review happens on the real board: the dialog reports what was added and the DRC result, Keep closes it, and Discard undoes the step while it is still the next undo.

## Related blueprints

### Required

- [board-layout](board-layout.md) — the board schema, design rules, and DRC.

### Impact checks

- [build-and-release](build-and-release.md) — when the freerouting bundle changes.

## Relevant implementation and tests

- `crates/autoroute` — unit tests for DSN lengths, net name aliases, rounded corners, references, SES units, rounding, malformed sessions, repeated copper, and the engine's command line and settings. `crates/autoroute/tests/freerouting.rs` checks the exported design against the board, a partial session, one undo step, a refused session, and runs the real freerouting on the reference board, which must come back with no DRC errors.
- `crates/core/src/route.rs` (`check_routing`, `has_track_arcs`) and `crates/core/src/session.rs` (`apply_routing`).
- `src-tauri/src/autoroute.rs` — `start_autorouting`, `cancel_autorouting`, and the `autoroute-progress` event; `src-tauri/src/shell.rs` — the Tools menu item `autoroute`.
- `ui/src/autoroute.ts` and `autoroute.test.ts` — limits, preflight, wording; `ui/src/useAutoroute.ts` — the run, owned by `App` so it continues while the dialog is hidden; `ui/src/components/AutorouteDialog.tsx` and its tests; the status bar activity item and the DRC panel's open-and-check ticket in `EditorShell.tsx`.
- Wireframe: [assets/wireframes/autorouting.txt](../assets/wireframes/autorouting.txt).

## Acceptance or verification criteria

- [x] A DSN export of a reference board loads into freerouting, verified in CI by `freerouting_routes_the_reference_board_cleanly`.
- [x] Importing the SES result produces a board that passes DRC. Verified by the same test.
- [x] Unrouted nets are reported after import. Verified by the partial-session test and the dialog tests.
- [x] Imported routes are one undo step, and failure, cancellation, or a changed board leave it untouched. Verified by `applied_routes_are_one_undo_step`, the refused-session test, and the dialog tests.

## Remaining gaps and unknowns

- Freerouting is bundled for Windows only; macOS and Linux builds come with slice 13.
- Whether freerouting's result manifest reports a timeout the way `timedOut` reads it is unverified; when it doesn't, the DRC result still lists what is unrouted.
- Copper zones are not exported, so the router doesn't route around or into them; zones are refilled after import.
- Boards with curved tracks are refused rather than exported.
- The dialog and a real run in the installed app need a manual check.
