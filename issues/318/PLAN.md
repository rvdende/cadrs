# #318 Frames...

The report lists four things met while drawing a frame. Each is a change of its own.

- [x] **A section view fails.** Every section of a frame failed with "Section cut failed:
  operation failed: the result is empty": a frame is a body for each member, and a cut
  takes some away whole. Fixed by #423 (issue #413); `a_frame_is_sectioned` in
  `crates/cadrs_core/tests/drawing_sections.rs` holds it on the frames sample.
- [ ] **A new view is always 1:1.** A 1.7 m frame lands far off the sheet. A new view should
  start at the standard scale that fits it on the sheet (and say which), still changeable.
  See also #330 (own scales; views following the sheet's scale).
- [ ] **Making a view is slow.** Measured on the frames sample: the first view 3 to 5 s
  (22 and 12 bodies, about 200 edges), a section 0.5 to 0.7 s. Trace where it goes (the
  studio's rebuild, the hidden-line pass over many bodies) and fix that.
- [ ] **The cut list can't be added to a drawing.** A cut list table on the sheet, as the
  hole table and the bill of materials are (`cadrs_drawing::table`), kept up to date with
  the Part Studio's cut list.
- [ ] **A sketch can't reference what is off its plane.** Sketching a hole on a member:
  snapping, dimensions and constraints to edges and points of other members that don't lie
  in the sketch's plane (projected onto it, as Use does by hand).
