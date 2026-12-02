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

   And one thing the report didn't have: the view pairs each projected body with its part by
   position (`ViewGeometry::parts`, "in the order of `ProjSource::body`"). Leaving a body out
   shifted every later part's edges onto the wrong part, and so did a cut that parted a body
   in two, before this change. `Cut::from` now says which part each body is of, and the
   view's parts are listed in that order.

Every body before the cut gives an empty view, not an error.

Left as it was: a view's `bounds` are those of the parts uncut (so a section is framed like
its parent), and an assembly's views (`project_assembly`) don't go through `cut_bodies`.

**Checked.** `crates/cadrs_core/tests/drawing_sections.rs`,
`a_section_leaves_out_a_body_wholly_before_the_cut` (committed first, failing with the
report's message, `fix/before.txt`; passing, `fix/after.txt`): rods either side of the cut
and one on it, seen from both sides; the hatch is the middle rod's 20 × 30; the part named
is the one drawn; one rod before the cut is an empty view.
