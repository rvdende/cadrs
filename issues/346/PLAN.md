# #346 Sketch pattern (linear and circular): plan

- [x] Linear pattern in a sketch: one or two directions (a sketch line or a sketch axis), count and distance (#388)
- [x] Circular pattern in a sketch: centre, count and total angle (#388)
- [x] Editing the seed moves every copy; one undo step; saved with the document; found by Search tools (#388)
- [x] **Centered** for a linear direction, and **Equal spacing** off for a circular pattern (the angle is then between instances), as the part Pattern has them (#403)
- [x] Circular copies that keep the seed's orientation: **Rotate instances** cleared (#403)
- [x] A part's edge as a linear direction: picked in the direction field, used as a linked construction line (#403)
- [x] A part's vertex as a circular pattern's centre, used as a point held where it is (#403)
- [x] The pattern on the sketch: a marker (Edit pattern, Delete) and its count, spacing and angle, each edited in place (#403)
- [x] Drag arrows while the dialog is open: each direction's distance, a circular pattern's angle; the numbers shown and edited during the preview (#403)
- [x] Onshape import: a sketch's linear pattern arrives as a pattern where its copies match one (`cadrs_onshape::sketch::native_patterns`)
- [x] Onshape import: a sketch's circular pattern arrives as a pattern (`native_circular`; fixture `crates/cadrs_onshape/tests/fixtures/sketch_patterns`) (#403)

Not planned:

- A row in the feature list. A sketch pattern lives in its sketch; it is opened from its marker
  on the sketch (Edit pattern), or by selecting one of its entities and choosing the tool again.
- Onshape export: cadrs has no Onshape exporter.

## How cadmpeg models the same thing (checked 2026-12-01, at the commit Cargo.lock pins)

cadmpeg's neutral model has sketch patterns (`cadmpeg-ir/src/sketches.rs`:
`SketchRectangularPattern`, `SketchCircularPattern`). Only its Fusion reader makes them; its
Onshape reader (`cadmpeg-codec-onshape/src/reader/sketch.rs`) reads no sketch pattern constraint,
and `cadrs_cadir` maps none to a cadrs pattern. So there is no cadmpeg Onshape code to follow for
this; what there is to keep in step with is the model:

| cadmpeg | cadrs (`cadrs_sketch::pattern`) |
|---|---|
| Seed entities, then instances with their entities in seed order | The same (`SketchPattern::curves`, `Instance::curves`) |
| Rectangular: two directions, rows of instances counted from 0 | The same (`Instance::i`, `j`); a centered direction keeps the grid index and moves the seed's place (`PatternKind::seed`) |
| A direction's distance is `Spacing` (between neighbours) or `Span` (seed to last) | Spacing only. Span is the linear twin of the circular **Equal spacing** |
| Circular: centre, and each instance's signed angle from the seed | Centre, count, angle and `equal_spacing`; an instance's angle is worked out, not stored |

Related work this points at, outside what #346 asks:

- [ ] A linear direction's distance as the whole span (cadmpeg's `Span`), named Equal spacing as
      the circular one, so both sketch patterns and both of cadmpeg's forms map one to one.
- [ ] `cadrs_cadir`: a sketch pattern in a file read by cadmpeg (Fusion today) arrives as a
      cadrs pattern.
- When the Onshape circular import is built (above), shape it as `native_patterns` does for
  linear, and so that the same check could take a cadmpeg circular pattern: seed, centre, and
  per-instance angle matched against the copies.
