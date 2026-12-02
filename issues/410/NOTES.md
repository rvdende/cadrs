# #410 Fillet produces unusual geometry when combined with chamfer

1. **The problem.** A block's end faces are chamfered; the long top edge is then filleted
   together with the short edges at its ends that lie between two chamfers. At each end two
   rounds meet at a vertex of four edges and share no face (the long one lies between the top
   and the front, the short one between the top chamfer and the front chamfer). Neither
   fillet path built the corner they should make:
   - the local fillet filled it with one patch between sections set back along the edges: a
     creased star (5 mm), tessellated into some 350,000 triangles, and taking off 80 mm³ more
     than the rounds do;
   - where that patch didn't fit (10 mm, the report's), the blend tool trimmed each round at
     the plane bisecting the two edges, which is where rounds meet only when they share a
     face: a flat face was left across the corner.
   Both gave a valid solid and no error, so it showed only as wrong shape.
2. **Does it fit.** Yes: wrong geometry from a basic tool, on a part meant to be made.
3. **The way.** Each round runs on past the vertex and takes off what it takes off alone, and
   the two meet in a crease where their cylinders cross (for equal radii and a square corner,
   an ellipse). With straight edges between flat faces and the solid convex round the vertex
   that is exact: the solid there lies inside each edge's two faces. Planes and cylinders
   only. The blend tool builds it once it no longer trims there (`blend.rs`), and Fillet asks
   the local fillet to leave such a vertex to it (`fillet::leaving_apart`, `APART`).

**Which corners.** Two rounded edges at a vertex with no face in common (so four edges or
more there), the edges straight, their faces flat, every edge at the vertex convex. No limit
on the angle the edges turn by: a first version had one (60°, the report's corner turning by
55°), which a chamfer of other distances would have crossed, flipping the corner's style. So
opposite edges of a pyramid rounded now cross over its apex too, where they had a set-back
patch (within 1 % of OCCT's area; the unit test of that patch still runs on the local fillet
alone). Rounds that share a face mitre as before. Concave pairs (fills) and vertices with a
concave edge are as they were, and may want the same.

**What can still fall back.** If the blend tool fails on such a body (on the rest of it,
say), the local fillet runs again with its set-back corner, the result as before this
change. A body on which that fails too, and which built before by the blend tool's trim at
the bisecting plane (with the flat face), now fails. Variable-radius fillets and the other
callers of the local fillet don't ask for the hand-over, and are as they were.

**Checked** (`crates/cadrs_kernel/tests/issue_reports.rs`):
- `fillets_with_no_face_in_common_meet_where_they_cross`: four chamfer and radius pairs; the
  block's 14 planes and 3 cylinders of the radius; the volume taken off is each round's alone
  less what both take, the overlap integrated over the short round's section independently
  of the kernel (19.6899 mm³ against the kernel's 19.6872 at 10 mm; the integral is the
  rougher side).
- `fillets_with_no_face_in_common_cross_out_of_square`: the end's edges cut off at other
  angles, and rounds sized by width (two radii): only planes and two cylinders, the volume
  between its bounds.
- `opposite_edges_of_a_pyramid_rounded_cross_over_its_apex`.
- `fillet.rs`'s `rounds_with_no_face_in_common_are_set_back_or_left_to_the_blend_tool`: the
  set-back fallback still builds, and the hand-over is only where asked.
- The reporter's document: `crates/cadrs_core/tests/fillet_beside_chamfer.rs`.
- The slow tests (`-- --ignored`) fail the same 21 with this fix and with main's kernel.
- brep-bench (cadrs runner, 598 cases): none worse than recorded. brep-conformance (suite
  2.0.2, NIST's files): 3650 of 3650.

**Found on the way, not fixed here.**
- A 3D grid of points gave the overlap wrong by 4 %: the round's section is a sliver, and
  its edge runs along the grid's diagonal.
- A chamfer of two distances (10 by 12.5) of the end's edges leaves the top and front
  chamfers' edge ending at a small extra corner, not on the long edge; one fillet of that
  edge alone fails ("the fillet's radius is larger than the edge's curve where it bends
  toward the ball", of a straight edge). One edge alone goes the way it went before this
  change.
