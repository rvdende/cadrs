# #446 Onshape import: gaps from importing 65 real documents

## The three questions

1. **What problem did they have?** Importing their own Onshape documents, 63 % of features come
   whole. The issue lists what is lost, by how many Part Studios it touches.
2. **Does solving it serve cadrs?** Yes: people arrive from Onshape, and a part that imports with
   the wrong shape can't be made.
3. **The best way?** Piece by piece, largest first, each checked against Onshape's own numbers.

## Pieces

- [x] Extrude with draft (31 Part Studios, the largest): imported, each end's own.
  - Onshape's draft leans **out** by default and in with "Opposite direction"; a cut drafts the
    same way; Symmetric drafts each half; the second end has a Draft of its own, none unless
    ticked. Measured on a test document made for it
    (`crates/cadrs_onshape/tests/fixtures/extrude_draft`): a r 10 x 10 mm cylinder at 5 degrees
    is 3424.46 mm3, 2874.75 opposite, 3141.59 plain. All eight of its parts import to Onshape's
    volume.
  - cadrs's draft leans **in** by default, the other way round. The owner: "we flip the imported
    value from onshape, so we dont break existing files for users". So cadrs's meaning stays
    and the importer turns the flip.
  - The second end: `ExtrudeFeature::second_draft` is the first end's (`AsFirst`, the default
    and what every extrude did before, so existing documents keep their shape), none, or its
    own. The dialog's row under Second end position shows the first end's until it is changed
    there (`fix/01`), then its own angle and flip (`fix/02`), or none (`fix/03`).
  - `fixtures/cnc_machines.cadrs` regenerated: only its four machine keys differ (a hash of the
    source's features, which gained a field).
- [x] Variables (10): `assignVariable` is a cadrs Variable feature, and what used it keeps
  Onshape's expression where cadrs reads it to the same value (`#tall*2`, a sketch dimension's
  `#side`, a pattern's `#count`); otherwise the value, as before.
- [x] Up to vertex (4): a model vertex, a merged one, or a cap's corner over a sketch point. When
  the model differs earlier and the vertex found doesn't rebuild, Onshape's stored depth is used
  and the report says so.
- [x] Start offset to an entity (9): to a plane, a parallel flat face or a vertex, as the blind
  offset to where it is (cadrs has no start offset to an entity; the report says so).
- [x] Full round fillet (5), feature and face patterns (2).
- [x] Solid loft to a point or with wire profiles (4).
- [x] Composite parts (2): a closed Composite feature over the file's parts; Derived takes the
  composite and not its members beside it.
- [x] 3MF (2): `cadrs_core::threemf`, a new Import format (File > Import takes it too): the
  mesh, in mm, with components, item transforms and base material colours.
- [x] Enclose (1): cadrs had no such feature. `EncloseFeature` (surfaces that close a volume
  are sewn into the solid; New / Add / Remove / Intersect, Keep tools, Merge scope), in the
  Thicken button's menu with its own icon (`fix/04` to `fix/06`), documented in the help.
  Planes and faces of solids as walls are not taken yet: the import says how many it left out.
- [x] Up to face (10): of the 10 notes left in my corpus of 117 documents, 3 are the blind
  depth past the face's edges (right shape, said so), 6 follow from a feature that failed
  earlier (a skipped Transform or sketch), and 1 was a flat model face extruded up to a default
  plane, now blind to the plane.

All of it is checked on an Onshape Part Studio drawn for the purpose
(`crates/cadrs_onshape/tests/fixtures/import_gaps`, `tests/import_gaps.rs`): its eight parts
rebuild to Onshape's own volumes. Across the 117 documents: 1961 -> 1971 features whole, 276 ->
268 partial, 174 -> 172 skipped, no document worse (before Enclose and the plane end).

## Second round (branch `issue-446-kernel-and-links`)

Measured by importing all 117 documents for real (a dry run can't resolve Derived features from
other documents): 2082 features whole, 247 partial, 82 skipped on main after #455.

- [x] A fillet's cross section and measurement. Onshape keeps a conic's or curvature's radius
  in `nonCircularRadius` and a width in `width`; the import read `radius` (the circular one,
  which Onshape keeps but doesn't use) and made every fillet circular.
  - Onshape's Magnitude is not what cadrs's was. Sampled on the test document at five
    magnitudes: its section's middle lies exactly `magnitude` of the way from the contact
    chord's middle to the corner; cadrs's inner poles reached `magnitude` of the way, which at
    0.5 takes 35.4 mm3 off 10 mm of a r 4 edge where Onshape takes 26.1.
  - So the kernel has the quintic given by its middle (`FilletProfile::CurvatureShoulder`:
    within 0.2 mm3 of Onshape's at all five), and `FilletFeature::magnitude_at_middle` says
    which a fillet means: true for new and imported fillets, false for documents saved before,
    which keep their shape.
- [x] A sketch region bounded by every edge Onshape names wins over one with half of them that
  the edges' sides favour (two wedges touching at a point made the sides disagree; the wrong
  region was extruded and two fillet edges were lost with it).
- [x] An extrude's cap is found by that extrude's own cap name on a face a boolean merged from
  several (another feature's cap on a face that also had a side of the extrude was taken for
  it, and the fillet went on the wrong edges).
- [x] `qCreatedBy(id + "<feature>", EntityType.BODY)`: the bodies a feature made, as a feature
  written through the API or by a custom feature selects them.
- [x] A mate connector on an edge (matched by Onshape's points on the edge, from the scraped
  geometry ids) and on a sketch circle's face. 7 of the 14 connectors without an origin now
  have one, and the Transforms and sketches after them follow.

- [x] A rotation about an edge or a face's axis turns the way Onshape's did. The edge's
  direction is Onshape's to choose and isn't in the document, so both ways round are tried and
  the one that puts more of the moved or copied parts on vertices of Onshape's finished model
  (`bodydetails.json`) is kept. One document: 3 whole and 17 skipped -> 21 whole and 2 skipped.

After it: 2102 whole, 228 partial, 81 skipped before the rotation fix (which adds 18 whole in
its document); no document worse.

Still open, each traced to its cause:
- A 2 mm fillet along the edge between a curvature fillet and a plane tangent to the cylinder
  under it (document 621006f6, Fillet 2): the kernel's ball runs back on that edge.
- #457's chamfer over a fillet: with the fillet imported as the curvature one it is, the face
  beyond is a spline surface of revolution, which `rim_blend::cut_over` doesn't take, and the
  lip is back (85 mm2). Belongs with #457's follow-up (Onshape's tangent rule).
- A region Onshape names by a sketch line and edges of the face on both sides of an imprinted
  edge (58343f51, Sketch 5's plane), and regions of a sketch whose constraints conflict
  (4544df73).

## Not done here, and why

- **Kernel rebuild errors** (fillet 21, extrude remove 10, a loft that hangs): they need the
  failing geometry. The reporter offered small test documents; asked for in the issue comment.
  Each is a kernel issue of its own once there is a case to trace.
- **Sketches losing their link to model edges** (44): traced over the corpus. Of 293 model
  edges not found, 248 have no cadrs edge, vertex or extension at Onshape's hint points at all:
  the model differs there because an earlier feature failed (27 times a mate connector whose
  origin wasn't translated, so its Transform is skipped). About 35 are real matching misses. So
  the count falls with the features above more than with matching; a distance to a round edge
  now finds it.

## Interface

Enclose is a new tool (a feature, not a bugfix): one more row in the Thicken menu, a dialog like
Thicken's. Nothing that existed moved. 3MF is one more file type in Import.

### Third round

- Fill's Add joins the fill to an open surface (it only merged when the result closed a solid).
- An extrude's swept edge is between two of its sides, not a surface's open rim. Extrudes only:
  a loft's or a sweep's rail is such an edge (the race car document's Sweep 1 said so).
- Thicken: Onshape's side of an extruded curve faces the curve's direction crossed with the
  extrude's, cadrs's the other way (built in the test document: Shade, Fin a, Fin b). The
  importer turns the arrow for extruded surfaces; saved cadrs files keep their meaning.
- Corpus: 2125 whole / 221 partial / 65 skipped (main 2082 / 247 / 82), no document worse.
- A single-document import can't be compared with the corpus run when it derives from other
  documents (pibox): its Derived parts aren't in a fresh store.

### Fourth round (branch `issue-446-sketch-links`, PR #461)

- Variable Studios come as cadrs Variable Studio tabs and the Part Studios follow them, so
  formulas stay formulas; a distance to a model edge given as a formula finds its edge.
- Sketch ellipses, with their major and minor diameter dimensions.
- `SILHOUETTED`: the constraint names the face by a bare id and the line may be a trimmed
  piece, so the importer looks for the silhouette of a curved face the line lies along (a face
  has two; each line gets its own) and adds it as a linked construction line.
- Sketch regions: two regions bounded by the same curves (a ring two lines cut) are two picks,
  not one twice; a query listing only model edges means the region the imprinted face outline
  bounds by itself, where the sketch's own lines only reach into it.
- Built in the test document: Sizes (Variable Studio) and Plank, Oval, Sketch silhouette. The
  region cases need history queries the API can't author by hand: the corpus covers them.
- Left: cadrs keeps a seam where two picked regions meet (9 faces where Onshape has 6, same
  volume): faces are named after their region. Not changed here.
- `CADRS_ONSHAPE_DEBUG_AFTER=1` prints the parts after every feature.
- A linear pattern along an edge: which way the edge runs is Onshape's to choose, so both ways
  are tried and the one that lands on Onshape's finished model is kept (as a rotation about
  an edge already was). 23 more parts match.
- A region query naming a boundary the sketch's later curves have cut in pieces means all the
  pieces (the bracket document then matches whole).
- Corpus: 2141 whole / 209 partial / 61 skipped; 2881 of 3577 parts match Onshape (2855 when
  this round started), no document worse.
- Traced in the fifth round: document 4544df73 (fan stand).


### Fifth round (branch `issue-446-cut-faces`)

The fan stand document (4544df73), followed feature by feature against Onshape's model at each
step (`bodydetails?rollbackBarIndex=N`):

- A sketch on "a region of another sketch" whose face a later feature cut in two: the sketch
  goes on the piece its own geometry lies on (pieces of the same face only: same feature, same
  origin, another `split`), not on piece 0.
- "All the pieces of a split region" is not meant when every edge the query lists is a sketch
  curve and the whole has more drawn curves around it than that (Onshape would list them all):
  then the region is a smaller one. (With face edges in the list the whole can have more:
  pibox's divider.)
- A curve the query lists several times bounds the region along that many stretches (a circle
  along a ring between twelve notches): the one region with that many pieces of it, unless a
  region is bounded by exactly the named curves (cadrs has in one piece what Onshape lists
  in two).
- The pieces a face edge cuts a circle into don't all run the circle's way, so their sides
  can't always be read: when the sides rule out every region bounded by exactly the named
  curves (and by as many curves as the query lists edges), the closest of those is taken
  rather than a region with fewer of the curves.
- `CADRS_ONSHAPE_DEBUG_REGIONS` says which rule answered a region query (`REGION by …`), and
  `CADRS_ONSHAPE_DEBUG` where a sketch went on another piece of its face (`PLANE … on piece`).
- Result: 16 whole / 5 partial / 12 skipped → 29 / 4 / 0; both parts' volumes now equal
  Onshape's (`fan_stand` still counts 86 faces to 83: the seams between picked regions).
- `CADRS_DUMP_PARTS=1` makes `rebuild_dump` print every part's volume and box after each step.
- Corpus: 2156 whole / 208 partial / 47 skipped (2141 / 209 / 61 before); 2883 of 3577 parts
  match; no document worse, and the volumes that moved all moved towards Onshape's (light
  mount, AR4 actuators, cable mount, pedal mount).
- Seen and left: babygatefix Sketch 7 is drawn on a surface extruded from two collinear lines,
  seen from the side cadrs calls its back. A sketch on a face takes the face's own normal, so
  this needs a flipped face plane in the sketch model, not an importer change.

### Sixth round (branch `issue-446-selections`)

- An extrude's start offset: Onshape measures it along the sketch's normal whichever way the
  extrude goes, cadrs along the extrude's direction. The importer converts (flip when the two
  flags differ); cadrs's field keeps its meaning. A cut that started 25 mm above its sketch
  and ran down had started 25 mm below (3030 cable tie: its chamfer's edge was the cut's floor).
- `OFFSET_FACE` of a Shell (the inner face offset from the face a sketch line swept): cadrs
  names it as another piece of that face, so it is the piece in a parallel plane that isn't the
  one through the line (22mm switch bracket's chamfer).
- A corpus run timed out a rebuild ("its rebuild hung or crashed") while a cargo build ran
  beside it: compare runs made with nothing else on the machine.
- Seen and left: POWER SUPPLY's Transforms take their axis from a line of a Derived part's
  sketch (cadrs's Derived brings parts, not sketches); Pico2's from an imported file's edge by
  Onshape's own tag.
- Corpus: 2158 whole / 208 partial / 45 skipped; 2885 of 3577 parts match; no document worse.

### Seventh round (branch `issue-446-mate-origins`)

- A mate connector on an entity only Onshape's own tag names (an imported file's) is placed by
  where Onshape has that entity. The final model no longer has it once a later feature moves
  or changes the body (new ids), so the importer first reads Onshape's model as it was at the
  connector: `rollback/bodydetails-<nn>.json` (the convention sketches already use). ESP32
  Wemos MINI32: its three connectors and the Transforms that follow them import (53 / 3 / 0 →
  56 / 0 / 0, parts 1/6 → 3/6).
- A Part Studio of hundreds of imported bodies gets its body details cut short (221 of 361
  bodies): the owner part's own details, `parts/bodydetails-<part id>.json`.
- `tools/onshape/scrape.js` fetches both for every mate connector whose origin's ids the final
  details lack (`scrapeConnectorStates`).
- `bodydetails?rollbackBarIndex=N` is the model with the N features above index N: just before
  feature N. `features-geometry.json`'s `geometryIds` are of that state.
- Left: pibox's connectors (its model differs before them), and a connector on a derived
  part's imported face in d4_desk_device_test (its Derived feature isn't matched).
- Corpus: 2163 whole / 203 partial / 45 skipped; 2887 of 3577 parts match; no document worse.

### Eighth round (branch `issue-446-sketch-from-behind`)

- A sketch on a surface from its other side (babygatefix: a sheet extruded from two collinear
  lines, with a sketch and a hole on it). A surface has two sides; cadrs's sketch on a face
  took the face's own normal only. `FacePlane::back` (cadrs_sketch; absent in files from
  before, so they read as they did) takes the face's frame with `u` reversed, each
  regeneration. The importer sets it for a face of a surface part whose plane matches
  Onshape's only that way. No interface for it yet: picking a surface's face in cadrs still
  draws on its front.
- babygatefix: 12 / 3 / 2 → 14 / 3 / 0 (Sketch 7 and the hole on it).
- Corpus: 2165 whole / 203 partial / 43 skipped; 2887 of 3577 parts match; no document worse.

### Ninth round (branch `issue-446-open-regions`)

3030_angle (9c8239a6), traced with Onshape's model at six steps and its mate connectors'
frames (FeatureScript `evMateConnector`): 31 / 5 / 4, parts 2/5 → 39 / 1 / 0, parts 5/5.

- **A connector's axis along an edge runs the way Onshape has the edge**: body details'
  `startPoint` to `endPoint` (checked on four axes against `evMateConnector`). cadrs takes its
  own edge's direction, which is whichever way it was stored. Where Onshape's model has the
  edge between the same two points the other way round, the importer turns the connector:
  primary reversed is its flip, secondary reversed two quarter turns (`edge_against_onshape`).
  Two wrong connectors cancelled in one Transform and not in the next, which put a part 100 mm
  off and broke everything built on it.
- A sketch whose plane is found by where it lies (not by its query) also goes on the back of a
  surface's face (the eighth round's `FacePlane::back`).
- A face told from the other pieces of a split by its neighbours (`TOPOLOGY`): a neighbour
  next to none of the candidates is left out instead of emptying the choice (the first piece
  was taken then, here the wrong one of two).
- `rebuild_dump`: `CADRS_DUMP_PARTS` also prints connector frames; `CADRS_DUMP_FACES=x=-19`
  the flat faces in a plane with their loops.
- Onshape, read-only FeatureScript through the tab (`POST …/featurescript?rollbackBarIndex=N`,
  body `{script, queries: {}}`, `X-XSRF-TOKEN`): `evMateConnector`, `evVolume` per body at a
  step. Volumes at steps found the feature that differed at once.
- A connector on a part a later feature moves needs Onshape's model at its own step to be
  turned (the final model has the edge elsewhere). With only some of a document's connectors
  turned, errors that cancelled stop cancelling (desk_current_sensor_gadget's mountings went
  2/5 → 1/5 until the three states were fetched, then 3/5): the scraper fetches the state for
  a connector's axis edges as for its origin.
- `evMateConnector` on the final model gives a moved part's connector where it ended up, not
  where it was made: only unmoved ones compare.
- Corpus: 2173 whole / 199 partial / 39 skipped; 2891 of 3577 parts match; no document worse.
- Left in mountings: mount_v2 is still placed off (it was before, by another amount).

### Tenth round (branch `issue-446-pibox`)

pibox's piboxv7 (df6273bc), 13 of the corpus's 39 skipped features, all behind one mate
connector: 46 / 19 / 13 → 62 / 11 / 5.

- **A mate connector on a sketch region** (Onshape: the region's centre, the sketch's axes).
  cadrs had a connector on a sketch point or curve only: `ConnectorOrigin::SketchRegion
  { sketch, seed }` (cadrs_core) is the smallest region around the seed, at
  `Region::centroid` (cadrs_sketch; of its polygons). Where the sketch's own curves bound no
  region around the seed, the flat face in the sketch's plane around it: a sketch with nothing
  drawn on a face has that face for its region in Onshape, and none in cadrs (S21.1). No way
  to pick one in cadrs yet; the importer makes it (through `face_region`).
- **A sketch with nothing drawn, placed by where it lies**: every face in its plane scores the
  same, and the first won (a derived knob's, not the shell's). Now one of a feature the
  plane's query names (`refs::operations`).
- **A region that is a face, named by model edges that are not imprinted on the sketch**
  (cadrs imprints the edges of the face the sketch is on, Onshape those of every face in its
  plane): the named edges' middles say which face.
- `CADRS_ONSHAPE_DUMP_ELEMENT=<element id>` dumps that Part Studio's features only;
  `CADRS_ONSHAPE_DEBUG` prints each imported connector's frame.
- **Left, and why the connector is still 50 mm off**: Onshape's `evMateConnector` has it at
  (0, −50, −15), on the lamp base's wall; cadrs has no such wall. Extrude 3 extrudes the
  region inside the thickened shell's rim, which Onshape has as one ring face with a hole.
  cadrs's Thicken leaves the rim in several coplanar faces (one L of two sides and the
  corners, two 0.8 mm strips), so no face has that hole and the extrude takes one piece of
  the rim. The kernel's thicken should merge the rim (`unify_faces`); not done here. Extrude
  2 (the lamp mounts, added) also changes no volume in cadrs.
- Corpus: 2189 whole / 191 partial / 31 skipped; 2892 of 3577 parts match; only pibox changed.

### Eleventh round (branch `issue-446-thicken-rim`)

pibox's piboxv7 again: 62 / 11 / 5 → 67 / 11 / 0, lamp_shade exact (30395.1 mm³). No kernel
change: the tenth round's guess (Thicken leaving the rim in pieces) was wrong. The importer
gave Thicken one of the four corner fillets, the faces didn't close a sheet, and Thicken fell
back to a slab per face.

- **Thicken: picks cadrs can't tell apart.** Onshape names each face of a fillet by the edge
  it rounded; cadrs's query finds all four for each. As many picks as the faces they all match
  are those faces (`surfacing.rs`).
- **A region inside a hole of the sketch's face** (`hole_region`), tried where the region
  cadrs finds by the query's edges can't be Onshape's (`outline_unnamed`: the query names none
  of its outline, or leaves out a drawn curve of it): the hole that alone has an edge for
  every named one, else the hole with most of them (Onshape names neighbouring edges too).
  Extrude 3 (posts inside the wall) and Extrude 8 (the floor inside it) are these.
- Checked against Onshape's volume of the lamp base after each feature (FeatureScript
  `evVolume` with `rollbackBarIndex`, read only): equal after Extrude 3, 4, 8, 9, 10,
  Boolean 1 and Extrude 11 (16892.3, 15737.8, 34568.7, 32683.8, –, 35698.9, 37076.4).
- `rebuild_dump`: `CADRS_DUMP_FACES=all`, `CADRS_DUMP_FEATURE=<step>`.
- Corpus: 2194 / 191 / 26; 2893 of 3577 parts; only pibox changed.
- **Left in the lamp base** (67152.5 vs 76642.2 mm³), Onshape's volume after each:
  Extrude 12 ends up to a face, blind in cadrs (39679.7 vs 39390.5); Extrude 13 removes
  1827.8 and nothing in cadrs; Extrudes 20 to 22 add 1608.6, 3884.2, 3884.2 to the lamp base
  (plates 90 × 10.5 or 25.4 × 1.7) where cadrs makes three 90 × 70 × 1.7 parts; Extrude 23
  with Fillet 3 adds 5399 against 3800.

### Twelfth round (branch `issue-446-own-swept-faces`)

The four lamp base differences the eleventh round left were all one thing: which face or edge
a query means where the lamp base's wall (an extrude of faces, down from the thickened
shade's rim) has an outer and an inner side over the same sketch line. In `eval.rs`:

- **The operation's own faces** in the by-place fallback for a swept face
  (`swept_by_geometry`): it took every face in the plane the sketch line swept, the shade's
  wall above the rim with the base's below it.
- **The far side of a Thicken** (`thicken_offset`): a Thicken has two edges at an open end
  for each edge of its sheet, and Onshape's `CAP_EDGE` of it says which (`isStart`: the
  sheet's own side; else the far one). A face or cap edge derived from the far one is looked
  for the thickness away from the sketch line.
- **A cap's edge** is between the cap and a wall of the same operation (not the rim of a
  hole a later feature cut through the cap); for an extrude of faces, whose walls are named
  after edges and not sketch curves, the edge along the wall the query's curve swept, at the
  profile's plane for the start cap and away from it for the end cap.
- Lamp base against Onshape's volume after each feature: 39680.0 / 39679.7 (Extrude 12),
  37852.2 / 37851.9 (13), 43290.0 / 43289.7 (17), 44898.7 / 44898.3 (20), 48782.8 / 48782.5
  (21), 52667.0 / 52666.7 (22), 77520.4 / 77520.2 (25), 76642.4 / 76642.2 at the end.
  Mate connector 5 at (0, 50, −30), where Onshape's mount ends up.
- Corpus: 2195 / 190 / 26; no document worse; piboxv7 68 / 10 / 0, AR4 tool changer 3 of 7
  parts (2).
- Left in piboxv7: the three knobs 0.5 % off (derived at the current state, Onshape pins a
  version).

### Thirteenth round (branch `issue-446-symmetric-end`)

- **bmw i3 vent**'s Derived names a Part Studio of a document that was not in the corpus
  (`0f836132…`, "BMW i3 phone mount"): scraped, so the corpus is 66 documents. Its five
  skipped features all followed from the Derived having nothing.
- **An extrude whose end is `SYMMETRIC`** (older documents; newer ones say `BLIND` with a
  `symmetric` flag) came in one-sided, half the part. Read as symmetric (`import.rs`). The
  phone mount's intersecting loft then finds its profiles (they close against the body).
- Corpus: 2217 / 199 / 23 over 66 documents; the 65 others unchanged. bmw i3 mount 7 / 2 / 0,
  4.0 % off (its source's "Fine fillet lug" fails in the kernel, and the source is derived at
  its current state, not the pinned version).
- Left in the new document: two Rib features (cadrs has no Rib; on the stalk, which the bmw
  mount does not derive), three fillets the kernel fails, an Extrude up to a vertex, a
  Boolean's offset.

### Fourteenth round (branch `issue-446-derived-sketch-axis`)

Picks through Derived features, a hole on mate connectors, and centurion_remote's surface
sweep round a path with sharp corners, which needed the kernel.

Importer (`features.rs`, `eval.rs`, `import.rs`, `raw.rs`):

- **Through a Derived**: a sketch curve picked as an axis or direction through a Derived
  (`derived_sketch_curve`, adding the sketch to the Derived's selection when it isn't);
  derived parts picked by their source's bodies (`derived_bodies`); old-style Derived
  features, which name their source in `buildFunction`'s namespace (`derived_namespace`).
- **Picks by import tag** that share their candidates take them all (`parts_param`).
- **A translation along a line Onshape names by its own tag** (`solve_translation_line`):
  the straight edge of a moved part that carries the parts to where Onshape's final model
  has them.
- **A hole on mate connectors** (`locations` of `BodyType.MATE_CONNECTOR`, the connectors
  being the Hole's `subFeatures`), and its start plane (`startStyle PLANE`).
- **A cap edge picked by its profile's sketch curve** (`cap_edges_from_profile`).
- **A sweep's face of one profile curve along one curve of its path** (`sweep_faces_along`):
  of the faces named after the profile curve, those along the path curve; a closed path's
  first piece, split by the profile, is both its parts.
- **A fill's own face** (`FILL`): the one named as its cap, also when the fill closed the
  surfaces round it into a solid.
- Onshape documents are rebuilt by Onshape's rules (below): `cadrs-onshape` and
  `rebuild_dump` switch to them at start.

Kernel and core:

- **Onshape's rules** (`KernelRules::Onshape`, `tol.rs`): Parasolid's tolerances and union
  (`Parasolid` stays, now documented as Parasolid's own, as SolidWorks has it), and where
  Onshape's features do more than Parasolid's operations, Onshape's way. The app keeps
  cadrs's own rules.
- **A surface sweep round sharp corners of its path** is one sheet by Onshape's rules: each
  open chain of the profile closed by a chord sweeps a solid joined at the corners, and the
  sheet is that solid's faces of the chain's own curves (`cornered_sheet`). Before, five
  loose pieces, so centurion's Fills and everything after them failed.
- **The mitre beside an arc** (`corner::mitre_curved`, every rule set): Onshape trims the
  pieces where they meet (each profile point where its track along the piece before crosses
  its track along the piece after; Parasolid's mitre), which for a line meeting an arc is a
  curve, not the bisecting plane. Centurion's fill is bounded at y = ±16.32, where the line
  x = 14 meets the arc's rim of radius 21.5: the plane misses that by 0.06 mm, and its two
  cut faces didn't coincide, so they didn't glue and left cap slivers. Now both pieces are
  cut by one prism standing on a spline through the crossings (through the corner exactly),
  extended only where the profile reaches outside the turn. Test `mitre_beside_an_arc`
  (closed form 102.86219…).
- **A grazing root** in the boolean (`boolean.rs`) is placed where the edge comes nearest the
  surface, not where its distance first fell under the tolerance: a profile curve tangent
  to the path touches the corner's cut there.
- **Parasolid's union rule** (bodies that only graze stay apart; `union_by_parasolid_rules`)
  took two bodies whose common part the kernel couldn't make for a graze, though their
  union was fine: speaker's Extrude 2 stayed a part of its own and Sketch 5 lost its plane.
  The union now decides it (what area it loses).
- **A fill that closes surfaces into a solid** (`kernel_ops/surfacing.rs`) keeps the sewn
  faces' names from before as aliases; their own names stay the fill's generic ones, so
  saved documents are unchanged.
- centurion_remote: 12 full, 5 partial, 1 skipped (was 0 / 13 / 5 with five skipped); the
  part "holder" matches (18623.4 against Onshape's 18626.1 mm³); Thicken 1 has Onshape's box.
  Left: Fillet 1 (not translated), Fillet 2 (a mitre in the fillet that turns back), Fillet 3
  (too large for the kernel), and Extrude 2, which needs Fillet 2's faces; holdern 68.7 % off.

## Traced: innerdoor_honda92 (52 % off → volume matches)

Stepped through its five features with `rebuild_dump` against Onshape's body details.
- Extrude 2 picks the ring between two closed splines that Sketch 1's later rectangle cuts
  across. `pieces_of_split_region` gave up on it twice: it wanted three or more curves, and
  exactly one region bounded by the named curves, while the two splines bound both the ring
  and the inner spline's inside. It now takes the one whose boundary is all of them, and
  "not cut" means a region bounded by exactly those curves is still there. Test:
  `refs::tests::a_ring_cut_by_a_later_line_is_all_its_pieces`.
- Extrude 1 is a thin wall with `flipWall`: Onshape's thickness 1 lies on the other side of
  the curve from cadrs's (the only thin extrude in the corpus; with it the part's box is
  Onshape's), so the importer imports `!flipWall`. The saved field keeps its meaning.
  Sweep's thin wall still imports `flipWall` as it is (no sample).
- Left: 8 faces against Onshape's 6. Onshape keeps each wall side as one face with a hole
  and splits each ring band at its seam; the native boolean cuts each wall side in three.

## Traced: AR4 tool changer (frame 163 % off → matches)

- Extrude 3 makes three bodies (frame, mechanism, actuator). Mirrors 1–5 and Extrude 8's scope
  each name one by `SWEPT_BODY` with the sketch curves it was swept from
  (ORIGINAL_DEPENDENCY); the importer took all three. A swept body's originals now vote
  through the side faces they swept (`topology_votes`). The new `joins` rule only showed it.
- Chamfer 2's corners of Extrude 21 are named by curves of three sketches; `coverage` compared
  bare curve ids (each sketch's own), so all four corners tied. It counts (sketch, curve) now.
- Left: Chamfer 2's two edges named by three faces (an INTERSECT with Extrude 15's end cap,
  which cadrs resolves to another face): mechanism 0.6 % off. Actuators 58 vs 62 faces.
- Corpus new33 against new32: 2248 / 186 / 10 (was 2243 / 191 / 10).

## piboxv7 (68 → 63 full since new30 → 68 again)

Traced: Extrude 11 goes up to the face Extrude 3 swept from Thicken 1's end-cap edge. This
round's Thicken cap rule (`thicken_cap_offset`) read cadrs's sides as Onshape's, but the
importer turns a Thicken of an extruded surface's faces the other way (their normals are the
other way round in cadrs): the end cap landed on the sheet (the outer wall) instead of 0.8 mm
in. The rule now swaps the sides back for such a Thicken. piboxv7 is 68 full / 0 skipped again,
lamp_base at Onshape's volume; centurion unchanged.

(A region query's `[edge, sign]` signs are not inside/outside: both loops of a rim carry -1.)

Then speaker's Extrude 6 picked a plate region bounded by `juKtNZfgMvZU` where Onshape names
`WvxAJzWlUghE` (the ring's inner edge): fixed below.

## Traced: speaker_panel, 3030 2020 connect, babyproof's lever (all three match)

- **speaker_panel** (33.5 % off → matches): a region named by several edges, none of which
  bound it all round, is the region(s) that most of them bound, when the named edges agree on
  which side (`refs::pieces_with_most_named`). And Extrude 9 of a whole sketch with "filter
  inner loops" keeps a region in a hole of the face it is on: only loops of the sketch's own
  curves count as inner loops, not the face's imprinted edges.
- **3030 2020 connect** (20.6 % off → volume matches; faces 42 against 46): a sketch on a face
  that its operation swept from one sketch line for several regions (one face in pieces, in
  one plane) imprints every piece, as Onshape's face is all of them (`links::imprint_face`,
  `same_sweep`). Not the pieces a later operation split off: that took racingrigrumble's
  mount_a from 27.6 % to 74.8 % off when tried.
- **babyproof's updated_lever** (32.5 % off → 4/4 parts match): `qSketchRegion(sketch, true)`
  is "filter inner loops". The lever's sketch has an inner loop that hangs from the outline by
  a stub of arc, so the region's outline runs the stub both ways (a slit). The importer leaves
  out regions inside such a loop (`refs::outer_regions`); the kernel's profile merge now drops a
  piece one loop runs both ways, so a slit bounds no side faces (its edge was used by four
  faces, and Extrude 2's union with the block in the hole failed: `tests/profile_slit.rs`).
- `union_of_bodies_apart` followed the old `Kernel::joins` (one solid); this branch made it
  "fewer solids than before", so a rail over one post of a pair joins.

## racingrigrumble (Extrude 10, nondeterminism; mount_b left)

- mount_a flipped between 27.6 % and 74.8 % off from run to run: Extrude 11's scope names a
  body of Extrude 10 by six sketch edges, and the two bodies cadrs made tied at 3 votes each
  (`parts_param`'s offers came out of a HashMap in any order). The tie itself was the bug:
  Extrude 10's second region is the ring between the rectangle and the face's square edges
  (named by three rectangle sides and three imprinted edges), which two later lines cut across
  into three strips. cadrs took only the top strip, so the band round the plate was missing
  and the plate a body of its own. `pieces_of_split_region` now takes the named imprinted
  edges too, closes the named curves first with only the curves that close a gap between
  them (both ends on them), and keeps every piece when all of them are on the whole's outline
  (a cut across). Onshape's mount_a bottom face (2739.3 mm²) has the whole rectangle with its
  holes in it, as cadrs's body now does.
- Left: mount_b. Onshape leaves a 1.25 mm gap between x = -53.35 and x = -52.1 (mount_a's face
  at x = -52.1 faces -x, mount_b's at -53.35 faces +x), so Extrude 11's ring round the lobe
  is a part of its own; cadrs keeps the two slivers of that ring in the gap (Extrude 11's
  first region, named by both circles and the two short lines at x = -52.1), which join it
  to mount_a. Neither rule known (all pieces; narrowed by the edges in order) leaves exactly
  the slivers out, and there is no step-by-step data for this document.
- Inner loops (`outer_regions`) are now found on the sketch's own curves alone: the
  potentiometer's Extrude 8 (in the knob document, derived into kids cart's pedal) has two
  circles that only the face's imprinted edge closes a region round; Onshape keeps them. And
  only the pieces of the sketch's own regions are picked: a region that only the face's edges
  bound is none of the sketch's (the door latch's Extrude 8 had extruded the whole face).
- Corpus new36 (commit 3aa6cf64) lost 76 full features through these two (pedal derives the
  potentiometer); new37 and this commit have them back.

- When "filter inner loops" leaves none of the sketch's own regions out, the whole sketch is
  kept as before (ESP32 Wemos's Extrudes 7, 12–14 had turned into lists of pieces and its
  Fillet 2 failed; lamp_base in pibox got its Extrude 12 back).
- The cut-across rule of last commit also took, where the named curves close the whole by
  themselves, the rings between a face's holes and the sketch's larger circles round them
  (POWER SUPPLY S-350-24's bracket, 38.8 % off since new37; the parts count was the only
  sign). Only the pieces on the whole's outer outline are kept there now.

## pibox nightlight_sphere (dome)

- The screws (Derived 5) stood on their side after Transform 12, so Extrude 9 failed ("face is
  parallel"): Mate connector 4 is on a sketch point, and Onshape's connector on a point has the
  Part Studio's axes, not the sketch's. Imported as the origin's frame at the point (only
  when no other entity or realign sets the axes).
- The dome was 128.5 % off: Extrude 12's first region is the ring between the 50 mm circle and
  the 48 mm arcs (plus the face's imprinted edge), every edge of it named; a side vote (an arc
  in a hole, read the other way) ruled it out before the "whole fit" rule (`region_with_sides`,
  a region bounded by every named edge and no other wins whatever the sides say) could pick
  it, and the central disc won on hits. Whole fits now pass the side filter. The dome matches.
- Left: base 2.3 % off (145 vs 139 faces), Chamfer 1 (a mitre past the face's edge).

## kids cart pedal (42 % off)

- Step by step from Onshape (bodydetails at rollbackBarIndex 8–19): cadrs matched through
  Extrude 6 but for one face, and Extrude 7 added nothing where Onshape fills a 4 mm gap.
- Extrude 5's cut tool had two faces on its x = -5 side: the sketch line was in two pieces in
  the region, split where an imprinted edge touches it. The boolean merges a cut wall with a
  coplanar face of the target but keeps two faces of one input apart, so one piece stayed a
  face of its own; Onshape has one face (398.96 mm², Sketch 8's plane is that MERGE). So
  Sketch 8's imprint lacked the face's top edge and the region Extrude 7 names (bounded by
  Sketch 8's lines and that edge) never formed.
- Extruded regions now join consecutive pieces of one curve that carry on from each other
  (`brep::join_runs`, in `sweep_groups_of`: lines in the same direction, arcs short of a full
  turn), except where another of the sketch's own curves ends (Onshape's sketch splits an edge
  there, and sweeps a face of each piece: remote sentry's frame has 89 faces, 81 when joined
  everywhere) and on a curve the ring runs both ways (a slit, whose pieces the kernel matches:
  babyproof's lever). The pedal matches; face counts match Onshape's at every step. Test:
  `flush_cut_wall`.
- `CADRS_DUMP_BOOLEANS=1` (with `CADRS_DUMP_DIR`) writes every boolean's inputs, not only a
  failed one's, to replay one in a test.
- Left: pedal_mount 0.1 % off (28 vs 25 faces).
- Left: pedal_mount 0.1 % off. Onshape's body after Extrude 8 is Sketch 9's ring (region 5)
  with the strip between the lines (region 1) and the 0.9 mm² strip between the lower line
  and the derived part's D-hole flat (region 0); cadrs picks regions 5 and 1. Onshape's
  first and third picks name the 3.1 mm arc (outside it) and the D-hole's edges; cadrs reads
  all three of the first picks as region 1.

## Rib (BMW i3 phone mount)

- Onshape's Rib was skipped. cadrs now has a Rib feature (`cadrs_core::rib`): walls along sketch
  lines and arcs up to the parts, normal or parallel to the sketch plane, made as a slab less
  the parts, keeping the piece next to the curve (a side that meets nothing gives way to the
  other). Extend to part runs a line's ends on to the parts (a ray to the nearest face). The
  toolbar's Rib opens its dialog (`rib_ui`), MCP's `Rib` makes one; #484 had made a normal rib
  an Extrude, which the Rib now replaces. Tests: core `rib::`, MCP
  `a_rib_is_a_wall_down_to_the_part`, scenario `rib`.
- BMW Stalk: both ribs import, and each adds 3 faces after its step, as in Onshape (bodydetails
  rollback 15–17). The Stalk is still 23 % off: Sweep stalk sweeps the lug's face, which
  Onshape's Fine fillet lug (step 11) trims to 175.1 mm² and cadrs' fails to fillet ("a mitre
  whose strip doesn't reach the third edge"), leaving it 241.7 mm². That fillet is next.
- cadrs counts the sweep's faces as 6 (Onshape 18): each profile edge's four segments share one
  name, so the solid's faces merge by name. Reporting only.
- new39 (joining every run of one curve) also matched Pico2 (562/563), cable_mount and
  staircase_procedural, which new40's rule (not where another sketch curve ends) loses again:
  Onshape doesn't split there in those. Next to look at.
