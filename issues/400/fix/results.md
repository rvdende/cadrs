# tools/benchmark, before and after

`tools/benchmark/bench.py`, flat assemblies of six small parts (tens of triangles each), 1600 ×
1000 window, Ryzen with 12 threads, 16 GB, Radeon RX 6700 XT. Bold is over the limit a person
will put up with (see `tools/benchmark/README.md`).

## After (this branch)

Frames (idle, orbit, hover, drag): the 95th percentile of the stretch. Select and undo: the
frame that did it. Open: every frame until the app has no work left. Each press is checked: the
click selected one part, the drag made one undo step, the undo took it back.

| size | open | idle | orbit | hover | select | drag | undo | peak RSS | stored | wall |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 127.2 ms | 6.1 ms | 6.0 ms | 5.6 ms | 11.7 ms | 6.1 ms | 7.7 ms | 548 MB | 0.1 MB | 5 s |
| 1,000 | 228.2 ms | 5.2 ms | 6.9 ms | 6.5 ms | 16.0 ms | 7.1 ms | 22.7 ms | 618 MB | 0.8 MB | 5 s |
| 10,000 | 741.6 ms | 6.2 ms | 15.9 ms | 18.7 ms | 41.8 ms | 25.1 ms | 167.3 ms | 1.2 GB | 7.1 MB | 10 s |
| 100,000 | 7.6 s | **22.2 ms** | **43.4 ms** | **106.9 ms** | **694.8 ms** | **317.3 ms** | **1.9 s** | 5.3 GB | 70.5 MB | 51 s |

The same 100,000 parts through nested modules of 1,000 (`--nest 1000`): open 5.5 s, idle
**16.9 ms**, orbit **42.8 ms**, hover **75.9 ms**, select 189.1 ms, drag **334.3 ms**, undo
**1.9 s**, 5.0 GB; the document is 0.8 MB stored instead of 70.5 MB.

**10,000 instances are inside every limit. 100,000 open and can be looked at; picking,
dragging and undoing there are slow.** Sizes between were not run, and nothing was run above
100,000: at 53 KB an instance, 300,000 would need about 16 GB and a million about 50 GB.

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

| parts | features | open | idle | orbit | hover | peak RSS |
| --- | --- | --- | --- | --- | --- | --- |
| 10 | 110 | 339.5 ms | 5.8 ms | 5.7 ms | 5.4 ms | 557 MB |
| 50 | 550 | 1.2 s | 5.4 ms | 6.4 ms | 5.3 ms | 596 MB |
| 200 | 2,200 | 4.5 s | 5.8 ms | 6.5 ms | 5.4 ms | 741 MB |

No limit was found for Part Studios: larger ones were not run, and editing a feature (a
rebuild) is not measured yet.

## What this does not measure

- **Graphics memory and the GPU's time.** The parts are tens of triangles; nothing here says
  what happens with 300 to 5,000 triangles a part, which is where stand-ins would count.
- **Mates.** The assemblies have none.
- **The sizes the issue names** (300,000 to 500,000): memory stops this computer first.

## What stops a million

Memory: 53 KB an instance at 100,000. With blocks alone (`--kinds 1`) it was 24 KB, and drawing
nothing (`--no-gpu`) changed little, so about half is each instance's own copy of its part's
geometry and half the rest of what is kept for every instance. Then, at 100,000, everything
that starts over for every instance when one thing changes: a click, a drag's frame, an undo.
See `../PLAN.md`.
