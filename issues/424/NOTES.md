# #424 Line to create section view should be editable

The request, whole: "Line to create section view should be editable (move, adjust length,
attach to view geometry with relations)".

1. **The problem.** A section's cutting line could only be drawn once. To cut elsewhere, or
   at another angle, the section had to be deleted and made again, losing its dimensions and
   notes; and a line drawn through a hole stayed where it was when the hole moved.
2. **Does it fit.** Yes. Drawings are what gets handed to whoever makes the part, and a
   section through a feature has to stay through it when the part changes.
3. **The way.** No dialog, mode or tool: the line is taken hold of where it is.
   - Drag the line: it moves sideways, the cut with it. Near a point of the parent view it
     goes through the point, keeping its angle, and is held through it
     (`SectionLine::through`): the line then moves sideways with the point.
   - Drag an end along the line: longer or shorter. Aside: the line turns (level or upright
     from the other end when nearly so).
   - Drop an end on a point of the parent view (a circle's centre, an edge's end or middle,
     the points dimensions already snap to): the end is held there (`SectionLine::ends`, a
     `PointRef` as dimensions keep). When the part changes and the drawing is updated, the
     line follows; with one end held it keeps its direction and length.
   - The section is cut again while dragging (`DrawingUi::section_live`): the newest place
     of the line once the cut before it has arrived, so cuts never queue behind the pointer.
   - One undo step for a drag (`DrawingOp::SetView`); Esc leaves the line as it was.

**Choices worth a look.**
- *A turned line doesn't turn the view.* A section made at an angle is laid out folded from
  its parent, so it is drawn turned. Turning the line of a section that is already placed
  leaves the view where it is, the cut drawn at the angle it was drawn at, and suppresses
  its alignment (its arrows now point elsewhere; the view's menu shows it and can put it
  back in line). The first version swung the view round its parent and turned it with the
  line, which moved everything dimensioned in it across the sheet.
- *An end keeps the line's angle.* Dragging an end changes the length only, until it is
  pulled well aside (six pick distances) or dropped on a point of the view; a hand following
  the line no longer turns it. The end is caught from three times as far as the line, past
  the tip too.
- *Length is how the line is drawn, not what is cut.* The whole part is cut along the line,
  as before. Until an end has been dragged the line is drawn right across its parent (as
  every existing section is); after that it is as long as its ends say (`trimmed`).
- *Dragging the line itself lets go of held ends*: it can't both move freely and stay on
  them.
- *A click still opens the section in its Part Studio*; only a press that moves is a drag.
  Where a dimension or note lies over the line, the press goes to that, as before.
- Saved drawings read as before: the two new fields are left out when unset.

**Also here: the hatch** (asked for while trying this on the benchcad drawing, whose section
is drawn on the slant with walls about a millimetre thick). ANSI31's 45° at 3.175 mm ran
square across those walls, one line every few millimetres, and didn't read as cut material.
`hatch_style` now halves the spacing (to 1.59, then 0.79 mm) while it is wider than the cut
faces are thick (area over half the outline's length, on paper), and turns the hatch to 45°
from the outline's main direction where that is within 15° of the hatch's own. Level, thick
sections are hatched as before; thin or slanted ones change in existing drawings.

**Checked.**
- `cadrs_drawing` unit tests (`update.rs`): moved sideways, an end along the line, an end
  aside (the view neither moves nor turns on the sheet, and both ends lie in the cutting
  plane), an end held on a centre following the model, and the grips.
- Scenario `drawing_section_line` (headless, no GPU, by its `Expect…` steps): a section
  placed on the Universal Joint drawing; its line dragged (the sheet shows the new cut
  before release, the document only after); an end shortened; the end dropped on a
  counterbored hole's centre (held, the view where it was, alignment suppressed); undo.
  Pictures of the same run: `fix/01…06`.
- The 26 drawing and section scenarios, the app's, drawing's and UI crate's tests, clippy.

**Not in this.** Holding the line itself on an edge (parallel or collinear to it), and a
held end shown with a relation's mark when the line isn't lit.
