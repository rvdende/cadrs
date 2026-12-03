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
- **Heavier parts** (`--part-holes k`, up to 15): `k` small holes through every part. A part
  of a dozen triangles becomes one of thousands (8 holes: 7,000 to 19,000 each), as real parts
  are, so the run says what drawing them costs.
- **Mates** (`--mates chain:<length>` or `--mates loops`, a flat assembly's): revolute mates
  between neighbouring instances, in rows of `length` (chains, free to fold) or round squares
  of four (closed loops, with more mates than they need). Every mate holds where the
  instances stand; the run fails if one doesn't after the drag or after its undo.
- **A Part Studio** (`--studio`): `n` plates in a row, each with `--holes` pockets (3 + 2 per
  hole features a plate), from `cadrs_core::samples::scale`.

The app commands behind it are `bench-assembly`, `bench-times`, `bench-studio`, `bench-edit`
and `bench-made` (`cadrs_app::bench`), which a scenario of your own can use too.

## What it does, and the limits

| Column | What is done | What is judged | Limit |
| --- | --- | --- | --- |
| open | The document opens on its assembly | every frame until the app has no work left | 10 s |
| idle | Nothing, for 60 frames | a frame (p95) | 16.7 ms |
| orbit | The view is turned with the right button, 40 steps | a frame (p95) | 33.4 ms |
| hover | The pointer crosses the view, 40 steps | a frame (p95) | 50 ms |
| select | A click on a part (a solid spot on one's top face, found from the sample's layout) | the frame that did it (the slowest) | 250 ms |
| drag | That part is dragged, 30 steps | a frame (p95) | 50 ms |
| undo | Ctrl+Z | the frame that did it (the slowest) | 1 s |
| near | The view is zoomed in until a part is some tens of pixels across (every part in view shows its edges), then turned, 40 steps | a frame (p95) | 33.4 ms |
| edit | `--studio`: the first plate's thickness is changed | the frame the rebuild is done in | 1 s |

The limits are what a person will put up with: 60 frames a second at rest, 30 while turning,
20 under the pointer or while dragging, a quarter of a second for a click to show, a second for
an undo, ten for a document to open. They are in `LIMITS` at the top of `bench.py`.

**Each press is checked**, so a run never reports how quick nothing was: after the click one
thing is selected, after the drag there is one undo step, after Ctrl+Z none (the app's probes
`selected` and `undo-steps`). A run where one of them isn't so fails, and the report says where.

Also reported: **shown** (how many parts the assembly shows), **peak RSS** (the most memory the
app's own process held; the kernel's process, small here, is not in it), **stored** (the size
of the document as it is saved), **drawn** (the triangles the view draws of the assembly at
rest, all of it in view), **GPU buffers** (what the assembly's meshes and placements take on
the graphics card), and **wall** (the whole run; ✗ where it was stopped). The log of a size
(`<size>/log.txt`) also says, after the opening, after the pointer's pass and at the end, how
much memory is held and how many instances have been made into solids of their own
(`bench made`: looking at an assembly should make few).

Two more runs of each size can be asked for:

- `--profile`: the size again with every system timed (which costs a fifth of each frame, so
  it is a run of its own). The report then lists, for each stretch, its slowest frame and the
  systems it was spent on: where to look when a number is over its limit.
- `--gpu-cost`: the size again with nothing drawn (`--no-gpu`). The report sets the two side
  by side: what is left is the app's own work, the difference is the drawing's.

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

## Trying a size by hand

`--export <folder>` writes each size's document as a `.cadrs` file and measures nothing:

```
tools/benchmark/bench.py --export target/benchmark/docs --sizes 10000,100000,1000000
tools/benchmark/bench.py --export target/benchmark/docs --sizes 100000 --part-holes 8 --mates chain:10
cargo run -r -- target/benchmark/docs/assembly-100000.cadrs
```

The file opens as any document does (it is imported into the documents page; open it and
its **Assembly 1** tab). The options that shape the assembly (`--kinds`, `--nest`,
`--part-holes`, `--mates`) apply. A million instances are a file of about 8 MB.

A real assembly can be tried the same way: with its Assembly tab open, the script command
`bench-array <n> [flexible]` (`cadrs_app::bench::array`; a scenario's `Custom("bench-array
100 flexible")`, or the MCP server's script tool) adds a tab with `n` instances of it in a
grid, as one undo step. They are instances of the assembly, so a change to it shows in every
one; `flexible` makes each one's mates act in the new tab, so each is posed by itself.

## What it does not measure

- **The GPU's own time**, apart from `--gpu-cost`'s difference: there are no timer queries.
- **Replicated mates and relations**: the mates are plain ones, in chains and loops.
- **Sizes between** those given: the largest size inside a limit is the largest of the sizes
  run. The default has the steps between the decades; give `--sizes` for others.

## Reading a result

Numbers depend on the machine: compare runs on one machine, before and after a change. To see
what a slow frame was spent on, give `--profile`, or run the size's scenario by hand with the
app's own tools:

```
cd target/benchmark/<time>/<size> && CADRS_SLOW_FRAMES=50 CADRS_FRAME_PROFILE=1 \
    ../../../release/cadrs --headless --scenario bench --out out
```
