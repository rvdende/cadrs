# Issue 400: notes

**1. What problem did they have, apart from the fix they suggest?** A person with a master
assembly of 300,000 to 500,000 parts needs to keep working in it: turn the view, find and pick
a part, move one. Nobody knew at what size cadrs stops allowing that. It stopped at about 1,000
instances, with parts of tens of triangles: bookkeeping that went through every instance for
every instance, on every frame, long before graphics memory could matter. (With heavier parts, of thousands of triangles each, drawing them does matter: a
view now draws each part as finely as its size on screen needs.)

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

## The second round (to a million)

- **Entities were the frame.** At 300,000 the idle frame was 38 ms, most of it Bevy's own work
  per entity. The placements of a seed are drawn in batches now (`part_batches`), with levels
  of detail from the kernel (the same conversion from exact geometry at coarser settings, so a
  hole becomes a hexagon, never a different shape) down to a box.
- **Every change started over.** A move of one instance of a million copied the instance list
  (344 MB), flattened the assembly twice, placed a million parts and rebuilt every list. The
  instance list is in shared pieces now, and a change that only moved instances is told apart
  (the document, with the old instances put back, is the document last placed) and applied to
  what moved.
- **Reading made solids.** A pick, a box select, a selection's outline, the triad's place and
  the measurement each read every point of the parts they touched, which made an instance
  into a solid of its own (tens to hundreds of kilobytes). They read the seed through the
  placement now. `CADRS_PLACEMENT_TRACE=<n>` says who makes the n-th.
- **The benchmark lied twice.** Its drag pressed the selected part's triad and moved nothing
  (round one), and its click landed on a hole's edge at one size, so the drag became a box
  select (this round). It aims at a known solid spot now and checks every press.
- **Main was broken by its own commit while this was merged** (091102b9: a field skipped when
  empty in a mesh that crosses as bincode). Fixed in the merge, with a test, since the
  assembly scenarios can't pass without it.
- **A mistake of mine, undone**: a script that added `.into()` where the compiler asked for it
  followed the compiler's span into the toolchain's own `alloc/src/macros.rs` and wrote there
  ten times. The file is back to what it was (checked by its size and content); the script
  now only writes inside `crates/`.

## What a review of the second round found (rated 6 of 10), and what was done

Fixed: the kernel process no longer stripped or shared part meshes (`each_solid` changed a
copy: a regression of this branch); the frame-rate governor took an app at rest for a slow
view (its quarter-second ticks) and would have turned a view left alone into boxes; lines
kept under a solid's address could be given to a later solid at that address after a move;
edge and vertex picks through the tree could miss in perspective; the next move after a
change that isn't one fell back to placing everything; a Replicate's targets weren't tied to
its copies; a subassembly's parts were found by guessing where their numbers stop; a
thumbnail made a solid of every instance; GPU buffers were never dropped; the benchmark's
mates check asked the app's own tally. Tests added: the moved-instances path against placing
everything again (parts and subassemblies, move and undo), the named generations, the mesh
transfer's sharing. And, found by trying it in a window: a perspective view worked every
part's edges out on every frame (1.3 to 2.5 s at 100,000).

## Edges, from trying it by hand

Three things the benchmark didn't show and a window did, each fixed in this branch:

- **Zoomed in, the frame went to the edges** (a recording: 80 to 430 ms a frame at 100,000
  once parts were large enough for theirs). Their lines were made and sent again on every
  move of the view. The batches draw their parts' edges themselves now: a seed's edges are a
  buffer of strokes, drawn once a region with the region's placements, their width given on
  screen by the shader (`part_batches/edge.wgsl`); the outlines of curved faces come from
  the faces' shader. Nothing is made or sent when the view moves. Lines are still made for
  the parts that aren't in a batch and for those hovered, selected or failing. The benchmark
  has a stretch for it (**near**).
- **A hover from among the parts, in perspective**, took every box with a corner behind the
  eye as under the pointer and read half the assembly (1.3 s at 100,000, 13.9 s at a
  million). A box is tested against the line of sight.
- **The edges came in blocks.** A region of about a thousand parts had its edges or not, by
  its nearest corner, and over the budget the regions nearest the view's middle kept theirs:
  boxes of outlined parts among parts of the same size without. A part has its edges by its
  own size on screen now (the shader tells, from how far across its seed is), and the budget
  raises the size they begin at for every part alike.

A second review (a fresh agent, the edges' code alone) rated that 6 out of 10 and found,
all mended:

- the curved faces' outline took a derivative under a test of what differs between pixels,
  which WebGPU refuses: in a browser the faces' shader would not have compiled and no batch
  would have been drawn. Nothing compiled the shaders outside a window; a test checks them
  now (naga), and that they declare the view as it is sent;
- the budget could leave a view with no edges at all (the regions round the eye all count as
  the largest there can be, and a cut at their size took them all; parts all of one size,
  seen straight on, went and came back at once). Edges thin out between three quarters of
  the budget and all of it, and a part 56 px across or more keeps its own;
- the assembly's root row selected left every part without edges, and many parts selected
  were still lines made on every move of the view: the batches outline their selected and
  hovered parts themselves;
- a small hole in a large part was a diamond (the strokes' tolerance went by the part's size
  alone);
- a region drawn as boxes kept its parts' real edges over them.

A third read of those fixes (7 out of 10) found what they had brought, mended too:

- the size that keeps its edges replaced the budget's rule where it should only have added
  to it: parts all of one size lost their edges between 45 and 56 px across. It is the
  larger of the two now, and a test walks that band;
- with that size the budget had no upper end (a view straight on through a deep stack, or
  many kinds of part scattered through the assembly, each kind one region with the eye in
  it): at twice the budget the regions furthest from the eye go without;
- "outlined at any size while few are marked" counted regions, not parts, and changed with
  the view; the lines never took over when the batches stopped. It goes by how many parts
  are marked: up to a hundred, the lines outline them as before (and the batches draw no
  stroke of theirs under that); more, the batches do, and those parts are not gone through
  on every frame;
- the rule is come to over a few frames, so a region coming into view, or the governor
  stepping, doesn't flick every edge at once;
- the shaders' test compares the view's fields by name and order, not only its size, and
  looks for a derivative under a branch or after a return.

A fourth read (8 out of 10) found one fault in those, and smaller things, mended too:

- the rule in use while a view moves (on its way to the new one) gave the regions past
  twice the budget their edges back: the cap held only at rest, and the far regions lost
  their edges whole a moment after the view stopped. Which regions have edges is worked
  out from the rule in use, cap and all (`BatchScene::edged`, tested with rules on the way);
- a selected part under the pointer, with more than a hundred selected, had the batch's
  stroke under the lines' hover outline. A placement says when the lines outline its part
  (the part under the pointer, or its row's), and it has no stroke of the batch's then;
- a row of many occurrences hovered was still gone through part by part, each looked for
  in a list: the ones the batches outline are left out, and the rest are looked up;
- one shown part outside the batches (a see-through cover, a surface) brought back the
  search for every part large enough on screen, on each move of the view: up to two
  thousand such parts are asked one by one, and nothing else is looked through;
- seen in perspective the budget's cut was a step (a share of the edges at one distance,
  none past it): edges come in from none there;
- the rule is come to by time (two thirds of the way in 60 ms), not by frames.

A fifth read (8.5 out of 10) found these, mended too:

- a click on a Bill of materials row selects its occurrences where the pointer rests: all
  of them were under the pointer and selected, so none was the batches' to outline and
  each was gone through for lines, searching the selection's list (a sixth of the
  assembly, on every frame). Who outlines a marked part is one rule now
  (`part_batches::Outline`, `Marks::outline`), said in each placement and asked by
  `parts`: more than a hundred parts under the pointer are the batches', selected or not;
  what is marked is taken in one place (`PartBatches::mark`), which says which parts to
  place again, tested through a selection, a hover, a row, the display mode and back. The
  benchmark's scenario checks a row's five hundred, hovered then clicked, and the whole
  assembly;
- in perspective the budget's cut came in at full strength as the count crossed where the
  budget begins: what showed until then lost half its edges at once. The cut lies between
  sizes by the share of the last one inside the budget, so it moves with the count (a
  view in perspective draws up to a fade's width of edges past its budget for it);
- more than two thousand parts outside the batches brought the old search back whole: the
  batches' parts are left out of it. A shaded view without edges looked for parts with
  edges too, to draw none;
- the rule's step is 50 ms at most, so the frame after a rest eases too.

A sixth read (9 out of 10) found nothing new wrong, and these to finish:

- `draw_part_edges` still did work as large as the selection on each frame with a part
  under the pointer: a set of every selected part made again, each asked who outlines
  it. The selection's parts are kept from one change to the next (`parts::MarkedParts`),
  with the ones that may need lines of their own, a hovered row's the same; a part is
  looked up in a set to tell whether it is selected;
- the three places that decided which marked parts are gone through share one rule;
- tests through `sync` on the benchmark's assembly (the batches made with parts marked, the
  display mode, a hundred crossed both ways, the assembly built again), for what `parts`
  keeps to line against who outlines each part, and for which parts are looked at for
  plain edges (all in batches, a few outside, very many outside, without edges, a
  hidden-line mode).

A seventh read (9.5 out of 10) found nothing wrong in that, and one thing earlier reads
missed:

- `sync_batches` compared the selected parts, the tinted ones and those under the pointer
  with what the batches had on every frame: a row of 166,000 occurrences selected under
  the pointer was some 330,000 look-ups a frame, idle ones too. `sync` is told when they
  may have changed (`BatchInput::marks`) and compares them then;
- a part with a face, an edge or a vertex hovered asked the selection's list about each of
  its faces and edges; it asks a set now (`MarkedParts::within`);
- tests: a part drawn apart with nothing else changed is kept for lines; the same sets
  again place nothing again; a subassembly's instance selected, its parts the lines' when
  few and the batches' when many.

An eighth read (9.8 out of 10) found nothing wrong, and:

- the set of selected picks held the parts selected whole too, which nothing asks it for
  (166,000 picks of 200 bytes for a row); it holds the faces, edges and vertices;
- the test did not tell the new telling apart from comparing: it does now (the display
  mode changed with nothing told, and other parts given as selected without being told);
- outside these files, in the BOM panel (as it is on main): with the panel open, each
  frame listed every row's picks and searched the selection's list for each, and listed
  and compared the hovered row's occurrences. Both are worked out when the selection, the
  BOM or the view's occurrences change (`bom_panel::rows_selected`, with a test against
  the old rule; `bom_hover`).

A ninth read rated the edges and outlines 10 out of 10, and of the BOM panel's change
asked for a test that tells a row's instances from its occurrences (it does now), nothing
worked out for a closed panel, and found a row added to the selection with Ctrl or Shift
searching the selection's list for each of its parts: looked up now.

Left: back edges behind a thin face show at a distance (the lines hid them at rest); a
line drawn over a batch's edge (a failing part's outline, a feature's row hovered, a
member of an open composite part) is in front of it by a small margin of depth, thin close
to the eye in a view straight on; a stroke crossing both a section's cut and the near
plane is cut a little off; the hard cap on edges goes by region, and a region past it
keeps the outlines of its curved faces; a document with a composite part, or a feature's
row hovered, still goes through every shown part for lines; with seeds heavy in edges the
size edges begin at, in perspective, moves in steps (the plan's "What limits it now").

A mistake of mine on the way: a test asked `simplify_polyline` for a tolerance below zero,
which put a straight run's span back without end and took the machine's memory (the
terminal with it, three times). The simplifier ends at any tolerance and has a test; the
app's tests were run under a memory limit after that.

Not done, and said so in the plan: sparse solving for one big tied group; benchmark runs on
a stored document, zoomed in, or of thousands of different heavy parts; the full path for
changes that aren't moves.

## Left as it is, on purpose

- The edge threshold (2,000 parts, 14 px) and the edges' budget (four million pieces a view)
  are constants, not preferences: a good default before a setting.
- The benchmark is run by hand, not in CI: its numbers are a machine's. The scenario
  `bench_assembly` (3,000 instances) is what CI runs.
