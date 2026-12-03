# Issue 400: assembly part count limits

Where cadrs stops being usable as an assembly grows, and what moves that. Each piece is useful
by itself; the benchmark says what each one bought (`tools/benchmark`, `fix/results.md`).
Measured on a Ryzen 5 5600X, 16 GB, Radeon RX 6700 XT.

- [x] **The benchmark.** `tools/benchmark/bench.py`: assemblies (flat and nested) and Part
  Studios of growing size in the real app, the frames of what a person does against limits, the
  memory and the stored size, and the largest size inside each limit.
- [x] **Nothing quadratic, nothing on an idle frame.** Parts found by id; the instance list
  built through a window and only when it changes; touching faces found by a sweep; a pick
  that asks a part's box first; the systems that went through every instance each frame gated
  on change; edges only where they can be seen; a drag that solves what the dragged part is
  tied to. 100 → 10,000 instances inside every limit.
- [x] **An instance is its part and a placement until it is touched.** `SolidRef`: a part of
  an assembly is its seed's solid and a pose; a solid of its own is made only when something
  reads it there. Picks (faces, edges, vertices), box select, the triad, the outlines and the
  hover tint read it through the placement, so looking at an assembly makes none: 45 of a
  million after the pointer's pass, 50 after a click, a drag and an undo.
- [x] **One draw for many instances.** `cadrs_app::part_batches`: the placements of a seed are
  drawn from one mesh and a buffer of placements a region, with no entity each, in a pipeline
  of its own. A region is culled, and drawn at the level its parts' size on screen asks for:
  the box, three coarser meshes the kernel makes of the exact geometry
  (`cadrs_core::display::DisplayQuality`: Draft, Low, Medium) or the full one a Part Studio
  shows. A view that falls behind draws coarser (`Governor`), and keeps to twelve million
  triangles while it can (a box is the least a part is drawn as: two million parts in view
  are twenty-four million). GPU buffers a view hasn't drawn for a while are dropped. **Preferences › Interface › Display quality** fixes one quality instead.
- [x] **Picks through a tree.** `part_tree::PartTree` over the shown parts' boxes, kept with
  the index and refitted when parts move; a pick walks the parts along its ray nearest first.
- [x] **A change costs what changed.** The instances are a list in pieces shared by every copy
  of the document (`InstanceList`: a move copies one piece of 1,024, an undo step keeps that
  piece) with an index by id; the mates are one shared list (`Shared`). A change that only
  moved instances places those instances' parts where they stand (`place_moved_instances`),
  and what follows the parts takes the few that moved: the index, the tree, the batches, the
  edges, the rows, the mate errors. A drag starts from what the dragged instances are tied
  to. A big document is stored an instance a line: 326 MB for a million (700 before, over the
  package's 512 MiB cap). At a million: a click 73 ms, a drag's frame 6 ms, an undo 76 ms.
- [x] **Many interacting mates**, as far as measured. The benchmark mates instances in chains
  or closed loops (`--mates`) and fails a run whose mates don't hold after the drag and after
  its undo. 300,000 instances in chains of ten (270,000 mates) are inside every limit. The
  mates list builds the rows near what it shows; degrees of freedom are counted for the
  instances whose rows are built; after a move the mates of what moved are measured again.
  **Not done: sparse matrices for one big tied group.** The solver is still dense: a drag's
  frame is 19 ms for a chain of 30 moving links and 57 ms for one of 50 (over the 50 ms
  limit), and grows with the cube. Replicated mates and relations are not in the benchmark.
- [x] **The benchmark's own gaps.** Parts with holes (`--part-holes`: 7,000 to 19,000
  triangles each); triangles drawn and GPU buffers in the table, and `--gpu-cost` for the
  frames with nothing drawn; sizes between the decades by default; a Part Studio's edit
  (`edit`); `--profile` lists what each stretch's slowest frame was spent on. The click and
  the drag aim at a known solid spot (the middle of the view can be a hole).
- [x] **The other lists.** The mates list is windowed and made only when what it shows
  changes; box select asks the parts whose boxes reach the box, through the tree, and reads
  points through placements; Find in instance list scrolls to a row that isn't built. The Bill
  of materials is as it was: worked out while its panel is open, a pass through the instances
  on each change.

## What limits it now

- **Memory**: about 2.3 KB an instance (2.8 GB at a million, 5.1 GB at two million), in the
  document's instance (344 bytes), its occurrence (408), its part (272), its placement and the
  maps that find them. Two million instances run here (every limit but the idle frame, 17.7 ms
  against 16.7); more needs more memory than this computer has.
- **One big tied group** (above): the dense solver.
- **An early edit in a long Part Studio**: changing the first of 200 plates' thickness
  rebuilds every feature after it, 6 s (50 plates: 0.7 s). The benchmark measures it now; it
  is the Part Studio's rebuild, not the assembly's.
- **A change that isn't a move** (an instance added, hidden or suppressed, a mate added, a
  preview that isn't a drag): every instance is placed again and the mates' rows and errors
  are worked out for every mate. A move takes what moved.
- **Views other than the shaded ones**: the hidden-line modes keep every edge and work its
  lines out on the processor, and the translucent, analysis and edges-only modes draw every
  part as an entity, as before. (The shaded views draw their parts' edges with the batches,
  on the graphics card: each part's by its own size on screen, coming in over a quarter of
  the size they begin at, and about four million pieces of edge a view. Over that, the
  size they begin at goes up for every part alike; a part 56 px across or more keeps its
  edges whatever the count, up to twice the budget, where the regions furthest from the eye
  go without. Up to a hundred selected parts are outlined with lines of their own, at any
  size; more are outlined by their strokes, as the edges are.)
- **A seed of thousands of pieces of edge** (a perforated sheet, a thread) placed a thousand
  times: its strokes are as fine far away as close by, so a region of them is millions of
  pieces and, while it is in view and large, takes the budget from smaller parts. Coarser
  strokes for parts small on screen, as the meshes have, would mend it. (With such regions
  the size edges begin at, in perspective, moves in steps as one comes into view: it is
  placed by the share of one size inside the budget, and a size is a region's worth.)
- **What the benchmark's numbers are of**: a document made in memory (reading the stored one
  is timed apart, `bench load`), six different parts, the view fitted or isometric. A
  document of thousands of different heavy parts is not measured.
- **An edge or a vertex behind the first face under the pointer** is not picked in a scene
  of more than 2,000 parts (it is in a smaller one).
