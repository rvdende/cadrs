# tools/benchmark, before and after

`tools/benchmark/bench.py`, 1600 × 1000 window, Ryzen 5 5600X (12 threads), 16 GB, Radeon
RX 6700 XT. Bold is over the limit a person
will put up with (see `tools/benchmark/README.md`).

## After (this branch)

Frames (idle, orbit, hover, drag): the 95th percentile of the stretch. Select and undo: the
frame that did it. Open: every frame until the app has no work left. Each press is checked: the
click selected one part, the drag made one undo step, the undo took it back; with mates, they
hold after the drag and after its undo. **drawn**: the triangles the view draws of the assembly
at rest, all of it in view. Bold is over the limit.

### Flat: n instances of six small parts

| size | open | idle | orbit | hover | select | drag | undo | peak RSS | stored | drawn | GPU buffers |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 121 ms | 4.8 ms | 5.3 ms | 5.0 ms | 10.6 ms | 4.9 ms | 6.3 ms | 556 MB | 0.1 MB | | |
| 1,000 | 209 ms | 4.6 ms | 6.4 ms | 5.7 ms | 9.8 ms | 5.3 ms | 14.3 ms | 619 MB | 0.8 MB | | |
| 10,000 | 217 ms | 5.0 ms | 11.3 ms | 9.3 ms | 13.9 ms | 8.9 ms | 9.8 ms | 691 MB | 3.2 MB | 0.3 M | 0.7 MB |
| 100,000 | 440 ms | 4.6 ms | 5.7 ms | 5.0 ms | 10.9 ms | 4.7 ms | 12.9 ms | 773 MB | 32 MB | 2.5 M | 6.5 MB |
| 300,000 | 1.1 s | 4.5 ms | 7.1 ms | 5.4 ms | 24.4 ms | 4.7 ms | 28.1 ms | 1.2 GB | 98 MB | 3.6 M | 19 MB |
| 1,000,000 | 3.9 s | 11.0 ms | 11.9 ms | 7.6 ms | 73.8 ms | 6.0 ms | 76.3 ms | 2.8 GB | 326 MB | 12.0 M | 64 MB |
| 2,000,000 | 8.1 s | **17.7 ms** | 18.0 ms | 11.6 ms | 188.7 ms | 11.5 ms | 140.9 ms | 5.1 GB | 652 MB | 24.0 M | 128 MB |

A million instances are inside every limit. (Up to 2,000 parts each part is an entity, as
before: nothing is drawn in batches, so the last two columns are empty.)

### Nested: the same parts through modules of 1,000 (`--nest 1000`)

| size | open | idle | orbit | hover | select | drag | undo | peak RSS | stored |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 10,000 | 166 ms | 7.2 ms | 13.4 ms | 9.4 ms | 14.2 ms | 9.2 ms | 18.1 ms | 721 MB | 0.8 MB |
| 100,000 | 402 ms | 5.2 ms | 6.4 ms | 5.6 ms | 11.2 ms | 7.2 ms | 13.4 ms | 745 MB | 0.8 MB |
| 1,000,000 | 5.4 s | 10.2 ms | 11.8 ms | 7.8 ms | 10.3 ms | 7.1 ms | 45.5 ms | 2.6 GB | 1.3 MB |

The drag moves the module the part is in: a thousand parts as one.

### Heavy parts and mates (`--part-holes 8 --mates chain:10`)

Parts of 7,000 to 19,000 triangles each, mated in chains of ten (nine mates a chain).

| size | mates | open | idle | orbit | hover | select | drag | undo | peak RSS | stored | drawn |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 10,000 | 9,000 | 706 ms | 15.8 ms | 29.6 ms | 10.9 ms | 27.4 ms | 10.1 ms | 42.0 ms | 1.3 GB | 7.2 MB | 11.8 M |
| 100,000 | 90,000 | 2.4 s | 6.2 ms | 7.5 ms | 6.9 ms | 19.3 ms | 7.7 ms | 115 ms | 2.2 GB | 73 MB | 10.9 M |
| 300,000 | 270,000 | 7.5 s | 9.3 ms | 11.7 ms | 10.2 ms | 34.4 ms | 10.6 ms | 336 ms | 6.0 GB | 221 MB | 3.6 M |

(10,000 is the slowest to draw: its parts are large enough on screen for their draft meshes,
11.8 million triangles; larger assemblies' parts are smaller and are boxes.) Closed loops of
four (`--mates loops`, 30,000 instances): open 1.0 s, idle 5.3 ms, drag 5.9 ms, undo 37 ms.

Long chains (`--mates chain:50`, plain parts): the drag's frame is 18.7 ms with chains of 30
moving links (27,000 instances) and **57.0 ms** with chains of 50 (125,000). The solver is
dense: one tied group of more than about 40 moving bodies drags slower than the limit.

### In perspective (`--perspective`)

| size | open | idle | orbit | hover | select | drag | undo |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100,000 | 470 ms | 7.4 ms | 7.1 ms | 9.3 ms | 12.5 ms | 5.9 ms | 13.2 ms |
| 1,000,000 | 4.1 s | **24.2 ms** | 18.8 ms | 11.0 ms | 90.0 ms | 10.0 ms | 73.2 ms |

Before the edges went by each part's size where it is nearest, a perspective view of 100,000
instances took 1.3 to 2.5 s a frame (every part's edges, every frame). At a million the
idle frame is the drawing's (twelve million triangles).

### Zoomed in, with the edges on the graphics card (`near`)

The table above is from before the batches drew their parts' edges. Zoomed in until a part
is some tens of pixels across, the lines of every part in view were made again on every
move of the view, tens of thousands of parts a frame: a few frames a second at 100,000.
The edges are strokes drawn with the batches now, and the `near` stretch turns such a view.

| 100,000, in perspective | open | idle | orbit | hover | select | drag | undo | near |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| nothing drawn (`--no-gpu`) | 364 ms | 3.6 ms | 3.8 ms | 3.6 ms | 9.0 ms | 3.5 ms | 11.5 ms | 3.7 ms |

The row is the app's own work, which no longer grows with what is in view. The drawing
adds the strokes' cost: the `near` frame was 6.0 ms with half a million pieces of edge in
view and 9.3 ms with three million, about 1.1 ms a million (Radeon RX 6700 XT, at
1800 x 1000). A view draws four million at most (`part_batches::EDGE_BUDGET`; in
perspective a fade's width more), and never more than eight.

### What it took, at a million (flat)

| | open | idle | orbit | hover | select | drag | undo | peak RSS |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| main | did not finish at 10,000 | | | | | | | |
| first round (300,000: 5.8 s) | did not fit | | | | | | | |
| placements drawn in batches | 10.6 s | 14.6 ms | 20.1 ms | 47.4 ms | 700 ms | 65.4 ms | 3.3 s | 5.3 GB |
| a change costs what it changes | 3.9 s | 11.0 ms | 11.9 ms | 7.6 ms | 73.8 ms | 6.0 ms | 76.3 ms | 2.8 GB |

## Before (main at 43d7b4ff)

Measured with the first version of the script (`../baseline.md`). Its open, idle, orbit and
hover are the same measure as above. Its select and undo were the whole stretch, not the frame;
and its drag pressed on the selected part's triad and moved nothing, so those three are left
out here.

| size | open | idle | orbit | hover | peak RSS | wall |
| --- | --- | --- | --- | --- | --- | --- |
| 100 | 126.7 ms | 5.8 ms | 6.1 ms | 6.0 ms | 561 MB | 4 s |
| 1,000 | 425.5 ms | **18.3 ms** | 20.4 ms | 22.2 ms | 701 MB | 13 s |
| 10,000 | **10.3 s** | **884.4 ms** | not reached | | 2.5 GB | stopped at 300 s |

A real drag before: with every other fix of this branch in but not the drag's, dragging one
part was 31 ms a frame at 100 instances and did not finish at 1,000 (stopped after 200 s): the
whole assembly was solved for one part's move.

Largest size inside every limit that could be measured then: **100 before, 10,000 after**.

## Part Studios (`--studio`, 4 holes a plate: 11 features each)

| parts | features | open | idle | orbit | hover | edit | peak RSS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 10 | 110 | 347 ms | 4.7 ms | 5.1 ms | 5.1 ms | 163 ms | 559 MB |
| 50 | 550 | 1.3 s | 4.8 ms | 5.3 ms | 5.8 ms | 722 ms | 663 MB |
| 200 | 2,200 | 5.1 s | 4.5 ms | 5.7 ms | 6.1 ms | **6.0 s** | 1.0 GB |

**edit**: the first plate's thickness changed. Every feature after it is rebuilt, which is
what the six seconds are.

## What this does not measure

- The GPU's own time (no timer queries): `--gpu-cost` runs a size again with nothing drawn,
  and the difference is the drawing's.
- Replicated mates and relations.

## What limits it now

See `../PLAN.md`: memory (about 2.3 KB an instance), one big tied group of mates (a dense
solver), and a long Part Studio's rebuild after an early edit.
