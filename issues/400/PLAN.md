# Issue 400: assembly part count limits

Where cadrs stops being usable as an assembly grows, and what moves that. Each piece is useful
by itself; the benchmark says what each one bought (`tools/benchmark`, `fix/results.md`).

- [x] **The benchmark.** `tools/benchmark/bench.py`: assemblies (flat and nested) and Part
  Studios of growing size in the real app, the frames of what a person does against limits, the
  memory and the stored size, and the largest size inside each limit.
- [x] **Nothing quadratic, nothing on an idle frame.** Parts found by id; the instance list
  built through a window and only when it changes; touching faces found by a sweep; a pick
  that asks a part's box first and looks at the parts near the pointer once; the systems that
  went through every instance each frame gated on change; edges only where they can be seen; a
  drag that solves what the dragged part is tied to, not the whole assembly.
  100 → 10,000 instances inside every limit; 100,000 opens (7.6 s) and can be looked at.
- [ ] **An instance is its part and a placement until it is touched.** Today every instance has
  its own copy of its part's geometry and its own part, settings and entity: about 50 KB each, so a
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
- [ ] **A change costs what changed.** At 100,000 a click is 0.7 s, a drag's frame 0.3 s and an
  undo 1.9 s, because each starts everything over for every instance: the placements, the
  list's rows, the bounds, the degrees of freedom, the connectors. Each of them should take
  what changed. An undo step also keeps two copies of the assembly, the history another, and
  saving writes every instance as text (70 MB at 100,000, over the package's 512 MiB cap at
  about 700,000): keep what a command changed, and store placements compactly.
- [ ] **Many interacting mates.** The benchmark's assemblies have no mates yet: add chains,
  loops and replicated mates to it, then measure solve time and what stays exact. A drag now
  solves one tied group, still with dense matrices: a group of thousands needs sparse ones.
- [ ] **The benchmark's own gaps.** Parts of 300 to 5,000 triangles and the GPU's memory and
  time (what the issue names first); sizes between the decades; an edit and its rebuild in a
  Part Studio; a run that says what a frame was spent on by itself.
- [ ] **The other lists.** The Bill of materials and the mates list still go through every
  instance when they rebuild; Find in instance list works on a long list, box select projects
  every vertex of every part.
