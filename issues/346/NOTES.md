# #346 Sketch pattern: Centered and Equal spacing

## The three questions

1. **What problem did they have?** Repeating sketch geometry by hand. Most of the tool exists
   since #388; of what they listed, "optional symmetric/centered placement" and "count and total
   angle (or angle between instances)" were missing.
2. **Does solving it serve cadrs?** Yes: sketching is under everything that gets designed.
3. **The best way, and is it what they asked?** What they asked, shaped as the part Pattern
   already has it: **Centered** per direction and **Equal spacing** for the angle, with the same
   names, the same strings and the same rule for an even count (one more on the far side). One
   concept in both tools rather than a second vocabulary for sketches.

## How

- `cadrs_sketch::pattern`: `Direction::centered`, `PatternKind::Circular::equal_spacing`. Neither
  is written while it is the usual (off, on), so documents saved before read and write the same.
- An instance is still named by its place in the grid from 0 (`PatternStep::i`, `j`). What
  changed is that the seed's own place is no longer always `(0, 0)`: `PatternKind::seed()` says
  which it is, and `PatternKind::offset(i, j)` gives the steps from it (negative before the seed).
  `transform` and the solver's `Patterned` residuals both go through `offset`.
- `cadrs_app::sketch_pattern`: the two checkboxes, in the draft, the dialog and its key.
- Scenario probes `sketch-min-x`, `sketch-max-x`, `sketch-min-y`, `sketch-max-y`.

## Left for later pieces (see PLAN.md)

Circular copies that keep the seed's orientation; a part's edge as a direction; Onshape's
circular sketch pattern arriving as a pattern.

## From review

- With Equal spacing cleared, an angle that brings an instance a whole turn round (the default
  360°, 4 × 120°) put copies exactly on the seed. `validate` now refuses a circular pattern whose
  instances would lie on each other, in either mode.
- Ticking or clearing Equal spacing restates the angle (span ↔ step), so the pattern on screen
  stays as it is and only what the number means changes (`Draft::set_equal_spacing`).
- Not done, and not asked: the part Pattern's circular Centered and flip have no twin in the
  sketch's Circular pattern.

## The pattern on the sketch: marker and numbers

Asked for next: a pattern shows on the sketch the way dimensions and constraints do, so its
settings can be changed later.

- **The marker** is a glyph group of its own (`sketch_glyphs::Host::Pattern`, icons
  `pattern-marker-linear` and `pattern-marker-circular`), and stands for the pattern through a new
  `SketchEntity::Pattern(PatternId)`. Not a representative hidden constraint: those are made
  again by every edit, so a selection or hover naming one would not outlive the edit, and Delete
  would have had to be caught wherever a constraint can be deleted. With the entity, hover,
  selection, Delete (`sketch_tools::delete_op`: `DeletePattern`), the menu (Edit pattern, Delete)
  and the Pattern tool (which opens on a selected pattern) all name the pattern itself.
- **The numbers** (`cadrs_sketch::pattern::PatternField`: count, spacing, angle) are laid out by
  `pattern::field_layout` as `cadrs_sketch::dimension::Layout`s, so they are drawn and kept clear
  of by the code that draws dimensions (`sketch_draw::draw_layout`), without being dimensions:
  the sketch holds none for them. The spacing reuses the straight dimension's layout
  (`dimension::span_layout`), the angle the angle dimension's arc (`dimension::sweep_layout`), the
  count the polygon's `6x` leader.
- **In place**: a double-click opens `cadrs_ui::DimEdit` on the number; Enter applies
  `pattern::set_field` (`EditPattern`, or `DeletePattern` at a count of 1 everywhere) as one undo
  step, and a value `PatternKind::validate` refuses is shown as the editor's error.
- Names for scenarios are in `sketch_pattern_labels`' module docs. The labels are
  `sketch-pattern-<n>-count`, not `sketch-pattern-count-<n>`: the dialog already has a field
  called `sketch-pattern-count-2`.
- Scenario `sketch_pattern_marker`.

## Drag arrows while a pattern is made or edited

- While the dialog is open the numbers on the sketch are the draft's (`Draft::shown_kind`, with
  the second direction even at a count of 1, so `1×` is there to raise), and one arrow per linear
  direction, or one for a circular pattern's angle, sets the distance or angle by dragging
  (`sketch_pattern::arrows`, `dragged`; the arithmetic is `cadrs_sketch::pattern::dragged_spacing`,
  `dragged_angle`, `drag_step`). No `SketchOp` until ✓.
- The arrows are the app's manipulator arrow (`manipulator::Arrow3d`, as the Section view's), so
  they are 3D entities with `Name`s but not UI nodes: a scenario drags one with `DragWorld` from a
  point on it. A circular pattern's is straight, along the turn at the instance its angle turns
  to; there is no curved arrow in the app to reuse.
- A drag is rounded to the next of 1, 2, 5 × 10ⁿ up from 4 px (0.5 mm and 1° at 12 px/mm): no
  other drag in the app rounds, but an unrounded 14.917 mm in the dialog is no use to anyone.
- A press on an arrow or on one of the draft's numbers is not a pick: `sketch_tools` leaves it
  alone (`sketch_pattern::takes_press`), so the dialog's Entities, Direction and Center fields
  fill as before from every other click.
- Scenario `sketch_pattern_arrows`.

## From review of the marker, labels and arrows

- The second direction's arrow, dragged at `1×`, turns the direction on: two instances, the
  distance from the seed to the pointer (`ArrowDrag::turns_on`).
- An angle's drag adds its turn move by move (`ArrowDrag::moved`, `pattern::turn_between`), so it
  goes past half a turn without flipping.
- An unused second direction along the first takes the default across it
  (`Draft::settle_second`, `pattern::default_second_axis`); two in use along one line have the
  second's labels and arrow on the other side of the row.
- A hovered or selected pattern's highlight asks sets (`sketch_draw::pattern_members`).
- The marker and the numbers show by one test (`pattern::readable`,
  `sketch_pattern_labels::shown`), not by Show constraints.

## The last three pieces (run on gray, 2026-12-02)

#403 was taken over from casper's claim to finish #346 in the one pull request.

1. **The problem**: the same as the issue's: repeated sketch geometry should be one editable
   operation. The three pieces left were a circular pattern whose copies don't turn (slots or
   text that must stay upright round a bolt circle), stepping along a part's edge rather than
   only a sketch line or axis, and Onshape documents whose circular sketch patterns arrived as
   loose copies.
2. **Does it fit?** Yes: all three make a sketch pattern describe what is being made, and the
   Onshape one keeps imported designs editable instead of frozen copies.
3. **The way chosen**:
   - **Rotate instances** (on by default) on the sketch's Circular pattern, not a new tool:
     cleared, each copy moves as far as the seed's anchor (its first curve's centre, else
     first point) goes round the centre (`pattern::anchor`, solver residual `PatternOrbit`).
     Written only when cleared, so saved documents are unchanged. A seed anchored on the centre
     is refused (every copy would lie on it). The part Pattern has no such option; it could
     take the same one later, but #346 is about the sketch.
   - **A part's edge** as a direction works the way the dimension tool already measures to one:
     the edge (any straight part edge, or an earlier sketch's line, projected into the plane)
     is used as a construction line linked to it, and the pattern steps along that line, so it
     follows the part. The use and the pattern are one undo step; a cancel takes the use back.
     Hover and pick come from `sketch_links` (as Use's), only while a direction field is
     active, and the sketch's own lines win under the pointer.
   - **Onshape's CIRCULAR_PATTERN**: instances keyed `localInstance<g>,<i>`, centre
     `localPivot` (a point of the pattern's own), `openPattern` for a part turn; no angle is
     stored, so the step is read off the solved copies and every copy checked against it
     (`native_circular`, sharing `curve_groups` with the linear one). The fixture was drawn in
     Onshape for the test and cut down to what the importer reads (no account data). The open
     case is tested by marking the fixture's Sketch 2 open, as the angle handle could not be
     dragged through the browser automation.
- Accepting a pattern's dialog unchanged no longer records an empty undo step (found by the
  Rotate instances scenario).

## From review of the last three pieces

- A part edge (or vertex) used by the dialog is used when picked (the preview needs its line)
  and remembered (`PatternTool::made`). On ✓ the ones nothing in the sketch names are removed
  by an edit (`remove_unnamed`), never by undoing, so ids stay valid and an edge picked and
  replaced is never left behind; the rest and the pattern squash into one undo step only while
  the dialog's uses are still the last steps (`uses_on_top`: the history's revision after the
  last use). Closing without ✓ undoes them in that case, and otherwise removes them, so a
  Ctrl+Z or another edit while the dialog is open is never undone by mistake (the second review
  found the first version undoing the hole after a Ctrl+Z in the dialog). The steps are
  counted (`used_steps`), not an undo length, which stops growing at the 200-step limit.
- The sketch's own ✓ and ✕ call `sketch_pattern::abandon` first: before, ✕ with an edge
  picked undid the sketch's own Cancel step after it was pushed, bringing a cancelled sketch
  back (scenario `sketch_pattern_part_edge` now checks that).
- The sketch's axes win over a part edge lying along them in a direction field.
- Rotate instances cleared refuses a seed sharing the centre point (that end would stay on the
  centre while the rest moves, so the copy turns anyway).
- "Centre point/vertex": a part vertex in the Center field is used as a point (`Link::Vertex`,
  held by Pierce, as the constraint tools use one), the same way as an edge for a direction.
- Onshape: a count that is a variable is read off the instance keys.
- Left as the maintainer decided in the plan: no row in the feature list, no Onshape export
  (cadrs has no Onshape exporter). Regions are not a sketch selection in cadrs; a region's
  curves (click, or a box) pattern the same.
