# #413 Drawing section view fails on multi-body Part Studios when a body is wholly on the cut-away side

1. **The problem.** A section view of a Part Studio with several bodies failed outright
   ("Section cut failed: operation failed: the result is empty") when any one body lay wholly
   before the cutting plane. `section::cut_bodies` subtracts one tool from every body, and
   took the kernel's "nothing is left" for a failure of the view. A body cut away whole is an
   ordinary outcome of a section.
2. **Does it fit.** Yes: drawings of things made of several parts must section. A plain bug.
3. **The way.** As the reporter proposed:
   - a body the cut leaves nothing of is left out of the view, by the kernel's own answer
     (`KernelError::EmptyResult`), so it holds for a broken-out section's region too;
   - by its box, a body wholly behind the plane is kept as it is and one wholly before a
     whole section's plane is dropped, both without a boolean (a box is never smaller than
     its body, so neither test can wrongly skip a cut).

   And what the report didn't have:
   - the view lists its parts in the order of the bodies projected (`ViewGeometry::parts`,
     "in the order of `ProjSource::body`"). With a body left out that list would have been
     out of step, so `Cut::from` now says which part each body is of. (Nothing reads that
     list for a Part Studio's view today; this keeps what it promises true.)
   - a part cut away whole is no longer painted in a shaded view, nor its threads drawn;
   - the cut's tool and pieces are released whatever stops it (two error paths kept them).

Every body before the cut gives an empty view, not an error.

Left as it was: a view's `bounds` are those of the parts uncut (so a section is framed like
its parent); a part the cut only cuts into is still painted whole in a shaded view; an
assembly's views (`project_assembly`) don't go through `cut_bodies`. The box tests trust the
kernel's boxes, which are exact for flat and round faces and found by search for splined
ones.

**Checked.** `crates/cadrs_core/tests/drawing_sections.rs`:
- `a_section_leaves_out_a_body_wholly_before_the_cut` (committed first, failing with the
  report's message, `fix/before.txt`; passing, `fix/after.txt`): rods either side of the cut
  and one on it, seen from both sides; the hatch is the middle rod's 20 × 30; the part named
  is the one drawn; painted, only the rod left has triangles; rods that only touch the plane;
  one rod before the cut is an empty view.
- `a_cut_takes_a_body_whole_or_leaves_it_in_pieces`: a broken-out section that takes in a
  whole body (the kernel's empty result, which no box test catches), and a band cut right
  through a tube.

A fresh agent's review (8/10: the shading, the two cases untested, comments) is applied.
