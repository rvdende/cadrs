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
(`fix/time-passes-incremental.txt`), 10.1 s in all: type checking is 0.2 s and borrow checking
0.3 s, since the incremental cache answers them. What is left is done for the whole crate
every time, whatever changed. The largest passes (they overlap and nest, so the rows don't add
up to the total):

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
Only the incremental rebuild was profiled, and only on this machine: no cold build, no laptop,
no CI run was measured for this piece.

## Why nothing could be lifted out as it stood

154 of `cadrs_app`'s 180 top-level modules (280k of the 293k lines in them; `lib.rs` is the
rest of the crate's 297k) form one cycle: each reaches every other through some chain of
`use`. An area can only become a crate above the rest once
the rest stops naming it. For `cam` that was six places:

| the shared part's | called | now |
|---|---|---|
| `document` (a tab's toolbar and panel) | `cam::toolbar`, `cam::panel` | `areas::TabArea`, looked up by the tab's kind |
| `assembly::list` (the panel's width) | `cam::PANEL_W` | `areas::TabPanel::width` |
| `script` (`cam …` steps) | `cam::script` | `areas::Steps` (the area says which steps are its own, and runs them) |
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

An edit in CAM code is four times faster. An edit anywhere else costs what it did. The last
three rows are a second or so lower, but that is not this change: crates it didn't touch moved
by as much between the two runs (`cadrs_core` 7.3 → 6.3, `cadrs_kernel` 5.3 → 3.8), so one run
each can't tell a difference that small. What can be said is that `cadrs_app` lost 15k of its
297k lines and still takes about 10 s, and that the area is rebuilt after it (1.1 s, started
as soon as `cadrs_app`'s metadata is written, so the two overlap).

## Where the plan ends

That is the trade of this layout, and what to expect of the pieces to come:

- Each area's own edits get fast: its crate and the link.
- The four areas the issue names are 57k of the 297k lines (19 %). With all of them out,
  `cadrs_app` is still about 240k lines, and an edit in it, in `cadrs_core` or in the kernel
  still pays for it: perhaps 2 s less than today, with the areas rebuilt side by side after it.
  The issue's "every edit anywhere costs 25 s of `cadrs_app`" is answered for edits inside an
  area only.
- Edits in the shared part get faster only as it shrinks. That needs `assembly` (32k) and
  `collab` (10k) and then the shared part itself cut into layers, which is what the last line
  of `PLAN.md` is there to decide, with the numbers from the pieces before it.
- Pull requests' CI pays once for this: the Linux test job builds the tests of every crate,
  and the tests of an area need `cadrs_app` built as a library as well as for its own tests,
  where before only the second was built. Later areas add only their own, small, builds.
  The two builds of `cadrs_app` become ready together, so cargo started both at once: 14 GB
  each on a runner with 16. The first run got through on swap (41 min, `cadrs_app` 15 of
  them), the second lost the runner after an hour. CI's Linux job now builds the tests in
  two steps (every test but the areas', then the rest), so `cadrs_app` is compiled once at
  a time; the same units either way (`cargo test … --no-run --unit-graph -Z
  unstable-options`: 1072 of the 1074).

## Noticed while moving it

With `cam` a crate whose modules are private, the compiler found what nothing used:
`MachineView::work` and `shown_axes`, `machine_view::place` (its test now spells the
composition out) and a re-export. They are gone.

## Measured, piece 2 (`drawing`)

Main has built by the files' contents since the cam piece (`.cargo/config.toml`,
`checksum-freshness`), so a touch rebuilds nothing: each file had a comment appended, then
`cargo build -r --timings`, and was put back (`fix/drawing-before.txt`,
`fix/drawing-after.txt`; one run each, same machine). Seconds.

| file changed | before | after | what is rebuilt after |
|---|---:|---:|---|
| a Drawing file (`drawing/toolbar.rs`) | 14.7 | **4.2** | cadrs_app_drawing 1.5, link 2.1 |
| `cadrs_app/src/transform_ui.rs` | 14.7 | 13.9 | cadrs_app 11.1, cadrs_app_drawing 1.5, cadrs_app_cam 1.2, link 2.2 |
| `cadrs_core/src/transform.rs` | 23.4 | 35.4 | cadrs_core 20.8, cadrs_app 12.8, … |
| `cadrs_kernel/src/lib.rs` | 29.8 | 35.2 | cadrs_core 13.5, cadrs_app 12.3, cadrs_kernel 11.2, … |

An edit in Drawing code is three and a half times faster. The last two rows are noise, not
this change: `cadrs_core`, which this didn't touch, took 14.0 s in one run and 20.8 s in the
other. `cadrs_app` lost another 22k lines (260k left of the 297k) and takes about 11–12 s.

What the shared part called in `drawing`, and what it calls now:

| the shared part's | called | now |
|---|---|---|
| `document` (the tab's toolbar; Create Drawing, Export) | `drawing::toolbar`, `create_dialog`, `export_dialog` | `areas::TabArea`; `drawing_area::DrawingCalls` |
| `parts_list`, `sheetmetal_table`, `assembly::menu` | Create Drawing (of a part, of a flat pattern) | `drawing_area::DrawingCalls` |
| `parts_list` | `flat_views::is_sheet_metal_part` | `drawing_area::is_sheet_metal_part` (it only reads the document) |
| `collab` (others' pointers on a sheet, the view they point at, what someone is doing) | `DrawingUi`, `current_view`, `sheet_area`, `views::ViewCache` | `drawing_area::DrawingShown`, which the area keeps up to date |
| `reference_manager` (its place, right of the Sheets pane) | `DrawingUi::sheets_open`, `panels::SHEETS_WIDTH` | `DrawingShown::left_pane` |
| `linked` (the Insert view dialog's version browser) | `view_tools::InsertViewState` | `linked::InsertViewBrowser` |
| `script` (`flat-drawing …` steps; `section-…` queries) | `flat_views::script`, `views::ViewScene`, `DrawingUi` | `areas::Steps`; `areas::Probe` (new) |
| `mcp` (`create_drawing`, `add_view`, `edit_view`, `add_section_view`, `add_note`, `add_annotation`, `show_section`) | the view tools | the calls moved to `cadrs_app_drawing::mcp` |

With the area's modules private, five unused things showed up: `insert_bom_from_menu`,
`view_center`, `center_of`, `create_dialog::reference_to` (now `drawing_area`'s) and the
`Thumbs` alias. They are gone.

Eleven scenarios fail on this branch, all assembly and revolve ones whose parts don't build
(`course_asm_*`, `course_ps7_revolve_types`, `course_tips_scale`, `issue389_mate_limits_reversed`);
the two tried fail the same way on main at 3f85a048.


## Measured, piece 3 (`eda` and `pcb`)

One crate, `cadrs_app_eda`, not two: `eda` and `pcb` use each other throughout, and
`board_in_studio` and `board_fit` (boards in Part Studios and assemblies) use both. With
`mcp_board` that is 24k lines; `cadrs_app` has 236k left. Measured as before
(`fix/eda-before.txt`, `fix/eda-after.txt`). Seconds.

| file changed | before | after | what is rebuilt after |
|---|---:|---:|---|
| `eda/ui.rs` | 11.6 | **4.1** | cadrs_app_eda 1.6, link 2.0 |
| `pcb/panes.rs` | 11.3 | **5.3** | cadrs_app_eda 1.6, link 2.8 |
| `cadrs_app/src/transform_ui.rs` | 11.3 | 11.8 | cadrs_app 9.2, the three areas 1.2–1.8, link 2.0 |

The last row was 25.1 and 19.9 s in two earlier runs with the machine's load average about 10;
11.8 s is the run on a quiet machine. An edit in the PCB Studio or the boards' views is two
to three times faster. An edit in the shared part costs what it did.

What the rest of the app read or called in them, and what it does now:

| the shared part's | read or called | now |
|---|---|---|
| `viewport`, `assembly`, `collab::pointers`, `rename_key`, `spacemouse`, … | `Eda2d`, `EdaUi`, `EdaPointer`, `Mode`, `Subject`, `PlaneHost` | moved down to `eda_area` (state, no behaviour; the area keeps them) |
| `assembly`, `derived_ui`, `document` | `board_in_studio`'s `instance_board`, `board_of_occurrence`, `boards_inside`, `set_view`, `BoardEditing`, `BoardTarget` | moved down to `eda_area` (they only read or change the document) |
| `document` (Feature list's board items), `assembly::menu` (Edit layout, Show layout) | `begin_edit`, `create_from_sketch`, `unlink_outline`, `link_outline_menu`, `pcb::show_board`, `eda::set_mode_of` | `eda_area::EdaCalls` |
| `document` (the PCB Studio's toolbar and panel), `assembly::list` (its width) | `pcb::toolbar`, `pcb::panel`, `pcb::PANEL_W` | `areas::TabArea` |
| `viewport` (F flips a selected footprint; Align's pick; zoom to fit on a board) | `LayoutState`, `FitState`, `PcbScene` | `eda_area::EdaShown`, which the area keeps up to date; `EdaCalls::fit_points` |
| `collab::presence` (what someone is doing, drawing, has selected) | `SchState`, `LayoutState` | `eda_area::Presence` |
| `thumbnail` (a board's thumbnail) | `pcb::view`, `eda::design` | `eda_area::BoardThumbnail` |
| `script` (`board …`, `pcb-…`, `eda-…` steps) | `board_in_studio::script`, `is_script_command` | `areas::Steps` |
| `mcp` (the board tools) | `mcp_board` | `areas::McpCalls` |
| `collab::comments`, `share_dialog`, `preferences_dialog` | `pcb::dialogs::set_text` | `cadrs_ui::input::set_field_text` |

`cadrs_app`'s `kicad` and `easyeda` features went with the code that used them: they are
`cadrs_app_eda`'s now, and the other areas depend on plain `cadrs_app`.

With the area's modules private, four unused things showed up: `PcbManip::dragging`,
`Online::busy`, `PcbBodyMesh::name` and `EdaClick::Secondary`'s point. They are gone.

## Measured, piece 4 (the social side)

Not in the first plan: picked after the eda piece by measuring every group of modules left in
`cadrs_app`, by size and by how many of the shared part's modules use it. The social side
(18 modules, 14k lines) was used by 7: the start page, the account menu, the app and document
menus, the notices, `script` and `network`. Everything else that size was used by 15 or more
(sheet metal's dialogs, `collab`, `sketch*`), except the Simulation, Render and Variable Studio
tabs (7.6k lines between them), the next candidates. One crate, `cadrs_app_social` (15k lines
with its tests); `cadrs_app` has 222k left. Measured as before (`fix/social-before.txt`,
`fix/social-after.txt`), on a busy machine (load average 8 to 34 through both): the crates'
own times are the steadier numbers. Seconds.

| file changed | before | after | what is rebuilt after |
|---|---:|---:|---|
| `organization.rs` | 13.3 (cadrs_app 9.2) | **5.3** | cadrs_app_social 2.5, link 2.2 |
| `wallet_ui.rs` | 20.3 (cadrs_app 9.7) | **7.0** | cadrs_app_social 1.4, link 3.9 |
| `cadrs_app/src/transform_ui.rs` | 29.6 (cadrs_app 16.5) | 15.8 (cadrs_app 13.1) | cadrs_app, the four areas, link |

What the shared part called in it, and what it calls now:

| the shared part's | called | now |
|---|---|---|
| `identity` (the account menu: organizations, invitations, New organization…, the wallet, Link a device, Join an account) | `social`, `credits`, `org_logo`, `org_sync`, `organization`, `org_create`, `wallet_ui`, `pairing_ui` | `SocialCalls::account_entries`, `account_action`; the menu itself (identities, preferences, the folded top bar) stays below |
| `landing` (Quote requests, Find a shop, Public chat, Add contact; opening an organization's document) | `request_quote`, `find_shop`, `public_chat_ui`, `organization::open` | `SocialCalls` |
| `landing`'s Marketplace panel | its Shops pane (`landing_market.rs`, all of it) | the panel, its Designs and the `Market` state stay below (`landing_market.rs`, 157 lines); the area fills the Shops pane (`SocialCalls::shops_pane`, its `market.rs`) |
| `app_menu` (Request a quote…), `notifications` (a letter's news) | `request_quote::open`, `open_requests` | `SocialCalls` |
| `script` (`org …` steps) | `org_script::script` | `areas::Steps` |
| `network` | `identity::IdentityList` | unchanged: `identity` stayed |

`tests/social_flow.rs` and `tests/credits_flow.rs` drive the area's plugins directly, so they
moved to `crates/cadrs_app_social/tests`, and the modules they use are public there.
`cadrs_app` no longer needs `cadrs_credits`, nor the phone's crates and tokio for its tests.
