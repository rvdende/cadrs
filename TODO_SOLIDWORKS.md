# SolidWorks import: state and TODO

Goal: open SolidWorks parts (`.sldprt`) and assemblies (`.sldasm`) in cadrs **with their feature
history**, every feature replayed as a cadrs feature, and more accurate than blindly copying
SolidWorks (where cadrs builds an exact surface and SolidWorks a looser one, cadrs's is kept).

Branch: `solidworks` (was `solidworks-import`), merged with main at v0.2.10.

## Status (2026-11-29)

| Set | Result |
|---|---|
| Controlled corpus (49 author-built parts, SW2011 + SW2022, `test files new/`) | 49/49 exact bodies, 49/49 histories rebuild the part |
| Public corpus (137 third-party parts, 2007–2026, and 5 of them re-saved by SolidWorks 2026) | 2026-11-29: **142/142 import with their history**: 68 rebuild in full, all 142 build (3c4752f1 had counted on a volume measured as 0; d49566bc since by its face sketch placed, 9aeafb66 by its last feature stepped over), the rest with SolidWorks' body standing in for features not replayed (where the tree reads only partly, for the features after where it stopped; for a last feature not replayed); 86/137 rebuilt at the day's start |
| Feature trees read to the end (public) | 131 of 137 (60 with nothing stepped over; a last feature not read is stepped to the stream's end where no feature starts after it, and the slots read on where the count runs out short); the reader is deterministic now (it used to vary run to run with the hash seed) |
| `Config-0` (the classes a tree inherits) read completely | 120 of 126 |
| VEX "angle" part, 5 configurations | 5/5 configurations rebuild their saved bodies |

"Rebuilds" means the replayed cadrs history gives the same body as SolidWorks' saved one:
volume within 0.1 %, bounding box within 0.05 mm and the same face count. Also accepted:
- the same volume within a millionth whatever the face count (cadrs merges neighbouring faces on
  one surface where SolidWorks keeps them split);
- within 0.5 % when every feature was replayed in full (cadrs's exact construction kept).

## How it fits together

```
.sldprt / .sldasm
  └─ cadrs_sldprt      container (disguised ZIP / legacy OLE2), streams, MFC CArchive feature
                       tree, Config-N archives (configurations, equations), KeyWords, appearance,
                       design table, mates, sketch scanner
  └─ cadrs_parasolid   Parasolid XT (text + binary) reader, partitions + deltas, rollback marks
                       (SolidWorks' body after each feature), exact STEP writer, colours
  └─ cadrs_solidworks  replay through cadrs_core's command layer: planes, sketches (geometry,
                       relations, dimensions), features; configurations (List input + table rows),
                       equations (variables + driven dimensions), appearance, assemblies + mates
cadrs_core::import     ImportFormat::{Parasolid, SolidWorks}; Preferences › Import › SolidWorks
                       importer (Auto = cadrs's own, cadmpeg where it finds no body; Builtin;
                       Cadmpeg); cadmpeg behind the `native-import` feature (on in the app)
cadrs_app              drag & drop / Import file → a new document with history
                       (solidworks_import.rs); MCP tool `import_solidworks`
```

Coordinates: SolidWorks is +Y up; a SolidWorks point (x, y, z) in metres is cadrs (x, −z, y) in
mm, which puts Front/Top/Right exactly on cadrs's default planes.

Per-feature truth: `cadrs_parasolid::partition_at_mark` gives SolidWorks' own body after every
feature that has a rollback mark. The replay checks each feature against it (`Replay::fit_after`,
`Replay::pick`: exact before close, nearest otherwise). Where the tree doesn't say something, the
replay **chooses against that body**:
- extrude ends, including up-to ends at each face level, and start offsets between levels;
- regions and contours;
- revolve axes;
- hole positions, from the new cylinders and cones;
- fillet and chamfer edges, from the edges the body lost, as subsets;
- draft faces and neutral planes;
- split-line faces;
- shell open faces;
- face-sketch origins;
- mirror-stock planes.

A feature that can't be replayed, or isn't close to that body, gets SolidWorks' body in its place
(`FeatureOutcome::StandIn`). The features before it are kept, suppressed, and what follows builds
on the right body.

## What works

**Reader (cadrs_sldprt)**
- Container: modern disguised ZIP (rotated names, raw DEFLATE, CRC-32) and legacy OLE2/CFB;
  partition sections, embedded Parasolid sections, `LocalBodies`/`StockBodies` by name.
- Feature tree for SolidWorks 2011 and 2015–2026, with version-gated layouts.
  - A step-over planner reads what it can't decode: index deltas ranked by keeping the
    top-level slot count, nested features, placeholders typed from KeyWords, and class-index
    shifts for trial reads.
  - A sketch scanner for stepped-over sketches.
- Typed features:
  - planes (default, offset, by frame), reference axes, sketches (2D, 3D);
  - extrude/cut (boss vs cut, ends, from-face, contours), revolve/revolve cut;
  - fillet (incl. variable), chamfer, shell, draft, dome, scale;
  - loft, split line, mirror, linear and circular patterns;
  - hole wizard and advanced holes;
  - imported bodies and surfaces, split bodies, derived and mirrored stock bodies;
  - body delete, move face (value only);
  - sheet metal (Insert Bends: SheetMetal, FlattenBends, ProcessBends, Bend);
  - sweeps (path, circle-profile edge).
- Rollback marks for read and stepped-over features; KeyWords values (sizes, depths, angles,
  in document units) as fallbacks.
- Config-N: configuration names, configured dimensions and suppression, equations (global
  variables, driven dimensions), sketches first written by an equation.
- Appearance (body and face colours), design tables, mates, assemblies (instance tree, poses).

**Replay (cadrs_solidworks)**
- Sketches with relations and dimensions (conflicting ones dropped), contours by curve
  identifier, face sketches on their face plane.
- Every typed feature above.
  - Not yet replayed: sweep, move face, wrap, boundary surface.
  - Insert Bends bends build, but not exactly yet.
- Configurations: a List input "Configuration" with one row per SolidWorks configuration
  (dimensions and Boolean suppression columns), each row checked against that configuration's
  saved body; from-face ambiguities resolved across configurations.
- Equations as cadrs variables and expressions (units handled).
- Materials (mapped to the library), colours on parts and faces, parts named after the file.
- Assemblies: components as instances, poses, virtual components, mates replayed.

**New cadrs features built for the import (exact geometry, own icons, dialogs, 12 locales,
command/undo, tests)**
- Variable-radius fillet with a real smooth transition (C1 cubic Hermite law along the chain).
- Dome (sphere cap, half ellipsoid, continuous polygon patch, radial B-spline).
- Transform › Scale by XYZ (exact; a cylinder becomes an elliptic cylinder).
- 3D sketch (lines, arcs, circles, splines in model space; usable as a sweep path).
- Wrap (emboss, deboss, scribe onto a plane or cylinder).
- Sketch patterns (#346), Fixed planes, Boolean configuration columns, the node "Enabled" input
  used for suppression, dashed node-graph wires, system font fallback (CJK names).

## How to run and measure

- One part: `cargo run -r -p cadrs_solidworks --bin cadrs-solidworks -- <file.sldprt>` prints the
  exact body, the history's, and per feature ok / partial / stands in / SKIPPED with notes.
- Tests: `cargo test -r -p cadrs_solidworks` (corpus, configurations, equations, assemblies,
  edges from bodies) and `cargo test -r -p cadrs_sldprt` (feature trees; 9 slow ones).
  - The corpus tests read `~/work/ext/sldprt-research-dump/test files new/`, and skip when it's
    absent.
  - **Never commit corpus files**: the online set is third-party, and the VEX files have no
    licence.
- Public sweep: run the CLI over `~/work/ext/sldprt-research-dump/test files online/*/*` with a
  timeout per part. Count "the history builds the part" (full) and "…standing in…" lines, and
  keep each run per commit to diff which parts were gained or lost.
- Reader tools: `crates/cadrs_sldprt/examples/` (sw_stop, sw_status, sw_obj, sw_tree,
  sw_features, sw_marks, sw_config0, sw_sweep, sw_contours, sw_planes, …).
- Debug switches:
  - `CADRS_SW_TRACE`: archive reads;
  - `CADRS_SW_PLAN_DEBUG`: the planner's decisions;
  - `CADRS_SW_DEBUG`: replay candidates, regions, face-sketch candidates;
  - `CADRS_SW_NO_EDGE_NAMES`: fillet and chamfer edges from the body after only;
  - `CADRS_SW_MATES_DEBUG`;
  - `CADRS_SW_C0_START=n`: Config-0's first index;
  - `CADRS_SW_AB`: opt-in to the 2023+ start-condition rules, see below.

Gotchas learned the hard way:
- **Bisecting:** `git archive | tar -x` keeps commit-time mtimes, so cargo doesn't rebuild. Use
  `tar -m`.
- **Version gates:** a layout fix measured on one version breaks others, so gate every rule by
  `self.version` and A/B it over all parts with an env switch before keeping it.
- **Don't trust names on imported bodies:** a face named only by simple reps (`SurfHow::Simple`)
  is an imported body's, named in another model.
  - Its name isn't this part's to resolve, so fall back to candidates.
  - The VEX configurations test guards this.
- **Flexible tail lengths:** they're settled once per file, so a feature read whole for the first
  time can change how later dimensions read (save and restore the flex map, as
  `face_ref_pln_data` does).

## TODO

Counts are from the last public sweep: how many feature rows end that way across the 137 parts.

### Replay: trees that read whole but don't rebuild in full
- [x] A face sketch with no rotation or offset read (d49566bc's Sketch3): where no candidate
  frame is on a face, `unplaced_face_frame` puts it on the planar face (on the face's plane where
  that is read) where most of its points land, axis-aligned, origin the model's projected. d49566bc
  rebuilds in full (67).
- [ ] 7fa6934e (2024): the 16-zero external-reference rule (25d4a4f6) drops Shell1 from its tree
  (one stand-in more), at bytes the same as 871e670c's, where 16 is right; the misread is after
  it, not found yet.
- [ ] 40e79d45's Chamfer2: SolidWorks' body after it is 0.09 mm narrower in x and 0.19 mm in y
  than anything a chamfer makes; the difference starts in an earlier feature.
- [ ] 6ccc1814's chamfer follows a hole wizard that isn't replayed (its sketch's plane not read).

- [ ] 54b05886/d381ebab's Boss-Extrude3 (up to surface, 4 replayed as blind): the kernel's "open
  shell" failure there (a 5e-8 mm sliver edge one side only) is fixed (`drop_open_slivers`), but no
  candidate builds SolidWorks' body after it yet; its Cut-Extrude4's sketch (feature 10) is not
  replayed.

### Reader: feature trees that read only partly (the biggest lever)
- [ ] The 6 left: 4 version-0 files stop on a top-level reference (05187d94, 065f38b0,
  6ff6c243, 7192bb05; the legacy start search runs and they still meet one). Accepting the
  reference there as in modern streams reads them to the end, but stepping over 12-14 features,
  and replays no better (6ff6c243 one stand-in more): not done. 0739c559 and 4803f393 stop on an
  unknown class index deep in (744347, 841961), after 63 and 62 features stepped over.
- [ ] c613782b now reads 41+ features and takes 8 min 22 s (40 min CPU) to replay alone; in the
  sweep's 4 at a time it was killed once (rc 137, memory). `CADRS_PROFILE=1`: tessellate 563 s
  over 809 calls, meshes and mass properties 343 s, apply 234 s; booleans seconds. The part is
  small (3 × 16.5 × 91.5 mm, 13 faces) yet a 10-face body tessellates in 0.46 s and larger ones
  in about 1 s: why so slow, and whether the replay's trial fits (`pick`) need a full mesh for
  each try (809 of them), are the two leads. Found (`CADRS_DUMP_DIR` now dumps a tessellation
  over 300 ms as `slow-tess-*`; `debug_repro_tess` times one): the slow bodies are the replay's
  trial bodies, 6000 mm long (a through-all or level candidate on a 91 mm part). One of 6 faces,
  a cylinder r 0.5 mm along those 6000 mm, takes 700 000 triangles (3.2 s alone): `seed_grid`'s
  rows for a face straight along v are kept within 64 column spacings and half the face's width
  apart (against Delaunay bridging a narrow strip), so a thin long cylinder gets 4 300 rows of
  145 columns. Fixes: rows by need for a closed straight face (display meshes change: check the
  goldens), and/or no trial body far past SolidWorks' body's extent. The 6000 mm is real:
  Boss-Extrude1's D1 (KeyWords "6000"). The replay reads the active configuration's tree
  (configurations.rs), so it is likely the part's own: a 6 m bar later cut to 91 mm. Not
  checked which. If so the history really meshes 6 m bodies, and the mesher or a cheaper shape
  for trial fits than a full display mesh is the fix. The slow face is a quarter-round fillet
  strip (r 0.5, span π/2) along the 6 m edge, not a whole cylinder: the half-width rule it meets
  is the one against Delaunay bridging a narrow curved strip, so relaxing it needs care (tried
  only for whole turns, which this isn't: reverted).
- [ ] Index drift after a step-over (most "unknown class index" stops): look for the read
  that ended a feature too early or late before the step-over, not at the step-over's delta. In
  096d0504 (2019, now whole) a sketch's last edge ref took a 14-byte tail where 6 zero bytes come
  before the list's end; the sketch then ended 1000 bytes short, the planner stepped over its
  rest (a plane whose data class was defined there) as a slot of its own, and every index after
  it was off. In 0d68d32d (2022) the step over Cut-Revolve1 (12360..15553) gets delta 46 (43 from
  the search's range defs..defs+40, then re-tuned), but AngleDim_c, defined at 14008 inside it,
  is index 1714 (tag `b286`, used 11 times later, each before `0100 0000 5382 0480`), so the
  delta is at least 47 and moRevolution_c, defined right after, isn't 1714. Widening the range
  to +60 picks 47 here (and then Config-0's moFavoriteHandle_c is needed: `skip_to_favorite`
  looks in `pre` only before 2022) but makes 3 other parts read less, the lookup 1 more; both
  reverted. Done since: `delta_fits` checks a delta against the stream (the feature class
  defined right after the stretch: its tag used 4+ times, never before a node and mostly before
  the same 4 bytes, means the delta is short; then the few deltas above are tried, and past the
  usual range when it held only such), and Config-0's moFavoriteHandle_c is looked up in 2022-2024
  streams that define none. 0d68d32d now reads 48 features (27 read, 21 stepped; was 27, 25
  read), its rebuild unchanged, nothing else moved. In 03afebf4 (2024) the same early end: its sketch's
  sgSketch stops at 23750, before a section of about 1500 bytes (empty strings in runs: 24041,
  24045, 24049, …; the sketch has a moDisplayRevolveDim_c) and its chains (moSketchChain_c
  defined at 25287); the planner then steps 23774..25645 as a slot of its own. That section's
  layout is not known yet.
- [x] **2010** (2 public parts): no `ResolvedFeatures` stream; the tree is read from `Config-0`'s
  comments folder on (`feature_archive`), with the shorter pre-2011 node tail. Its lights and
  default planes still step over.
- [ ] **2007** (05187d94): only `CnfgObjs` per configuration: its tree barely reads (the saved body stands in).
- Done 2026-11-29: 2012–2014 OLE2 layouts (version from `History`, node, folders, origin
  sketch, slots past the count, `Config-0` header/looks/planes/atoms), 2022–2023 reference
  surfaces, imported bodies' marks, saved bodies, reference points, 2025 configuration tables,
  flat patterns, point lights, the spec's feature body head, converted-edge blocks; the reader
  is deterministic. Also (later 2026-11-29): 2022-on hole wizards (their sketches' own planes, a
  full node with id −1), sketch chains (a tail of m indices, a string, a count one more than the
  chains), body headers with several op codes, edges named by trimmed segments, 2024 offset
  contours (each after 100000 + a code, the box 10 bytes on). cadmpeg's `docs/formats/sldprt.md` (Apache-2.0) documents many classes:
  check it before decoding one.
- [ ] Remaining stops (63 parts): 42 end on "unknown class index", most after a step-over whose
  index delta was guessed wrong. Fix the first step-over in each part: 27 are sketches
  (`sgSketch` variants: a 2025 converted edge's point backup, bend-lines sketches), 10
  extrusions, 5 cuts (`moICE_c`). `sw_stop <file>` lists them (`skip N: …`).
- [ ] Step-overs that skip bytes holding new objects of known classes shift every later index
  (`skip_to_next_feature` only refuses class definitions): a general inline fallback cost 5
  trees, so it's per class (move face only as a 2018 stream's last feature).
- [x] **2023+ start condition `u32 −1`**: on from 2023 (2026-11-29), once the sketch overrun fix
  removed the two rebuilds it cost: 1759e569 and d2f7f9bd read whole, 7 fewer stand-ins.
- [ ] Sketch planes not read: 31 "its plane (feature N) was not read", 19 "its plane is not read
  yet". The rest of 12 untyped `moProfileFeature_c`, 225c13ed's plane id −1.
- [ ] Placeholders whose class isn't read (17 SKIPPED, 10 stood in).
- [ ] Direct-edit features: `moMoveFace_c` (faces, offset/translate/rotate), `moDelFace_c`,
  `moMoveCopyBody_c` (incl. its `moMateCoincident` form), `moOffsetRefSurface_c`.
  - Every sample sits after a step-over with a wrong index. Fix the earlier stops first (e.g.
    51065319's chain, 0132519a/ca465363 inside `moStock_c`).
- [ ] `moAPattern_c` (fill pattern), `moHelix_c` (3), `moSplit_c`, `moMirrorPattern_c` feature
  lists (4), `moNetBlend_c` (boundary surface), `moTemplateSheetMetal_c` /
  `moTemplateFlatPattern_c`, `moOneBend_c`'s direction and fixed side, `moDome_c`'s faces in 2019.
- [ ] 2022 pattern-of-bodies layout after an op-code-279 body header (0d68d32d's LPattern2; one
  sample). Move Face's op codes 138 and 205 are outside `body_header`'s 101–130 too.
- [ ] Per part:
  - d799e9a3 (2017) stops at class 1528 at 88226.
  - 9494d959: Sketch2's converted-edge list item length (a second reference that is a face or a
    `*Ref_w`, 10 bytes before the entity: reading them reads one feature fewer).
  - 951f2bc1 (2023): a converted-edge block (`u16 4` and edge references after the display
    dimensions' list, with f64 data before) that only the 2020 layout reads; past it the name
    isn't where `name_fits` looks. This is what blocks the 2023–2024 start-condition −1 rule (the
    −1 itself is right in all four parts tried: the next sketch follows it).
  - 822f5572: Boss-Extrude2 reads now (the profile's objects after its contour chooser were
    stepped over as bytes, 13 indices lost); Boss-Extrude3 fails on class 653, never defined.
    Fixed: its sketch's placement read ran 44 bytes past its end into the next feature, and the
    planner dropped that read with no step-over logged (`sw_slots` shows each slot's span). A
    sketch read that runs through a class definition now goes back to its end mark (15
    step-overs to 6 here; 07ff8da1, 273a8d53, 16f99cd7, 8aaecde6 read further). Still open: the
    planner drops a rolled-back read silently; it should log it as a step-over.
  - 09d353a9: a bounding box after an extrude's per-body chooser with a different tail (u16 n
    and n codes 1000xx).
  - e1f38af5, 6ff6c243 (2011 and before): circle dimensions with an entity handle (10 bytes of
    data); a second dimension follows the first with no tail, and what follows the second
    isn't a dimension's tail. Not settled.
  - 636b653d: a cut list's properties end with a count and `moCompFeature_c`s, then a second
    cut list; reading the first exposes the second, and fewer features read.
  - 300f9732 (2014, v7000): the solid-bodies folder's node ends early (a node remainder follows).
  - 31596c7e (2023): Config-0 stops in `moUnitComponent_c`'s face looks (a look's trailer 9 bytes
    on, after zero bytes); taking it there completes Config-0 (49 classes), and with a mark
    record holding component objects after 40 bytes (not 44) Boss.-Extru.1 reads, but the tree
    then steps over 8 features (3 before), and 03764871's Config-0 completes the same way and
    its tree no longer reads whole. A 2021-on Config-0 "completes" as soon as no object follows
    the part's last one, so completeness there is weak evidence; check the classes it gives
    against the tree's own definitions before trusting it. Its Boss.-Extru.3/4 are missing from
    the tree (swallowed by a step-over).
  - 0739c559 (2015): Boss-Extrude1's 0xc21 mark records and component faces.
  - 4febfc67: a scanned point with id −1 placed 2 mm off the revolve axis; don't guess it (the saved body stands in for its revolve).
  - 636b653d: stops at `moTemplateFlatPattern_c`.
  - 4803f393: `moSketchPatternSurfIdRep_c`.
  - 51f01927: the cylinder-tangent plane is blocked by index drift.
- [ ] Config-0: 38 of 126 still incomplete, mostly `uoModelData_c` variants and 2015 headers.
  Only worth it where a tree stops on an unnamed preloaded class. Completing Config-0 for its own
  sake hasn't moved trees.

### Replay
- [ ] 153 "stands in: differs from the body after it". Parts where it's the only stand-in (the cheapest full rebuilds): d49566bc's Cut-Extrude2 (its sketch has no regions), 50af9019's bottom-stopper (no sketch read: a region subset of over 64), chamfers in 40e79d45 (removes twice what any edge set does: a distance-angle on faces not square?), 300d7f07, 6ccc1814 (one edge found), 871e670c's fillet. Mostly extrudes and cuts (sketch geometry,
  regions, ends) after a tree that reads only partly. Tally the first break per part again after
  the reader work.
- [ ] Sweep replay onto cadrs's Sweep: the path is read, the profile isn't. 2f121983's circle
  profile edge isn't named, so try `circle_diameter`, or the edge found against the body after.
- [ ] Move face, from the body after (which faces moved, by how much).
- [ ] Insert Bends sheet metal (1e794aad, 7841a106).
  - A later bend's face must be found after the earlier bends are built.
  - The bend direction isn't settled: try per bend against the final body.
  - The flat sketch has no plane; its coordinates are the plate sketch's.
- [ ] Holes with no rollback mark when something builds after them (4 "where its holes are is not
  read").
- [ ] 22 + 5 "none of its edges was found": edges named in another model, or the body after not
  read.
- [ ] Up-to-surface ends at a non-planar or non-parallel surface: 118a3cb0 comes within 0.06 %
  with another face count.
- [ ] 72b08e3e Boss-Extrude2 adds nothing: its 4 read contours are strips Boss-Extrude1 already
  extruded, extended 11 mm from the same plane. Check the kernel's union of a boss overlapping on
  a shared start face.
- [ ] 51f01927: its pentagon and circles meet only at points and tangents. cadrs's region builder
  must handle degenerate regions.
- [ ] Variable fillet in 2f121983: middle radii, or the radius-to-vertex order (stands in).
- [ ] Draft faces on imported bodies (db8a97e2, 273a8d53's Dépouille1): there's no body after to
  compare.
- [ ] Wrap: type `moEmboss_c`/`moWrap_c` in the reader and replay onto cadrs's Wrap.

### Other formats through CADIR (`cadrs_cadir`)
State 2026-11-29 (cadmpeg's corpus): FreeCAD 46 of 53 histories rebuild their saved body (9
before; 4 of the 7 left have no body: sketches, drawings), Fusion 72 of 77 (none before). cadmpeg types sketches, datums, extrudes and revolves;
what it leaves `unresolved` is built from CADIR's native layer: FreeCAD's objects and properties
(`fcstd.rs`: Pad, Pocket, Revolution, Groove, boxes and cylinders, Part's Cut/Fuse/Common, a
stored shape that is the only body), Fusion's parameter scopes
(`f3d.rs`: extrudes with their regions, solid or surface; combines, also into a new component;
work planes; fillets; rectangular and circular patterns; mirrors; body removals; revolves and
lofts, solid or surface; copy-paste keeping the bodies' place; mesh conversion as an exact copy).
What a Fusion record doesn't settle (a revolve's axis, a pattern's seed and suppressed instances,
regions it names by curve ids not found, a loft's sections) is chosen against the saved body;
a sheet result is compared by area. Shared: B-spline sketch curves as Bézier pieces, linear
patterns. The app imports `.f3d` and `.FCStd` dropped on the documents page as new documents
with history (checked headless with `drop-file`).
- [ ] Fusion, the 5 left: `extrude_two_sided_signs` (Extrude5/6's distances now from the
  parameters they own, Extrude7's taper as a draft, two-sided sides signed: all 9 build, but
  56886 mm³ and 42 faces against 48683 and 50; neither −against..along, |against|, nor
  against..along on the normal gives it, so something else differs too), `strip_cut` (a cut's regions not found, and it isn't the last
  feature, so the saved body can't choose them: its record has 3 `atomic_regions` (loops of
  curves 138/121/129/132/118/126, 141/126/138/132/118, 138/135/132/121/129) and one `regions`
  entry (132, 138, 135, 141) matching none of them exactly; `f3d_regions` reads `regions` only,
  and how a pick relates to the atomic regions isn't settled from this one file), `1WireRGBWController` (the kernel's fillets).
  `compute_identical`/`compute_optimized` save Fusion's "identical"/"optimized" pattern
  shortcuts (instances not recomputed against the part): cadrs computes each instance, the
  accurate result, and does not copy the shortcut.
- [ ] FreeCAD, the 3 with a body left: `core_operations` (PartDesign datums, Draft, Hole,
  LinearPattern; Part's Extrusion, Revolution, Loft, Sweep, Mirroring, Fillet, Chamfer,
  Thickness), `product_assembly` (an assembly: rotated, nested, external and arrayed
  occurrences, a joint), `core_design_product` (an occurrence and a spreadsheet; the saved
  body's volume doesn't add up from its objects yet). Done: fillets and chamfers (edges off the
  saved body), stored shapes from their own `.brp`.
- [ ] Our SolidWorks reader in the fork, so CADIR carries what `cadrs_sldprt` reads (through
  CADIR today: 1 of 60 public parts' histories rebuild; `cadrs_solidworks`: 142 import, 68 full).
  Done: the reader is in the fork as `crates/cadmpeg-sldprt-tree` (lib `cadrs_sldprt`, a copy;
  changes go to cadrs first), branch `cadrs` a64e818e1. Next: cadmpeg leaves extrudes (75 of 40
  parts), fillets (74), chamfers (31), patterns (28) `Unresolved` because its decoder makes no v10
  record for them (`ir.model.features`), so `design_v11`'s projections never see them. The seam:
  in `decode.rs`, before `design_v11::project`, a v10 `FeatureDefinition` for each such feature
  from our tree (matched by name; cadmpeg's ids are `sldprt:model:feature#<stream>:<n>`), which
  the existing projections then type. Then `cargo update -p cadmpeg-registry` here.
  Plan, from a read of the fork (2026-11-29): the codec's own typed features come from
  `cadmpeg-codec-sldprt/src/resolved_features/operations.rs` (with `profile_data.rs`,
  `extrusion_start.rs`, `dimensions.rs`), as v10 `FeatureOperation::Extrude { profile:
  ProfileRef, direction, start, extent: ExtrudeExtent, op, .. }` in `cadmpeg-ir/src/features.rs`;
  `design_v11::extrude` then projects those (`swept.rs`, `profile_check.rs`). For each feature it
  leaves `Unresolved`: find ours by name (`cadmpeg-sldprt-tree`), map its sketch to the codec's
  sketch id (`ProfileRef::Sketch` of the codec's `ir.model.sketches`, matched by name), its depths
  to the codec's `ParameterId`s (the KeyWords dimension names, `D1`…), its end condition to
  `ExtrudeExtent`/`LinearTermination`, and build the record; extrudes first (the largest group),
  then revolves, fillets and chamfers (their edges: the codec's topology names, the hard part).
  Measured 2026-11-29 (`cadrs-cadir` over the public corpus, the fork at a64e818e1): 3 of 141
  histories rebuild through CADIR. Its rows: 469 "not typed by cadmpeg" (the port's work), 443
  datum planes not imported (cadrs_cadir's, but sketches place themselves by their own frames,
  so only the history's look), 205 sketches with entities not drawn, 123 default points, 115+48+16
  imported bodies untyped (`Importée`, `Surface-Imported`, `Imported`), 60 cuts that reach no
  part, 22 sketch regions gone, 21 through-alls with no part ahead.
  Traced: `design_v11::project` (and so its extrude projection) runs only where the part has
  both a rollback and equation managers (`decode.rs`, the two `project_design` calls); in other
  parts (4803f393) the design layer is the timeline's classification alone (`design_v11::tree`
  → `operation::operation`), every extrude `Unresolved`. Our tree has to reach both paths.

### Kernel
- [x] Some saved bodies' exact volume is 0 (543861c9, 3c4752f1): not a cadrs bug. SolidWorks
  saved them open: their Parasolid regions aren't solid, and sewing their faces
  (`surfacing::sewn_solid`) doesn't close them at any tolerance up to 0.05 mm. The import compares
  such a body by its mesh's volume.
- [x] `cadrs_core/tests/shell_opening_blends.rs` (3 tests, "the boolean left an open shell"):
  a rounded corner's sphere had its seam edges unsplit where the cylinders and planes beside it
  had them split at a point, so they didn't pair. Fixed in 99a74b7e (`split_at_open_vertices`,
  before the shells are assembled); the slow sweep in that file passes too. Why some earlier
  builds passed (the note that it followed the machine's state) was not found.
- [ ] 871e670c 圆角2: "the boolean built a face that doesn't close: p-curve gap" after a local
  fillet (no longer reached: its tree reads differently since the 2024 reader fixes).
- [x] 4803f393: a fillet of radius 11 (and a chamfer) failed in their subtraction, "p-curve off
  the edge by 1.707e1": the stand-in bodies before them (SolidWorks' saved body, through STEP)
  came in invalid. A face on a closed but unclamped B-spline (du 3, closed in u, two rims, no
  seam) got its missing seam where its first loop started (u 0.366), so its p-curves ran on past
  u = 1, where such a B-spline is extrapolated. Fixed in 0002d98d: the seam at the range's end,
  the loop split where it crosses u0. Its stand-ins' STEP all import valid (`debug_check_step`);
  its fillets and chamfer build (no full rebuild yet: 16 stand-ins, as before).
- [x] 0739c559 and 2f121983's stand-ins came in invalid (edge ends 0.03 mm off their vertices, a
  loop crossing itself in uv: Parasolid's tolerant geometry through STEP): an imported part that
  fails `Body::check` is healed with `heal::same_parameter` (3045ecdc), kept where that leaves
  fewer problems. Stand-ins 22 -> 15 and 15 -> 13; the sweep's kernel failures 19 -> 16.
- [ ] The other kernel failures in the latest sweep (16): 0739c559 (draft corners, fillet
  overlaps), 2f121983, 361e7dbb (a draft's p-curve gap, a fillet too large), e8c40c25 (fillets
  along tangent faces). Their stand-ins import valid now (`debug_check_step` on
  `CADRS_SW_STEP_DIR`'s files), so these are the operations' own; several are the replay's trials
  on edge sets SolidWorks didn't pick. e8c40c25's Fillet1 (r 1.25, 20 edges found off SolidWorks'
  body after it): each edge alone fillets but edge 260 ("a fillet's rail doesn't split its
  face"), and the 19 others together remove 252.1 mm³ where SolidWorks' fillet removes 216.8: the
  edge set is too large, and no one edge's share (0.8 to 41.9 mm³ alone) makes up the difference.
  (`debug_repro_fillet` on a `CADRS_DUMP_DIR` dump, `CADRS_REPRO_EDGES` one at a time.) All 20
  are off SolidWorks' body along their length (at a quarter, half, three quarters: a stricter
  `edges_gone_after` keeps them all), so they are rounded there. Its KeyWords give one radius
  (D1 R1.25), so not a multiple-radius fillet as far as read; why SolidWorks removes 35 mm³
  less is not found (the edges' corners blended otherwise?).
- [x] 54b05886: "boolean left an open shell" (a 5e-8 mm sliver edge one side only): dd809c88
  (`drop_open_slivers`).
- [ ] head_face: comes in as a sheet. Its file is contradictory; SolidWorks' own export would
  settle it.

### cadrs features still missing for SolidWorks parts
- [ ] Boundary surface (`moNetBlend_c`).
- [ ] Non-planar wrap targets beyond cylinders; elliptical dome indents (zero-thickness rim).
- [ ] A 3D sketch constraint solver (3D sketches import as fixed curves).
- [ ] Help pages for the dome, wrap and 3D sketch dialogs (the app logs "no documentation page").

### Assemblies and the app
- [ ] Assemblies with parts that don't rebuild: each part keeps its exact body; mates are
  replayed. Check large assemblies for speed.
- [ ] A progress indicator for long imports: some parts take over 2 minutes; the CLI times out at
  180–300 s.
- [ ] The test documents created in the user's library during development (about a dozen): offer
  cleanup.

## Sources and licences
- [solidworks-converters](https://github.com/blussyya/solidworks-converters) (Apache-2.0, JS:
  container, XT reader, STEP writer), [sldprt-format-research](https://github.com/blussyya/sldprt-format-research)
  and [sldprt-research-dump](https://github.com/blussyya/sldprt-research-dump) (Apache-2.0 code,
  CC-BY-SA notes): ported and credited in each crate's `NOTICE`.
- cadmpeg (Apache-2.0): an alternative importer, behind `native-import`.
- next.BREP.io's SolidWorks code: ideas only, never copied (contribute-back licence).
- brepkit (AGPL): ideas only.
