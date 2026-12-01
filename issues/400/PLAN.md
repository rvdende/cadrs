# Issue 400: assembly part count limits

Where cadrs stops being usable as an assembly grows, and what moves that. Each piece is useful
by itself; the benchmark says what each one bought (`tools/benchmark`, `fix/results.md`).

- [x] **The benchmark.** `tools/benchmark/bench.py`: assemblies (flat and nested) and Part
  Studios of growing size in the real app, the frames of what a person does against limits, the
  memory and the stored size, and the largest size inside each limit.
- [x] **Nothing quadratic, nothing on an idle frame.** Parts found by id; the instance list
  built through a window and only when it changes; touching faces found by a sweep; a pick
  that asks a part's box first and looks at the parts near the pointer once; the systems that
  went through every instance each frame gated on change; edges only where they can be seen.
  100 → 10,000 instances inside every limit; 100,000 opens and works (5 of 7 limits).
- [ ] **An instance is its part and a placement until it is touched.** Today every instance has
  its own copy of its part's geometry and its own part, settings and entity: 49 KB each, so a
  million needs 50 GB. Keep an instance as (source part, pose) and make its world-space solid
  only when it is hovered, picked, mated, measured or dragged. This is the piece that decides
  whether a million opens at all.
- [ ] **One draw for many instances.** An entity a part is Bevy's own cost per frame (visibility,
  extraction, batching): 13 ms of the 22 ms idle frame at 100,000. Draw the instances of one
  part from one buffer of placements, and merge what is far away into stand-ins (a box, then
  nothing) by size on screen, as the edges already are.
- [ ] **Picks through a tree.** A pick still tests every part's box (once per pointer
  position): 5 ms at 100,000, 50 ms at a million. A tree over the parts' boxes, kept with the
  index.
- [ ] **A drag moves what is mated to it.** Dragging solves the whole assembly with dense
  matrices over every free instance (cubic). It is inside its limit to 100,000 unmated
  instances only because the live preview moves transforms; with mates it needs the dragged
  part's connected group alone, and sparse matrices for big groups.
- [ ] **Many interacting mates.** The benchmark's assemblies have no mates yet: add chains,
  loops and replicated mates to it, then measure solve time and what stays exact.
- [ ] **A change costs what changed.** An undo step keeps two copies of the assembly, the
  history another, and saving writes every instance as text (70 MB at 100,000, over the
  package's 512 MiB cap at about 700,000). Keep what a command changed, and store placements
  compactly.
- [ ] **The other lists.** The Bill of materials and the mates list still go through every
  instance when they rebuild; Find in instance list works on a long list, box select projects
  every vertex of every part.
