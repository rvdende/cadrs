# Baseline: main at 43d7b4ff, before any change (Ryzen 12 threads, 16 GB, Radeon RX 6700 XT)


| size | shown | open | idle | orbit | hover | select | drag | undo | peak RSS | save | wall |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 100 | 126.7 ms | 5.8 ms | 6.1 ms | 6.0 ms | 69.6 ms | 6.0 ms | 66.5 ms | 561 MB | 0.1 MB | 4 s |
| 1,000 | 1,000 | 425.5 ms | **18.3 ms** | 20.4 ms | 22.2 ms | 218.2 ms | 20.5 ms | 245.3 ms | 701 MB | 0.8 MB | 13 s |
| 10,000 | 10,000 | **10.3 s** | **884.4 ms** | — | — | — | — | — | 2.5 GB | 7.1 MB | 300 s ✗ |

Bold is over the limit. Frames: p95 of the stretch; open, select and undo: the whole of it.

Largest size inside each limit:
- open (≤ 10 s): 1,000
- idle (≤ 16.7 ms): 100
- orbit (≤ 33.4 ms): 1,000
- hover (≤ 50.0 ms): 1,000
- select (≤ 250.0 ms): 1,000
- drag (≤ 50.0 ms): 1,000
- undo (≤ 1 s): 1,000
