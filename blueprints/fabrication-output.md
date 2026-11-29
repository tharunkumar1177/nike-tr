# Fabrication output

## Outcome or responsibility

The user exports everything a board house needs: Gerber X2 layers, Excellon drill files, a bill of materials, and pick-and-place files, optionally bundled as a zip ready for upload.

## Current verified status

**Status:** Partial

`crates/fab` writes every file type, and `crates/fab/tests/export.rs` checks them against golden files and reads every Gerber layer back through `gerber_parser`. The File menu's Fabrication Outputs dialog runs a readiness check and exports the package. Silkscreen text, arc tracks, and drill offsets are not exported yet (see the gaps).

## Architecture dependencies

- [Coordinate and unit representation](../architecture.md#coordinate-and-unit-representation)
- [IPC contract](../architecture.md#ipc-contract)
- [Verification boundaries](../architecture.md#verification-boundaries)
- [Build and dependency policy](../architecture.md#build-and-dependency-policy)

## Local rules and implications

### Coordinate and unit representation

Gerber output uses millimeters with format 4.6 (`%FSLAX46Y46*%`, `%MOMM*%`), so a coordinate is the nanometer integer printed as is (`crates/fab/src/number.rs`). Aperture sizes, drill coordinates, and the CSV positions are printed from integers by string arithmetic. Nothing goes through floating point. Board Y grows downward, so every Y is negated on output, as KiCad does. Rotations in the pick-and-place files are the stored tenths of a degree, written with one decimal.

### IPC contract

The dialog calls `check_fabrication_readiness` when it opens and `export_fabrication` on Export (`src-tauri/src/fab.rs`). Export plots the open document, so unsaved edits are included without saving. File names follow KiCad's Protel naming: `<name>-F_Cu.gtl`, `-In<k>_Cu.g<k+1>`, `-B_Cu.gbl`, `-F_Mask.gts`, `-B_Mask.gbs`, `-F_Paste.gtp`, `-B_Paste.gbp`, `-F_Silkscreen.gto`, `-B_Silkscreen.gbo`, `-Edge_Cuts.gm1`, `-PTH.drl`, `-NPTH.drl`, `-bom.csv`, `-top-pos.csv`, `-bottom-pos.csv`, and `-fab.zip`. A drill file is written only when the board has holes of that kind. The zip dates every entry with the export time, so the same package zips to the same bytes.

### Verification boundaries

`crates/fab/tests/export.rs` builds a small board by hand and compares the front copper Gerber, the board profile, both drill files, the BOM, and both pick-and-place files byte for byte with expected text whose every number can be checked by hand. A second test reads every Gerber layer of that board, and of a routed board with a filled zone, back through `gerber_parser`, and requires the flashes, strokes, and regions to equal the objects the writer was given. It also checks that the back copper equals the zone fills, vias, and pads read directly from the board.

### Build and dependency policy

`zip` 9.7.3 is used without default features, with `deflate-flate2-zlib-rs` only. `gerber_parser` 0.5.0 and its `gerber-types` 0.7.0 are dev-dependencies and never ship.

### Writer rules

- Each object is drawn exactly, with no approximation. Round and oval pads are flashed with circle and obround apertures, axis-aligned rectangles with rectangle apertures, and other polygons, such as turned or chamfered pads, as regions. A rounded rectangle is its core polygon region plus a round-aperture stroke of twice the corner radius around it, since a convex core grown by a radius equals that union.
- Aperture functions follow X2: `Conductor` for tracks and zone fills, `ViaPad`, `SMDPad,CuDef`, `ComponentPad`, `WasherPad` for a non-plated pad larger than its hole, and `Profile` for the outline. A non-plated pad no larger than its hole has no copper.
- Mask and paste layers open every pad that lists the layer, or `*.Mask` or `*.Paste`. Mask files have negative polarity, as KiCad writes them. Mask expansion and paste ratio are not applied, and vias are tented.
- Edge.Cuts plots board graphics with their own width, or 0.05 mm when they have none. Silkscreen plots board and footprint graphics, with filled shapes drawn filled. Arcs and circles are drawn as chords within core's curve tolerance.
- Excellon files are metric with decimal coordinates (`FMAT,2`, `METRIC`). Tools are numbered from the smallest diameter up. Oval holes are routed as `G85` slots along their long side, turned with the pad.
- The BOM groups footprints by value and library footprint, lists the references in natural order, and leaves out footprints marked `exclude_from_bom` or `dnp`. Pick-and-place files are one per side with KiCad's columns and leave out `exclude_from_pos_files` and `dnp`.
- The readiness check warns but never blocks an export.

### Dialog

Fabrication Outputs (File menu) shows the readiness warnings, a checkbox for each copper and technical layer (all on), checkboxes for drill files, the BOM, and pick-and-place files, an output folder that defaults to `<project>/fab` with Browse, and Bundle as a zip file. Export is disabled until the check finishes, while it runs, and when nothing is selected. When it finishes, the dialog lists the files written and offers Open Folder.

## Related blueprints

### Required

- [board-layout](board-layout.md) — the source geometry and layers.

### Impact checks

None

## Relevant implementation and tests

- `crates/fab/src/gerber.rs` (the Gerber X2 writer and exact shape drawing), `layers.rs` (which objects each layer holds), `drill.rs`, `parts.rs` (BOM and pick and place), `readiness.rs`, `number.rs`, `time.rs`, and `lib.rs` (`export` and `bundle`), each with unit tests.
- `crates/fab/tests/export.rs` — golden files, the `gerber_parser` read-back, and the zip round trip.
- `crates/core/src/board.rs` (`graphics_on`, `footprint_graphics`, and filled graphics), `copper.rs` (each pad's technical layers), and `project.rs` (`write_atomic_bytes`).
- `src-tauri/src/fab.rs` — the IPC commands and their tests; `src-tauri/src/shell.rs` — the File menu item.
- `ui/src/fabrication.ts` and `ui/src/components/FabricationDialog.tsx`, with `fabrication.test.ts` and `FabricationDialog.test.tsx`.

## Acceptance or verification criteria

- [x] Exports copper, mask, paste, silkscreen, and edge-cut Gerbers with X2 attributes. Silkscreen text is still missing.
- [x] Exports Excellon drill files for plated and non-plated holes.
- [x] Exports a BOM as CSV grouped by value and footprint, and a pick-and-place file with rotation per side.
- [x] Golden tests pass, and a re-parse of the output yields geometry identical to the source.

## Remaining gaps and unknowns

- Silkscreen text (references, values, and `gr_text`) is not plotted. KiCad's stroke font is GPL, so it needs a separately licensed stroke font.
- Arc tracks are not typed in core, so they are not plotted.
- Pad drill offsets are ignored. Custom and trapezoid pads are plotted as their anchor rectangle, the same approximation core uses.
- Mask expansion, paste ratio, and via tenting options are not applied: vias are always tented.
- Gerber job files (`.gbrjob`), IPC-2581, and ODB++ are out of scope.
- The dialog and Open Folder still need a manual check in the installed app.
