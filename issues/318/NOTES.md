# #318 Frames...

1. **The problem.** Drawings assumed one small part; a frame is many bodies and large. Four
   symptoms in the report (see `PLAN.md`).
2. **Does it fit.** Yes: frames, their cut lists and their drawings are things that get made.
3. **The way.** One change for each symptom. The section failure was #413's fault, fixed in
   #423; this piece adds the test on the frames sample.

**Piece 1, checked.** `a_frame_is_sectioned`: both studios of the frames sample, three cuts
each. With the section code as it was before #423 every one of the six failed
(`fix/before.txt`); now each builds, drops the members before the cut and hatches what it
cuts (`fix/after.txt`).
