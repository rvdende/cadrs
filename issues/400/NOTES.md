# Issue 400: notes

**1. What problem did they have, apart from the fix they suggest?** A person with a master
assembly of 300,000 to 500,000 parts needs to keep working in it: turn the view, find and pick
a part, move one. Nobody knew at what size cadrs stops allowing that. It stopped at about 1,000
instances, with parts of tens of triangles: bookkeeping that went through every instance for
every instance, on every frame, long before graphics memory could matter. (What happens with
heavier parts is not measured yet.)

**2. Does solving it serve what cadrs is, and does it fit where it is heading?** Yes. Nested
assemblies multiply instance counts, and the scale to design for is a factory. Usable before
pretty: what is drawn may get coarser (edges already do), the model stays exact.

**3. What is the best way to solve it in cadrs, and is that what they asked for?** Measure,
then fix what the numbers say. The issue asks for the benchmark and for stand-ins; the benchmark
showed the stalls come long before polygons, so this round removed the quadratic work and the
per-frame work, and drew less only where it was free (edges of parts a few pixels across).
Stand-ins for the meshes come after the memory piece, since a stand-in for an instance that
still has its own copy of the geometry saves little.

## What was found (in the order the benchmark showed it)

| Size | What a frame was spent on | Fix |
| --- | --- | --- |
| 10,000 | every system that asks for parts by id, each going through the lists | an index by id |
| 10,000 | the cache marked changed every frame by the interference tints | written only when they differ |
| 10,000 | a row built for every instance, worked out every frame | built through a window, on change |
| 100,000 | 117 s finding touching faces pair by pair | a sweep along one axis |
| 100,000 | 23 to 137 s a pointer move: every solid indexed before its box was asked | the box first |
| 100,000 | 6 s of simulation inputs with the panel closed | only while it is open |
| 100,000 | connector glyphs, degrees of freedom, explode, edges, mesh placement on every frame | gated on change |
| 100,000 | edges of parts a few pixels across | not drawn in a big scene |
| 100,000 | a pick going through every part four to six times a pointer move | the parts near the pointer, found once |
| 1,000 | a drag solving every instance of the assembly (it never finished) | what the dragged part is tied to |

Also found: a label tooltip panicked the app on main (two text layouts in one bundle, from
975b27cd). Fixed here in its own commit, since every scenario that hovers a button failed.

## What a review of the first version found

The first numbers for select, drag and undo were wrong: the script summed quiet frames, and its
drag pressed on the selected part's triad and moved nothing. Each press is now checked (one
part selected, one undo step, none after Ctrl+Z), and the real drag turned out to be the worst
of all: the whole assembly solved for one part. Also fixed from it: meshes that stopped
following a live drag (my own gate), face picks that could miss in perspective, edges dropped
where edges are all there is to see (the hidden-line modes), a Shift+click range in the
windowed list, and the script reading the app's output late.

## Left as it is, on purpose

- The edge threshold (2,000 parts, 14 px) is a constant, not a preference: a good default
  before a setting.
- The benchmark is run by hand, not in CI: its numbers are a machine's. The scenario
  `bench_assembly` (3,000 instances) is what CI runs.
