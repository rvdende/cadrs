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

Results go to `target/benchmark/<time>/`: `results.md` (the table), `results.json` (every
number), and per size the scenario it ran, its `log.txt` and the app's output.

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

The app command behind it is `bench-assembly` / `bench-studio` (`cadrs_app::bench`), which a
scenario of your own can use too.

## What it does, and the limits

| Column | What is done | What is judged | Limit |
| --- | --- | --- | --- |
| open | The document opens on its assembly | all the frames until the view has settled | 10 s |
| idle | Nothing, for 60 frames | a frame (p95) | 16.7 ms |
| orbit | The view is turned with the right button, 40 steps | a frame (p95) | 33.4 ms |
| hover | The pointer crosses the view, 40 steps | a frame (p95) | 50 ms |
| select | A click on the part in the middle of the view | all of it | 250 ms |
| drag | That part is dragged, 30 steps | a frame (p95) | 50 ms |
| undo | Ctrl+Z | all of it | 1 s |

The limits are what a person will put up with: 60 frames a second at rest, 30 while turning,
20 under the pointer, a quarter of a second for a click to show, a second for an undo, ten for a
document to open. They are in `LIMITS` at the top of `bench.py`.

Also reported: **shown** (how many parts the assembly shows), **peak RSS** (the most memory the
app held, where it is the largest of the runs so far), **save** (the size of the document as it
is stored), and **wall** (the whole run; ✗ where it was stopped).

A size that takes longer than `--budget` seconds in all (300) is stopped, and the report says
after which step: that step is where that size got stuck. The sizes after it are not run unless
`--keep-going` is given.

The app is run with `CADRS_NO_VSYNC=1`, so a frame's time is what it cost, not the display's
refresh. Before the frames, `bench-assembly` times the document's own operations and prints them
(they are in `results.json` under `bench`): **build**, **occurrences** (flattening the assembly
into the parts it shows), **clone** (a copy of the document: an undo step keeps two),
**save** and **load**.

## Reading a result

Numbers depend on the machine: compare runs on one machine, before and after a change. To see
what a slow frame was spent on, run the size's scenario by hand with the app's own tools:

```
cd target/benchmark/<time>/<size> && CADRS_SLOW_FRAMES=50 CADRS_FRAME_PROFILE=1 \
    ../../../release/cadrs --headless --scenario bench --out out
```
