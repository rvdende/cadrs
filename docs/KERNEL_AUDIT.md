# Kernel audit: overfitting, magic numbers, unproven special cases

2026-11-27. Eleven independent reviewers, one per area, read all of `crates/cadrs_kernel/src` (about 184 000 lines). They searched for numeric literals, absolute tolerances, size and count thresholds, sampled checks and special-case recognizers, then read the code around each one. Each reported its eight most severe findings.

These are the **reviewers' findings and are not yet verified**. Two are confirmed so far: the mitre box sampled at 5 points (PR #354 review), and the offset loop that never refines (read in the report). Line numbers refer to `conformance-fixes` at cc0af61e.

PR #354's own review is summarised in the last section.

## Cross-cutting patterns

1. **No coherent tolerance policy.**
   - The merge levels in `tol.rs` (`POINT` 1e-6, `CONFUSION` 1e-7) are absolute millimetres. `for_model` and `small()` only ever shrink them, and the session tolerance reaches booleans only.
   - Elsewhere code invents its own scaling. `1e-9·(1+size)` style appears 107 times in fillet.rs alone, and `tol::small` is barely used.
   - Many tolerances grow with **distance from the origin** (`1e-7·(1+|p|)`) rather than with model size. A part placed far from the origin, as in car or plant coordinates, gets looser merges than the same part at the origin.
   - `ROUNDOFF` is used as a length, a volume and an orthonormality bound.
2. **Sampled checks stand in for proofs.** Convexity, containment, clearance, coincidence, crossing counts and recognizers (B-spline → plane/cylinder) are decided on fixed grids: 5, 7, 9, 9×9, 11×11, 13×13, 32×32, 64, 192, 200 or 2048 samples. None depends on knot spans, curvature or feature size, so features between samples are missed.
3. **Fits and iterations accepted without an error bound.** Fits stop at caps (12 rounds, 4096 sites, 20 000 points, 33×33) and return unconverged results as converged. Their error isn't recorded in edge tolerances.
4. **Validation that doesn't validate.**
   - Results go out after only the Fast or structural check.
   - Volume identities (Pappus, Steiner, divergence) are used as proof; they hold even for self-overlapping bodies.
   - Tolerance growth is uncapped or capped very high (1e-4·size), so any gap "fits".
5. **Budgets and wall-clock limits as correctness gates.** A sweep gives up after 4 s of wall time, so the same model can succeed on a desktop and fail in the browser or CI. Others: a work budget "three times the most a passing test case spends", 200 000 heap pops, 60 000 SSI pairs, 4000 trace steps, and a fixed 1.5 mm chain step.
6. **Silent data loss.** Imports drop faces and loops without telling the caller, and unknown units become mm. Export refits splines by default and loosens tolerances on every round trip.

## Most severe findings (wrong results, silently, on ordinary inputs)

| # | Where | What goes wrong |
|---|---|---|
| 1 | classify.rs:1336 `RayGrid::new` | General ray–surface hits come from a fixed 32×32 grid. Revolution profiles get v ∈ ±1000 rad, so hits are missed consistently and inside/outside comes out wrong, which feeds booleans. |
| 2 | offset/sharp.rs:196–233 | The spline-offset loop's exit test `k >= 32` holds from the start (k = 32), so every NURBS offset is one unchecked 33×33 fit. Shell, thicken and offset are all affected. |
| 3 | exchange.rs:186, step.rs:1505/1549 | Unsupported faces (OFFSET_SURFACE…) and unknown loops are dropped, and the warnings are never returned. Unknown IGES/STEP units are read as mm. |
| 4 | naming.rs:514 | Split pieces are packed base 16: 17 or more pieces collide with a sibling's names, and 8 nested splits saturate. A fillet can resolve to the wrong face. |
| 5 | recognize.rs:151, unify.rs:1744, ssi_coincident.rs:53, surface.rs:1499 | B-spline → analytic recognition and "lies on" coincidence use fixed grids. A bead or dimple between grid lines vanishes, or crossings are thrown away. |
| 6 | step.rs:2557, iges.rs:1442, pcurve.rs:114, ssi.rs:3549, curve_split.rs:66 | Weld, on-surface and projection tolerances grow with distance from the origin. A part at x = 5000 welds at 0.5 mm. |
| 7 | surface.rs:1251 `metric()` | Returns (1,1) for NURBS, revolution and extrusion (and the cone's 1e-3 floor), yet is used as uv→mm by the gap check, heal, split, xbuild, unify and in_face. Gaps and tolerances are off by the radius. |
| 8 | sweep_solid.rs:5480/5296 (CAM) | A move is "clear of the stock" by its endpoints or 9 samples, so arcs and splines dipping into the stock are skipped: missing cuts. |
| 9 | sweep_solid.rs:4605 `endless_within` | The tool's angular extent comes from mesh vertices in a band. A face crossing the band with its corners outside it turns a partial turn into a full revolution. |
| 10 | features.rs:343 (Up to next) | Rays only from up to 64 boundary points, so a post in the middle of the profile is never found. |
| 11 | ssi.rs:2497, ssi_numeric.rs:1185 | Traced curves within diag/384 of another are dropped as copies, and the step is size/40. Close branches (thin leading edges) merge or vanish. |
| 12 | local.rs:2350 `replace_faces` | No Full check, and tolerances are set to 1.5× the measured stray with no cap, so crossing faces pass. |
| 13 | kernel.rs:2803 `overlaps` | The answer depends on call order (a union kept by `joins` or not), and the threshold is relative to the larger body. |
| 14 | sweep_faces.rs:233 | Gives up after 4 s of wall time, so results aren't reproducible across machines. |
| 15 | bodyio.rs:379 / exchange.rs:380 | Bodies read from peers aren't validated: no geometry, NaN or tolerance-bound checks. |

## By area

### Booleans and SSI
- ssi_coincident.rs:53: `lies_on` uses a 9×9 grid, and gives false whenever the parameter range is over 1e3 (absolute).
- ssi.rs:1529: two-loop cylinder intersection decided by discriminant sign at 2048 samples, and `max(0).sqrt()` hides negative dips.
- ssi.rs:1670: plane–cylinder chords when `cz·diag < 1e-3` (absolute), with no sagitta check.
- ssi.rs:2981 `fit_curve`: 6+6 rounds, at most 20 000 points; the error isn't recorded.
- ssi_numeric.rs:39: `PAIR_BUDGET` 60 000 and cells of 2e-3 of the region; small closed loops are missed silently.
- boolean.rs:136: `DEFAULT_WORK_BUDGET` tuned to the test suites and grows linearly with face count. boolean.rs:4623 refuses shallow B-spline crossings (sine < 0.06).

### Fillets (fillet.rs)
- 9862 `open_cliffs`: slack is 1% of the edge length, so a hole near a long edge's end is never searched.
- 11296 `chamfer_angle`: "constant" decided from 5 samples, which selects the constant-width formula.
- 715: convexity sampled at 7 interior points, so the end eighths are unchecked.
- 15451/7036: gaps closed up to 1e-5·(1+size), tolerances capped at 1e-4·(1+size), and kinks accepted at 100× `fit_tol`.
- 10396/2409: 192 samples a turn; at most 400 steps of 0.05r (reach 20r).
- 8279 `disc`: set-back dome from tuned constants (0.45, 0.33, 0.4), never checked for folds.
- 8670 `trace_to`: step from the endpoints' chord, not the curve's length; 4000 steps.
- 7900: v clamped to ±1e4 mm and a +1 mm pad.
- 98 `Budget::spend`: a racy load/store across parallel strips, so results aren't deterministic.

### Blends and local operations
- rim_blend.rs:345: new contact circles checked at one angle only; `rim_chamfer_through` returns unchecked.
- fillet_prism.rs:1099: rim clearance from 9 samples per edge; the Pappus identity can't catch a crossing.
- blend_chain.rs:173/416: ball Newton residual never checked; the section is used even with no face holding the contact.
- blend.rs:2101 `check_overlaps`: distance from 17 samples of one edge, an overestimate.
- blend_chain.rs:467: absolute 1.5 mm max step, 1e-3 min, `RAIL_TOL` 1e-7, 4000 sections (fails beyond about 6 m).
- blend.rs:3318 `flat_corners`: assumes convex vertices; a tool of 1.5·reach cuts unchecked.
- fillet_geom.rs:773: angular 1e-10 and coaxial 1e-7 mm, too tight for imported data.

### Sweeps
- sweep_pipe.rs:69: 8 samples a spine curve, so springs lap over themselves.
- sweep_moving.rs:3841: faces kept or dropped on 9×9 and 5×5 samples; the final check is a volume range.
- sweep_faces.rs:2124: overlap tested at ≤ 4 points a face before sewing without a boolean.
- sweep_faces.rs:255 `face_stand`: leading/trailing from 24×24 + 7 per edge; closed contact loops dropped.
- sweep_tube.rs:1729/1803/185/1227: pinch lines within 1e-9 of ψ/4 only; tuned band constants; `1e-13·(1+v)`; fixed 400×256 grid.
- sweep_planar.rs:395: 3 peaks refined, 2048 samples, unchecked cubic fits, greedy chaining within 0.05·size.
- sweep_solid.rs:7017 `ball_along`: path self-clearance never checked. 3823 `screw_outline`: 2049 samples along the axis. 6644: planarity from 257 samples. 6909/4486: grid step = box/100. 1475: corners need a turn over 0.02 rad.
- sweep_generate.rs:3628/6132: sheets validated at 3×3 spots; probe 2e-3·tool. 95/347: `SMOOTH` = 1e-3 rad, and unknown convexity counted as smooth.
- sweep/frames.rs:241: a path within 1e-4·(1+size) of a helix is swept along the fitted helix.

### Offsets, lofts, features
- offset/sharp.rs:196: the refinement never runs (pattern #2 above).
- loft_build.rs:2707, loft.rs:416: lofts with different edge counts go to 96 samples a curve and 384 chords, with no accuracy check.
- evolved.rs:219 `keeps_side`: 33×16 samples an edge.
- offset/round.rs:350 `dihedral`: midpoint only; smooth needs |n1×n2| < 1e-9.
- curve_loft.rs:40: `GUIDE_MEETS` 0.01, snap 0.05, `SAME_POINT` 1e-5 absolute.
- offset/round.rs:1650: volume checks in absolute mm³.
- features.rs:601: end faces named by the region under the centroid; a ring's centroid is in its hole.
- offset/wire.rs:1113 and loft_build.rs:1507: closure tests at 1e-4·size (including |d|) and an absolute 1e-7.

### Topology, meshing, measurement
- classify.rs:1443: ray Newton stops at absolute 1e-12 / 1e-14, which fails at about 5 m from the origin.
- distance.rs:1754: `in_face(…, 1e-10)` assumes a squared distance, but gets a plain one, so there's no clearance.
- distance.rs:583 `extremum`: returns its best so far after 200 000 pops with no signal.
- tess.rs:1951/2001/1225/843: refinement and grid caps (10k–100k, 64 rounds, 2^20, 400 segments); the deviation reached isn't reported.
- hlr.rs:801: absolute deflection [0.005, 0.05], `skin_own` 0.1 mm. silhouette.rs:204: clipped by 32/64 samples.
- mass.rs:268/802: fixed Gauss counts "tuned on SMLib's models", with no error estimate. measure.rs:648: Betti b1 under-counted.

### Geometry and healing
- surface.rs:1356 `same_domain`: parallel by `1−cos θ < ANGULAR` (θ up to 4.5e-5), offset checked at frame origins only.
- surface.rs:1114 `param_box`: ±1e4 for unbounded directions; arc-length-knot B-splines are called unbounded.
- pcurve.rs:905 `fitted_by`: returns after 12 rounds or 4096 sites even when still off; the tolerance isn't raised.
- xbuild.rs:337 `analytic()`: EPS 1e-9 absolute and angular on file data good to 1e-7. xbuild.rs:257: `JOIN` 1e-5 absolute; `close_gaps` up to 1e-2 mm.

### Exchange
- step.rs:2210 `boost_of`: the model box includes 2D p-curve points and placements; one context's unit.
- step.rs:3755/2678: global uncertainty = the worst entity's tolerance, applied to all on re-import (loosens every round trip).
- step.rs:2916–3110: splines refitted and rounded on export by default, checked at 11/7 samples a span.
- iges.rs:1366, smb.rs:396: uv trims lifted by a cubic through 33/65 samples, unchecked.
- step.rs:2413: O(N²) assembly lookups; transform operator scale ignored; mapped items dropped.
- smb.rs:47 `READ_GAP` 1e-3 absolute; brep_occt.rs:1744 merges vertices at 1e-7 regardless of file tolerances.

### API and infrastructure
- tol.rs: the policy itself (pattern #1).
- naming.rs:366 `position_key`: rounded to 1 µm, so inch dimensions sit on bucket boundaries and indices swap between rebuilds.
- ops.rs:129: a split by a planar face checks each cut edge at its start and middle only.
- kernel.rs:789 `face_extremes`: Newton stops at an absolute 1e-13 in parameter units.
- thin.rs:252: always 4 Hermite pieces, curvature checked at 5 samples.
- affine.rs:166: flatness test is `|det| > 1e-15` (absolute); parameter box from 33 samples with a 0.1% pad.
- lib.rs:1776 `tangent_chain_of`: O(chain·(V+E)) per call. projection.rs:631: 0.5 mm steps capped at 400.

### Remaining geometry modules
- curve_split.rs:349: "lies on" within 1e-4·face size, ends snapped within 1e-3·size. 32/86: 160 samples a segment, unchecked fit.
- face_blend.rs:76: side chosen by one probe at 1% of the larger face.
- split_area.rs:107: "fills its uv box" within 0.1% area; a notch is filled in.
- convex_chamfer.rs:236: O(m⁴) vertex search (a 96-gon prism takes tens of seconds).
- edge_bop.rs:151: 200 uniform samples; two crossings in one gap cancel.
- snap.rs:17: `SNAP_GRAZING` 1e-4 and `NEAR` absolute. blend_setback.rs:82: exact 90° corners only. sweep_mill.rs:280: fixed sample grids. mesh_distance.rs:45: grid-rounded weld.

## PR #354's own review (the branch's changes)
- **Fix before merge.**
  - The mitre box from 5 samples (corner.rs:118, confirmed).
  - `Body::transformed` scales tolerances at the floor (topo.rs:751).
  - The LARGE_MODEL rescale is sized by the larger body (boolean.rs:1340).
  - flush_cavity containment is sampled (boolean.rs:2872).
  - Shell uses `v0 − vc` (round.rs:1659).
  - FULLY_CHECKED is set on closed forms that only had the Fast check (fillet.rs:12232).
  - `grown_prism` and `by_shells` lose face history (offset/mod.rs:254/264).
  - The tess step floor also applies to Accurate (tess.rs:986).
  - `screw_cylinder` on a mirrored frame (ssi.rs:335).
  - `iso_ends` checks endpoints only (blend.rs:3491).
  - `disc_less` endpoint crossings (region2.rs:128).
- **Magic numbers to replace with one policy.** `SWEPT_SIZE` 4 mm, `WORKED_LARGE` 128 mm, `LARGE_MODEL` 1024 mm, `sew_gap` 64 mm, `SEED_LINES` 128, `chamfer_variable` 16 stations, `grown_prism`'s 1e-6 volume check and 1e-12 parallel caps, `offset_meridian` 32→4096, `HELD_TRIES`/`CORE_PAIRS` 16.
- **Silent behaviour changes.**
  - `in_own_frame` uses the first face's frame.
  - `canonical_turn` clones the body on each distance query.
  - `seeded_min` replaced the exact search (32 seeds).
  - Affine classify scales its tolerance by σ_max.
  - The SSI retrace "fewer curves" rule.
