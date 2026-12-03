# #412 Build times: splitting cadrs_app into crates: plan

One area per pull request, each merged to main before the next is started, so no pull request
grows large enough to collide with the others in flight. Each is measured before and after
(`issues/412/fix/`).

- [x] The registry an area fills in, so the shared part can call it without naming it
  (`cadrs_app::areas`: a kind of tab's toolbar and panel; the scenario steps it says are its
  own; MCP calls)
- [x] `cam` → `crates/cadrs_app_cam`
- [x] `drawing` → `crates/cadrs_app_drawing`. What collab and the Reference manager read of
  it is `drawing_area::DrawingShown`, which the area keeps up to date; the dialogs the rest
  opens in it are `drawing_area::DrawingCalls`; the Insert view browser is
  `linked::InsertViewBrowser`; its MCP calls, `flat-drawing` steps and `section-…` queries
  (`areas::Probe`) went with it. `drawing_sections` stays below (the Part Studio's view
  options use it too).
- [x] `eda` and `pcb` → `crates/cadrs_app_eda`, one crate (each uses the other, and
  `board_in_studio` and `board_fit` use both; they went too, with `mcp_board`). The state the
  rest reads (`Eda2d`, `EdaUi`, `EdaPointer`, the boards an assembly holds) moved down to
  `eda_area`; what it calls is `eda_area::EdaCalls`, what the 3D view reads
  `eda_area::EdaShown`; the scenario steps are `areas::Steps`.
- [x] The social side (accounts, organizations, shops, quotes, credits, the wallet, chat;
  behind the `social` feature flag) → `crates/cadrs_app_social`, one crate, chosen after the
  eda piece as the next most separate area (seven modules of the shared part used it). What
  the shared part opens in it is `social_area::SocialCalls`; the account menu
  (`identity`) stays below and asks it for its entries; the start page's Marketplace panel
  stays below, and the area fills its Shops pane. Its two-app tests went with it.
- [x] Measure again, and decide on `assembly` and `collab`, and on cutting the shared part
  itself into layers (`NOTES.md`, "Piece 5"): neither goes, and no layers (96 % of what is
  left is one cycle of modules: nothing to cut a layer along until that is broken). Instead the
  last areas that stand apart went: the Simulation panel, the Render Studio and the Variable
  Studio (`cadrs_app_simulation`, `cadrs_app_render`, `cadrs_app_variable_studio`; 7.6k lines,
  used in code by 3 or 4 of the shared part's modules each). With that the plan is done.

The layout: `cadrs_app` stays what it is, the app's shared part; an area is a crate above it,
`cadrs_app_<area>`, beside the area's Bevy-free crate where there is one (`cadrs_cam`,
`cadrs_app_cam`); the `cadrs` binary adds the areas' plugins (`crates/cadrs/src/areas.rs`).

Not planned:

- A new core crate below `cadrs_app` with `cadrs_app` left as a thin top, as the issue drew it.
  It gives the same build graph, but moves 280k lines to a new path, which every open pull
  request would then conflict with.
- cadmpeg's share of a cold build: the issue leaves it out, and so does this.
