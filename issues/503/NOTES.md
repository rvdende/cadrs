# Issue 503: Shell fails when draft is added to part

**The problem.** An arch (a segment of a circle extruded), its flat sides drafted, the edges
between them and the curved top filleted, then a Shell with the bottom open: the Shell fails.
With the Draft suppressed it works.

**Why.** Without the draft each fillet is a torus, and its offset is exact. Between a drafted
(tilted) side and the cylinder the fillet is a B-spline through sections, within 1e-6 of the
part's size of the true blend (here 1e-4 mm between sections), and its normal that far off the
cylinder's along their shared rail. The shell moves every face in and finds where they meet
again; moved in, the blend and the cylinder touch only to that accuracy, so "the moved faces no
longer meet at a corner" (to 1e-7) where a blend, the cylinder and the open bottom meet.
(The attached document could not be downloaded here; the reproduction is the screenshot's.)

**The fix** (`cadrs_kernel::native::local`). A corner at the end of such a rail is found along
the rail: its points go with the faces' common normal onto the exact new surface, and the corner
is where that path crosses the other face. It may lie off the fitted blend by as much as the
blend lay off its rail (`rail_slack`), and the vertex's and edges' tolerances say so, as the
part's own did. The rail's new edge may end short of the old one's ends (the shell cuts the
blend short at the opening).

**Tests.** `cadrs_core` `applied::shell_after_a_draft_and_fillets`: the reporter's part, the
shell builds, and its wall is between 2.5 and 3 times the skin's area. `fix/test-output.txt`.
