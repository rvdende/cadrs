# cadrs_freecad

Imports FreeCAD documents (`.FCStd`) as cadrs documents with their whole design history
(issue #448).

- `src/reader/`: MitCad's FreeCAD reader (MIT, see `NOTICE`): `Document.xml`,
  `GuiDocument.xml`, sketches, spreadsheets, expressions, placements.
- `src/params.rs`, `src/expr.rs`: spreadsheet aliases, VarSet properties and named
  constraints other expressions use become cadrs variables; FreeCAD expressions become cadrs
  expressions naming them.
- `src/sketch.rs`: sketches on planes whose u and v are the sketch's x and y, so coordinates
  are FreeCAD's; constraints and dimensions kept where they keep the solved geometry.
- `src/features.rs`: PartDesign (Pad, Pocket, Revolution, Groove, Hole, Fillet, Chamfer,
  Draft, Thickness, patterns, MultiTransform, Boolean, Pipe, Loft, primitives, datum planes).
- `src/part.rs`: the Part workbench (primitives, booleans, Extrusion, Revolution, Fillet,
  Chamfer, Mirroring, Sweep, Loft, Compound, plain shapes) and App::Link copies.
- `src/studio.rs`: the document built through the command layer, and FreeCAD's stored shapes
  read to check against and to name edges and faces (`Edge12` is the 12th edge in OCCT's
  order of the stored shape: `cadrs_kernel::exchange::occt_elements`).

Every feature is compared with FreeCAD's stored shape (volume and extent); the readings a
setting allows (a direction, a symmetric depth) are tried until one agrees. None agreeing, or
no translation, FreeCAD's shape stands in as an Import feature named as the feature and in
error ("error importing freecad: …"), and the translation is kept suppressed beside it.

`cadrs-freecad <files>` prints the import report of each file.

## Corpus

`tests/corpus/<version>/` is made by `tools/freecad/make_corpus.sh` (FreeCAD's `freecadcmd`
runs `tools/freecad/models/*.py`). `cargo test -r -p cadrs_freecad --test corpus -- --ignored`
imports all of it (`CADRS_FREECAD_STRICT=1` fails on anything standing in).
