# #318 Frames...

1. **The problem.** A frame is many bodies and large, and drawings met that badly in the
   four ways the report lists (five pieces of work, see `PLAN.md`).
2. **Does it fit.** Yes: frames, their cut lists and their drawings are things that get made.
3. **The way.** One change for each piece. The section failure was the bug of #413, fixed in
   #423; this piece adds the tests on the frames sample.

**Piece 1, checked.** `a_frame_is_sectioned` (the welded frames: through the gate's
rails, and a horizontal line through the uprights and gussets; in CI) and
`the_other_frames_are_sectioned` (slow, not run by CI: the handrail's bend, along the coped
branch, and the workbench three ways). Each view builds, shows fewer distinct parts than the
studio has and hatches what it cuts.

`fix/before.txt`: a throwaway version of the test (three vertical cuts of each studio,
printing each result) run with `section.rs`, `rebuild.rs` and `views.rs` checked out as at
e237ca09, the commit before #423: all six failed. `fix/after.txt`: the tests now.

Not shown here: a section view of a frame placed by hand in the app's drawing; the tests
call what the drawing calls (`views::project`).
