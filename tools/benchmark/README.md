# The benchmark: where cadrs stops being usable

`bench.py` runs the real app, headless, on documents of growing size and does in each what a
person does. It reports how long the frames of each thing took, what the run needed in memory,
and the largest size at which each stays inside its limit (issue 400).

```
cargo build -r
tools/benchmark/bench.py                          # assemblies of 100 … 1,000,000 instances
tools/benchmark/bench.py --sizes 1000,50000       # those sizes
tools/benchmark/bench.py --nest 1000              # the same parts through nested modules
tools/benchmark/bench.py --studio --sizes 10,50   # Part Studios of that many parts
tools/benchmark/bench.py --no-gpu                 # what the app computes, with nothing drawn
```

Results go to `target/benchmark/<time>/` (or `--out`, a new or empty folder): `results.md` (the
table), `results.json` (every number), and per size the scenario it ran, its `log.txt` and the
app's output.

## What it builds

- **An assembly** (`cadrs_core::samples::bench`): `n` instances of six small parts (a block, a
  round bar, an angle, a plate with a hole, a hexagon bar, a channel), one per cell of a cube of
  cells 60 mm apart. A million instances are a block 6 m on a side. `--kinds` takes fewer
  different parts.
- **Nested** (`--nest m`): the top assembly places a **Module** assembly of `m` instances
  `n / m` times. As many parts on screen, from far fewer instances in the document, which is how
  a master assembly is built.
- **A Part Studio** (`--studio`): `n` plates in a row, each with `--holes` pockets (3 + 2 per
  hole features a plate), from `cadrs_core::samples::scale`.

The app commands behind it are `bench-assembly`, `bench-times` and `bench-studio`
(`cadrs_app::bench`), which a scenario of your own can use too.

## What it does, and the limits

| Column | What is done | What is judged | Limit |
| --- | --- | --- | --- |
| open | The document opens on its assembly | every frame until the app has no work left | 10 s |
| idle | Nothing, for 60 frames | a frame (p95) | 16.7 ms |
| orbit | The view is turned with the right button, 40 steps | a frame (p95) | 33.4 ms |
| hover | The pointer crosses the view, 40 steps | a frame (p95) | 50 ms |
| select | A click on the part in the middle of the view | the frame that did it (the slowest) | 250 ms |
| drag | That part is dragged, 30 steps | a frame (p95) | 50 ms |
| undo | Ctrl+Z | the frame that did it (the slowest) | 1 s |

The limits are what a person will put up with: 60 frames a second at rest, 30 while turning,
20 under the pointer or while dragging, a quarter of a second for a click to show, a second for
an undo, ten for a document to open. They are in `LIMITS` at the top of `bench.py`.

**Each press is checked**, so a run never reports how quick nothing was: after the click one
thing is selected, after the drag there is one undo step, after Ctrl+Z none (the app's probes
`selected` and `undo-steps`). A run where one of them isn't so fails, and the report says where.

Also reported: **shown** (how many parts the assembly shows), **peak RSS** (the most memory the
app's own process held; the kernel's process, small here, is not in it), **stored** (the size
of the document as it is saved), and **wall** (the whole run; ✗ where it was stopped).

A size that takes longer than `--budget` seconds in all (300) is stopped, and the report says
after which step: that step is where that size got stuck. The sizes after it are not run unless
`--keep-going` is given. A size that looks too big for the memory this computer has free (from
what the two sizes before it needed) is not started, since it would take the desktop down long
before it failed; `--any-memory` runs it anyway.

The app is run with `CADRS_NO_VSYNC=1`, so a frame's time is what it cost, not the display's
refresh. Before the document is opened, `bench-times` times the document's own operations and
prints them (they are in `results.json` under `bench`): **build**, **occurrences** (flattening
the assembly into the parts it shows), **clone** (a copy of the document: an undo step keeps
two), **save** and **load**.

## What it does not measure yet

- **Graphics memory and the GPU's time.** The parts are tens of triangles each, so the limits
  found are the app's bookkeeping, not what a scene of heavy parts costs to draw.
- **Mates.** The assemblies have none.
- **Sizes between** those given: the largest size inside a limit is the largest of the sizes
  run. Give `--sizes` with the steps wanted.
- **Editing in a Part Studio** (a feature changed, the rebuild after it).

## Reading a result

Numbers depend on the machine: compare runs on one machine, before and after a change. To see
what a slow frame was spent on, run the size's scenario by hand with the app's own tools:

```
cd target/benchmark/<time>/<size> && CADRS_SLOW_FRAMES=50 CADRS_FRAME_PROFILE=1 \
    ../../../release/cadrs --headless --scenario bench --out out
```
