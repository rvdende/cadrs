# #140 Snapping

Four reports, copied from a message.

1. **The problem.** Drafting by eye had nothing to land on (no grid to snap to); an aligned
   rectangle's third click ignored the points the first two snap to; a rotation's axis was hard
   to pick; toolbar menus needed an exact click on the arrow.
2. **Does it fit.** Yes: all four are about sketching and tools doing what the hands expect.
3. **The way.**
   - Grid: one saved switch in the view menu, *Snap sketches to grid*, off by default. The step
     is the drawn grid's (it follows the zoom), and only where nothing else snaps; on a
     horizontal or vertical guide or an axis the free coordinate goes on the grid. Shift turns
     it off for a point. No snapping while the grid is hidden (Preferences › Interface › Grid).
   - Aligned rectangle: the width click snaps like the first two; on a point, the far side is
     held on it (point on line).
   - Rotation axis: main already answers it since #316: the origin's X, Y and Z axes are
     picked in the view as an axis. No gizmo was added.
   - Toolbar menus: main's toolbars were redone since (a corner mark, menus open on hover or
     press), so the arrow no longer has to be hit.

The work is PR #185's (closed unmerged in November), brought onto main.
