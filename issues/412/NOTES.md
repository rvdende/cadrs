# #412 Build times: measurements, and splitting cadrs_app into crates

1. **The problem.** Every rebuild after an edit ends with a rebuild of `cadrs_app`, wherever the
   edit was: 25 s on the reporter's laptop, 10 s on this machine (i9-13900KF, 32 threads). That
   is paid many times a day by everyone who works on cadrs, and CI's memory peak is the same
   crate (14 GB of the runner's 16).
2. **Does it fit.** Yes. cadrs is an open source project that wants contributors, most of them
   on smaller machines than this one; and a crate boundary keeps an area from growing back into
   the rest.
3. **The way.** What was asked, one area at a time, starting with `cam`; the layout differs
   (see `PLAN.md`: the areas go above `cadrs_app`, which stays where it is).

## What the 10 s is

`cargo rustc -r -p cadrs_app --lib -- -Ztime-passes` after touching one file, nothing changed
(`fix/time-passes-incremental.txt`): type checking is 0.2 s and borrow checking 0.3 s, since the
incremental cache answers them. What is left is done for the whole crate every time, whatever
changed:

| s | pass |
|---:|---|
| 3.6 | `generate_crate_metadata` |
| 1.8 | `serialize_dep_graph` |
| 1.8 | `partition_and_assert_distinct_symbols` |
| 1.5 | monomorphization collector |
| 1.1 | `macro_expand_crate` |
| 0.6 | `resolve_crate` |

So the cost follows the crate's size, not the size of the edit, and a smaller crate is the
remedy: the issue's reading was right, though it is not type checking that takes the time.

## Why nothing could be lifted out as it stood

154 of `cadrs_app`'s 180 top-level modules (280k of 293k lines) form one cycle: each reaches
every other through some chain of `use`. An area can only become a crate above the rest once
the rest stops naming it. For `cam` that was six places:

| the shared part's | called | now |
|---|---|---|
| `document` (a tab's toolbar and panel) | `cam::toolbar`, `cam::panel` | `areas::TabArea` |
| `assembly::list` (the panel's width) | `cam::PANEL_W` | `areas::TabArea::panel_width` |
| `script` (`cam …` steps) | `cam::script` | `areas::Areas::step` |
| `mcp` (`get_cam`, `set_cam_machine`) | `mcp_machine`, which read `cam::Computed` | `areas::Areas::mcp`; the two tools moved to `cadrs_app_cam::mcp` |
| `request_quote` | `cam::compute::studio_parts` | `parts::studio_parts` (it only read the part cache) |
| `assembly::machine_builder` | the Machine dialog's controller fields, its form prefix and toast | `machine_form`, shared by both |

## Measured, piece 1 (`cam`)

Touch one file, then `cargo build -r --timings`; one run each, on the i9-13900KF
(`fix/before.txt`, `fix/after.txt`). Seconds.

| file touched | before | after | what is rebuilt after |
|---|---:|---:|---|
| a CAM file (`cam/toolbar.rs`) | 12.3 | **3.2** | cadrs_app_cam 1.0, link 1.8 |
| `cadrs_app/src/transform_ui.rs` | 12.5 | 12.1 | cadrs_app 9.8, cadrs_app_cam 1.1, link 1.8 |
| `cadrs_core/src/transform.rs` | 19.4 | 18.0 | cadrs_core 6.3, cadrs_app 9.8, cadrs_app_cam 1.1, link 1.8 |
| `cadrs_kernel/src/lib.rs` | 22.3 | 21.1 | cadrs_kernel 3.8, cadrs_core 5.5, cadrs_app 9.9, cadrs_app_cam 1.1, link 1.8 |

An edit in CAM code is four times faster. An edit anywhere else costs what it did: `cadrs_app`
lost 16k of its 297k lines (10.2 s → 9.8 s), and the area is rebuilt after it (1.1 s, started
as soon as `cadrs_app`'s metadata is written, so the two overlap). The second and later rows
differ from before by less than one run's noise. That is the trade of this layout, and what to
expect of the pieces to come: each area's own edits get fast; edits in the shared part get
faster only as it shrinks, and the areas above it rebuild side by side.
