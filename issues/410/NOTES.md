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
   the two meet where their cylinders cross (one edge, an ellipse). That is exact: planes and
   cylinders only. The blend tool builds it once it no longer trims there (`blend.rs`), and
   the local fillet hands such a vertex to it (`fillet::APART`). Should the blend tool fail
   on the rest of a body, the local fillet runs again with its set-back corner, so nothing
   that built before stops building.

The condition is narrow: two rounded edges at a vertex with no face in common (so four edges
or more there), every edge at the vertex convex, and the two edges turning by less than 60°
there (one round carrying on into the other round a bend; the report's turn by 55°). Rounds
that share a face mitre as before, and edges meeting more sharply keep their set-back corner
(opposite edges of a pyramid at its apex, which a unit test compares with OCCT's area). The
60° is a judgement, not derived: say if such corners should all cross in a crease.

The slow tests (`-- --ignored`) fail the same 21 on this branch and on main's kernel.

**Checked** (`crates/cadrs_kernel/tests/issue_reports.rs`): four chamfer and radius pairs;
the result is the block's 14 planes and 3 cylinders of the radius; the volume taken off is
each round's alone less what both take, the overlap integrated over the short round's
section independently of the kernel (19.6899 mm³ against the kernel's 19.6872 at 10 mm).
The reporter's document is a test too (`crates/cadrs_core/tests/fillet_beside_chamfer.rs`).

A 3D grid of points was tried first for the overlap and was wrong by 4 %: the round's
section is a sliver, and its edge runs along the grid's diagonal.
