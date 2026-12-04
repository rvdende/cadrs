# cadrs

Onshape-style CAD in Rust + Bevy (main, 0.21-dev). Notes in `docs/` (tracked): the work list
(`work-list.md`), user journeys, release plans. Kernel design: `crates/cadrs_kernel/README.md`.

## Commands
- Build in release everywhere so nothing builds twice: `cargo build -r`,
  `cargo clippy --workspace --all-targets`. Local release builds are incremental and without LTO
  (`.cargo/config.toml`), for quick rebuilds; tagged releases set
  `CARGO_PROFILE_RELEASE_LTO=thin` (fat LTO's link of the app outgrew the runners' memory) and
  `tools/kernel_perf.py` sets it to `fat` for the fastest code (in `target/bench`).
- Format before committing: `cargo fmt --all`; CI's "Format" job checks it.
- Tests:
  - `cargo test -r`: the fast tests of the crates without Bevy (about a minute).
  - `cargo test -r -- --ignored`: the slow core tests (each over 5 s).
  - `cargo test -r --workspace -F cadrs/app-tests`: also the UI crates and the app's own tests.
  - `cargo test -r -p cadrs -F app-tests --test scenarios -- --ignored`: every scenario run
    headless with no GPU (`--no-gpu`), checked by its steps (`ExpectValue("volume Part 1", …)`,
    `ExpectText`) and the test's own checks, as CI's "Scenarios" job runs them. A few also
    compare screenshots with local goldens (GPU; `CADRS_BLESS=1` records new baselines,
    `CADRS_SKIP_IMAGES=1` skips them, `CADRS_IMAGES=1` compares every scenario's). Check what a
    scenario does with `Expect…` steps rather than a screenshot. Steps name what they act on
    (`ui("name")`, `ui_at(..)`, `world(..)`, `xyz(..)`, `flat(..)`), never pixel positions
    (a test checks; `tools/name_targets.py` converts a recorded run's).
- `CADRS_MCP_PORT=<port>` runs the app's MCP server on that port for one run (the repo's
  `.mcp.json` client uses 7680; a person's preference may say another).
- Headless scenario: `cargo run -r -- --headless --scenario <name>` → `target/scenarios/<name>/`
  (`--no-gpu`: nothing drawn, no screenshots, runs anywhere).
- Public documents seed peer: `cadrs --public-seed [--data-dir <dir>]` (no window; prints its
  cadrs ID, which goes in `cadrs_net::public::DEFAULT_SEEDS` or Preferences › Seed peers).
  Peers also check in at `peers.cadrs.net` (`tools/peers`, a Cloudflare Worker; see its README),
  `CADRS_RENDEZVOUS=<url>|0` to use a local `wrangler dev` or none.
- The app runs the kernel in a process of its own (`cadrs_core::rebuild::process`, so a
  kernel crash costs a rebuild, not the app); `CADRS_KERNEL=thread` keeps it in-process for
  debugging. Kernel work besides rebuilds is a named `rebuild::task::Task`, not a closure.
- Windowed run from a shell with no display: prefix `WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/1000`.
- Windows exe: `cargo build -r --target x86_64-pc-windows-gnu` (MinGW is installed).
- Browser build: `tools/web/build.sh` → `target/web/` (WebAssembly, built twice: drawn with
  WebGPU, and with WebGL2 for browsers without it, `CADRS_WEB_ONLY=webgpu|webgl2` for one; serve
  the folder over HTTP). Needs wasm-bindgen-cli at Cargo.lock's version. Releases attach it as
  `cadrs-v<version>-web.tar.gz`; main's is at https://cadrs.net/app/ (see "Project
  site" below). A page has one
  thread and no `std::fs` or `std` clock, so code it runs (everything but `cadrs_mcp`, the
  updater and the kernel's debug dumps) reads files through `cadrs_fs` (also `cadrs_fs::exists`,
  `is_file`, `is_dir`, not `Path`'s), tells the time with `web_time`, and starts threads with
  `cadrs_core::background::spawn` (inline in a page); kernel jobs run inline there. CI's
  "Check (browser)" job compiles it.
- Release: bump `version` in the root `Cargo.toml`, write `tools/release/notes/v<version>.md`,
  then push the tag `v<version>`; `.github/workflows/release.yml` builds the Linux and Windows
  archives and the macOS disk images (Apple silicon and Intel, one each, ad-hoc signed; only on GitHub's macOS runner),
  publishes the GitHub release and redeploys the site. `tools/release/build.sh` builds the Linux
  and Windows archives locally. Actions › Release › Run workflow with "Only build" builds them all
  as the run's artifacts without releasing.
- Autorouter GPU shader: after changing `crates/cadrs_router_kernels`, rebuild its SPIR-V with
  `cargo gpu build --shader-crate crates/cadrs_router_kernels --output-dir crates/cadrs_router/shaders`
  (rust-gpu; commit the `.spv`). Without one the router runs on the CPU. Same for the kernel's
  GPU spike (`crates/cadrs_gpu_kernels` → `crates/cadrs_gpu/shaders`). Install cargo-gpu with
  `cargo +nightly-2026-07-03 install cargo-gpu --version 0.11.0 --locked`.
- Kernel debugging: `CADRS_PROFILE=1`, `CADRS_BOOL_DEBUG=1` and `CADRS_DUMP_DIR=<dir>` (inputs of
  failing shells/fillets, replayed by `crates/cadrs_kernel/tests/native_debug.rs`); see the
  kernel README. The kernel is pure Rust (`cadrs_kernel::native`); there is no OCCT any more.
- Input latency: windowed runs drop Bevy's pipelined rendering and queue one frame (so a
  sketch drag keeps up with the cursor); `CADRS_PIPELINED=1`, `CADRS_FRAME_LATENCY=2` restore
  Bevy's defaults to compare (`cadrs_harness::default_plugins`).
- Crash reports: a person's runs log to `<data dir>/logs/` and keep crash reports in `crashes/`;
  the next start offers to report one (`cadrs_app::crash`). `CADRS_CRASH=panic|abort` crashes
  a run to try them.
- App debugging: `CADRS_SLOW_FRAMES=<ms>` logs every frame slower than that with its slowest
  systems (`cadrs_app::debug_tools`; add further env-switched aids there). `CADRS_NO_VSYNC=1`
  shows a frame's real cost; `CADRS_UI_CHANGES=1` names the UI nodes that change every frame
  (each one costs a full UI layout), and with Bevy's `track_location` feature the code that
  changed them. System times (the
  frame-stats panel, Preferences › Interface › Frame stats; `get_frame_stats`) are off unless asked for, as they cost about a fifth of a frame:
  start with `CADRS_FRAME_PROFILE=1`, or the *Time systems* preference. `CADRS_TRACE=<file.json>`
  (with `CADRS_TRACE_AT=<s>`) writes a quarter second of every system's span, by thread, as a
  Chrome trace; `CADRS_SINGLE_THREADED=Update,…` runs schedules on the main thread for `perf`.
  `CADRS_TOOL_DEMO_AT=<0…1>` holds the tooltips' tool examples (`cadrs_app::tool_demo`) still at
  that point of their motion, to look at one or take its picture.
- Cold builds take 4+ minutes. Never run two cargo builds at once.
- Project site: https://cadrs.net is `site/` (see its README): a page about cadrs in the app's
  twelve languages (`python3 site/build.py target/site`), with the browser build at `/app/` and
  the documentation at `/docs/`. `.github/workflows/pages.yml` builds and deploys it for every
  push to main (also by hand), without waiting for CI; a build that has started is never
  cancelled, and a commit that doesn't build leaves the site as it was. `site/screenshots.sh` retakes its screenshots.

## Layout
- Crates in `crates/*`; shared versions in root `[workspace.dependencies]`.
- A patched dependency is a branch of our fork of it (`[patch.crates-io]` in the root
  `Cargo.toml`), with a `CADRS.md` on the branch saying what changed and why; never a copy in
  this repository, which cargo and CI's cache rebuild on every run with all that depends on it.
  gpu-allocator (https://github.com/rvdende/gpu-allocator, branch `cadrs`) stages wgpu's
  uploads in system memory. After a change to such a branch, `cargo update -p <crate>` moves
  `Cargo.lock` to it.
- Bevy comes from our fork, https://github.com/rvdende/bevy, branch `cadrs-main` (Bevy's main
  branch, versioned `0.20.0-dev` until 0.21 is released, plus the fixes we need before Bevy
  merges them; the root `Cargo.toml` asks for exactly `=0.20.0-dev`, or crates.io's 0.20.1 would
  win, and its `[patch.crates-io]` names every Bevy crate, so one copy of each is built). A fix
  goes on that branch and, off Bevy's main, on a branch of its own for a pull request upstream.
  To follow Bevy, rebase `cadrs-main` onto upstream main; `cargo update -w` then moves
  `Cargo.lock` to the branch's head. bevy_iroh comes from its `bevy-main` branch, which asks
  for the same Bevy.
- `cadrs_core` and `cadrs_sketch` don't depend on bevy.
- `cadrs_app` is the app's shared part. An area that can stand apart from it is a crate above
  it, `cadrs_app_<area>`, so an edit there rebuilds that crate and the link, not `cadrs_app`
  (issue #412; `issues/412/PLAN.md` says which are done): `cadrs_app_cam` is the CAM Studio tab
  (`cadrs_cam` is CAM's maths, without Bevy), `cadrs_app_drawing` the Drawing tab,
  `cadrs_app_eda` the PCB Studio and the boards' views, `cadrs_app_social` the social side,
  `cadrs_app_simulation` the Simulation panel, `cadrs_app_render` the Render Studio,
  `cadrs_app_variable_studio` the Variable Studio.
  `cadrs_app` can't use an area's code: the area's plugin registers what the shared part calls
  in it (`cadrs_app::areas`: its kind of tab's toolbar and panel, scenario steps and
  `ExpectValue` queries, MCP calls; an area's own hooks, like `cadrs_app::drawing_area`,
  `eda_area` and `social_area`), and `crates/cadrs/src/areas.rs` adds the plugin. A test that scans the app's source scans
  `crates/cadrs_app_*/src` too.
- Feature flags (Preferences › Feature flags, `cadrs_core::preferences::FeatureFlags`,
  `cadrs_app::feature_flags`): experimental work ships off for everyone unless they opt in.
  `CADRS_FEATURE_FLAGS=social` turns one on for a run without saving it; a scenario says
  `feature_flags: ["social"]`, a test inserts `RunFeatureFlags`.
- The social side (accounts, shops, quotes; behind the `social` feature flag) is Bevy- and
  kernel-free so the phone page can use it: `cadrs_social` (keys, devices, pairing, the signed log organizations live in,
  sealing, mailboxes, contact cards, public chat), `cadrs_org` (organization documents: shop,
  stock, quotes, orders; letters between clients and shops), `cadrs_social_net` (the
  `cadrs/social/1` connection on plain iroh). `cadrs_net::social` speaks the same protocol for
  the app (`cadrs_app_social`, an area above `cadrs_app`: `social`, `organization`,
  `org_sync`); `cadrs_mobile` is the phone page
  (`tools/web/mobile.html`, built as `phone.html` and `404.html` by `tools/web/build.sh`,
  `CADRS_WEB_ONLY=phone`). Two-app tests over local iroh: `cargo test -r -p cadrs_app_social
  --test social_flow`.
- Credits (test money until there is real payment): `cadrs_credits`. A bank is a trait
  (`cadrs_credits::Bank`); today's is `trusting::Trusting`, which is no bank: each device keeps
  its own wallets (an organization's in its document, `Op::Credits`), tells whoever it pays with
  a signed note (`Post::Credited`), and notes are believed. A real ledger (Solana) replaces it
  behind the trait (`crates/cadrs_credits/README.md`). App side: `cadrs_app_social`'s `credits`,
  `wallet_ui`. Two-app test: `cargo test -r -p cadrs_app_social --test credits_flow`.
- `CADRS_NET=scenario` runs a scenario as a peer (no relays), for what only shows with a
  network that is there and peers that don't answer; scenarios otherwise have no network.
- Library parts are data, never code: `libraries/<Library>/<name>.symbol.ron|.footprint.ron`,
  read at runtime. `cargo run -r -p cadrs_libgen -- libraries` rewrites the built-in ones from
  their generators. The library browser's JLCPCB parts tab (`cadrs_easyeda`) downloads parts
  into the user's library folder (`~/.local/share/cadrs/libraries`).
- Reusable UI goes in `cadrs_ui`, not `cadrs_app`. Reference for components, API style and
  interaction: gpui-component (`~/.cargo/registry/src/*/gpui-component-0.6.6/src/`) and GPUI
  (`gpui-pre-0.3.6`). Don't add GPUI as a dependency.

## Conventions
- Every document or sketch change goes through the command/undo layer. Give UI elements a `Name`.
- Icons: `cadrs_icons` (vendored from icon-rs, which cadrs no longer uses). Add missing ones as
  drawing functions in `crates/cadrs_icons_gen` and run `cargo run -r -p cadrs_icons_gen`
  (`crates/cadrs_icons/HOWTO.md`); commit the generated SVGs and `src/generated.rs`. Every new
  tool or feature gets its own icon: don't reuse another tool's. Inter font.
  Never copy Onshape's logo, name or icons.
- Comments: follow the `terse-comments` skill (`.claude/skills/terse-comments/SKILL.md`, from
  https://github.com/fixed-width/skills, Apache-2.0) whenever you write or change one: one fact
  the reader cannot get from the code, in one sentence.
- Units are mm.
- End commit messages with `Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>`.
