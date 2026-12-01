# tools/benchmark, before and after

`tools/benchmark/bench.py`, flat assemblies of six small parts, 1600 × 1000 window, Ryzen with
12 threads, 16 GB, Radeon RX 6700 XT. Frames are the 95th percentile of their stretch; open,
select and undo are the whole of it. Bold is over the limit a person will put up with (see
`tools/benchmark/README.md`).

## Before (main at 43d7b4ff)

| size | open | idle | orbit | hover | select | drag | undo | peak RSS | wall |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 126.7 ms | 5.8 ms | 6.1 ms | 6.0 ms | 69.6 ms | 6.0 ms | 66.5 ms | 561 MB | 4 s |
| 1,000 | 425.5 ms | **18.3 ms** | 20.4 ms | 22.2 ms | 218.2 ms | 20.5 ms | 245.3 ms | 701 MB | 13 s |
| 10,000 | **10.3 s** | **884.4 ms** | — | — | — | — | — | 2.5 GB | stopped at 300 s |
| 100,000 | not run: 10,000 did not finish | | | | | | | | |

## After (this branch)

| size | open | idle | orbit | hover | select | drag | undo | peak RSS | wall |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 127.9 ms | 5.6 ms | 6.1 ms | 5.8 ms | 65.8 ms | 5.8 ms | 57.8 ms | 544 MB | 4 s |
| 1,000 | 195.5 ms | 5.1 ms | 6.8 ms | 5.9 ms | 51.2 ms | 5.5 ms | 57.8 ms | 628 MB | 4 s |
| 10,000 | 813.7 ms | 6.0 ms | 16.0 ms | 13.7 ms | 68.1 ms | 6.6 ms | 67.8 ms | 1.1 GB | 6 s |
| 100,000 | 7.9 s | **22.1 ms** | **43.3 ms** | 46.8 ms | 205.7 ms | 16.4 ms | 179.8 ms | 4.9 GB | 22 s |

The same 100,000 parts through nested modules of 1,000 (`--nest 1000`): open 5.6 s, idle
**17.0 ms**, orbit **43.4 ms**, hover 44.1 ms, select 211.1 ms, drag 16.6 ms, undo 179.2 ms,
4.8 GB; the document is 0.8 MB stored instead of 70.5 MB.

Largest size inside every limit: **100 before, 10,000 after**. At 100,000, five of the seven
are inside (it did not open before).

## Part Studios (`--studio`, 4 holes a plate: 11 features each)

| parts | features | open | idle | orbit | hover | peak RSS |
| --- | --- | --- | --- | --- | --- | --- |
| 10 | 110 | 339.5 ms | 5.8 ms | 5.7 ms | 5.4 ms | 557 MB |
| 50 | 550 | 1.2 s | 5.4 ms | 6.4 ms | 5.3 ms | 596 MB |
| 200 | 2,200 | 4.5 s | 5.8 ms | 6.5 ms | 5.4 ms | 741 MB |

## What stops a million

Memory: 49 KB an instance at 100,000. With blocks alone (`--kinds 1`) it is 24 KB, and
drawing nothing (`--no-gpu`) changes little, so about half is each instance's own copy of its
part's geometry and half the rest of what is kept for every instance (its part, its settings,
its entity). A million instances would need about 50 GB. See `../PLAN.md`.
