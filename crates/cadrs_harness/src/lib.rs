//! cadrs_harness: scripted scenarios, synthetic input and screenshots.
//!
//! Headless mode follows Bevy's `headless_renderer` example: no primary window, winit disabled,
//! `ScheduleRunnerPlugin` driving frames, and the main camera rendering into an offscreen
//! [`Image`]. The UI renders into the same image because the main camera is the default UI camera.
//! Screenshots use `Screenshot` on that image.
//!
//! Input without a window: the harness writes `PointerInput` messages for the mouse pointer
//! (see [`runner::HARNESS_POINTER`] for why not a custom one), located on the render surface, so hovering and clicking go
//! through normal picking (UI buttons receive `PointerPress`/`PointerClick`). Keys are sent as
//! `KeyboardInput` messages, which also update `ButtonInput<KeyCode>`. Keyboard focus dispatch in
//! `bevy_input_focus` needs a primary window entity, so headless mode spawns a *virtual* one: a
//! `Window` + `PrimaryWindow` entity that never gets an OS window (winit is disabled).
//!
//! Determinism: virtual time advances exactly 1/60 s per frame, the surface size is fixed,
//! pipelines compile synchronously, the caret never blinks, and animations are finished before
//! every screenshot.

pub mod cursor;
pub mod idle;
pub mod keys;
pub mod record;
pub mod runner;
pub mod scenario;

use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::app::{PluginGroupBuilder, ScheduleRunnerPlugin};
use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::time::TimeUpdateStrategy;
use bevy::window::{ExitCondition, PrimaryWindow, WindowResolution};
use bevy::winit::WinitPlugin;
use cadrs_ui::RenderSurface;
use cadrs_ui::input::CaretBlinkOverride;

pub use runner::{Affine, Affine3, FlatToScreen, SpaceToScreen, WorldToScreen};
pub use scenario::{Scenario, Step, Target};

/// Command-line options.
#[derive(Debug, Clone)]
pub struct HarnessOptions {
    pub headless: bool,
    pub scenario: Option<String>,
    pub size: UVec2,
    /// Whether `--window-size` gave [`Self::size`] (over a scenario's own `window_size`).
    pub size_given: bool,
    /// Where screenshots go; defaults to `target/scenarios/<name>/` in the workspace.
    pub out_dir: Option<PathBuf>,
    /// Where documents are stored (`--data-dir`). Scenarios default to a fresh
    /// `<out dir>/data`, so they never touch the user's documents.
    pub data_dir: Option<PathBuf>,
    /// `--no-cursor`: never draw the software cursor into screenshots.
    pub no_cursor: bool,
    /// A file to open at start: a native document or a model (`--open <path>`, or the path
    /// alone, as an editor takes one).
    pub open: Option<PathBuf>,
    /// `--no-gpu` (headless only): no renderer at all. Nothing is drawn and screenshots fail,
    /// but UI layout, picking, input and the document run as usual, on any machine (CI).
    pub no_gpu: bool,
}

impl Default for HarnessOptions {
    fn default() -> Self {
        Self {
            headless: false,
            scenario: None,
            size: UVec2::new(1600, 1000),
            size_given: false,
            out_dir: None,
            data_dir: None,
            no_cursor: false,
            open: None,
            no_gpu: false,
        }
    }
}

pub const USAGE: &str = "usage: cadrs [--headless] [--scenario <name>] [--window-size WxH] \
                         [--out <dir>] [--data-dir <dir>] [--no-cursor] [--no-gpu] \
                         [[--open] <file>]";

impl HarnessOptions {
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut o = Self::default();
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            match a.as_str() {
                "--headless" => o.headless = true,
                "--scenario" => o.scenario = Some(args.next().ok_or("--scenario needs a name")?),
                "--window-size" => {
                    let v = args.next().ok_or("--window-size needs WxH")?;
                    let (w, h) = v
                        .split_once(['x', 'X'])
                        .ok_or_else(|| format!("bad --window-size {v:?}, expected WxH"))?;
                    let w: u32 = w.parse().map_err(|_| format!("bad width in {v:?}"))?;
                    let h: u32 = h.parse().map_err(|_| format!("bad height in {v:?}"))?;
                    o.size = UVec2::new(w.max(64), h.max(64));
                    o.size_given = true;
                }
                "--out" => o.out_dir = Some(args.next().ok_or("--out needs a directory")?.into()),
                "--data-dir" => {
                    o.data_dir = Some(args.next().ok_or("--data-dir needs a directory")?.into())
                }
                "--no-cursor" => o.no_cursor = true,
                "--no-gpu" => o.no_gpu = true,
                "--open" => o.open = Some(args.next().ok_or("--open needs a file")?.into()),
                "-h" | "--help" => return Err(USAGE.into()),
                path if !path.starts_with('-') && o.open.is_none() => o.open = Some(path.into()),
                other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
            }
        }
        if o.no_gpu && !o.headless {
            return Err("--no-gpu needs --headless".into());
        }
        if o.headless && o.scenario.is_none() {
            return Err("--headless needs --scenario <name>".into());
        }
        Ok(o)
    }

    /// Loads `scenarios/<name>.ron` (the name may also be a path to a `.ron` file). The run
    /// takes the scenario's `window_size`, unless `--window-size` gave one.
    pub fn load_scenario(&mut self) -> Result<Option<Scenario>, String> {
        let Some(name) = &self.scenario else {
            return Ok(None);
        };
        let path = if name.ends_with(".ron") {
            PathBuf::from(name)
        } else {
            scenario::scenarios_dir().join(format!("{name}.ron"))
        };
        let scenario = Scenario::load(&path)?;
        if let Some((w, h)) = scenario.window_size
            && !self.size_given
        {
            self.size = UVec2::new(w.max(64), h.max(64));
        }
        Ok(Some(scenario))
    }

    fn scenario_name(&self) -> String {
        let name = self.scenario.clone().unwrap_or_default();
        PathBuf::from(&name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or(name)
    }

    pub fn resolved_out_dir(&self) -> PathBuf {
        self.out_dir.clone().unwrap_or_else(|| {
            scenario::scenarios_dir()
                .join("../target/scenarios")
                .join(self.scenario_name())
        })
    }
}

impl HarnessOptions {
    /// The document directory for this run: `--data-dir`, else `CADRS_DATA_DIR`, else (for a
    /// scenario) `<out dir>/data`. `None` means the platform default.
    pub fn resolved_data_dir(&self) -> Option<PathBuf> {
        self.resolved_data_dir_for(None)
    }

    /// [`Self::resolved_data_dir`] for a scenario. A scenario with `data_from` also uses its
    /// own `<out dir>/data`, which [`prepare_data_from`] fills with the other one's documents.
    pub fn resolved_data_dir_for(&self, _scenario: Option<&Scenario>) -> Option<PathBuf> {
        self.data_dir
            .clone()
            .or_else(|| std::env::var_os("CADRS_DATA_DIR").map(PathBuf::from))
            .or_else(|| {
                self.scenario
                    .is_some()
                    .then(|| self.resolved_out_dir().join("data"))
            })
    }
}

impl HarnessOptions {
    /// For a scenario with `data_from` and no explicit data dir: the other scenario's data dir
    /// that [`prepare_data_from`] snapshots into this scenario's own one.
    pub fn data_from_dir(&self, scenario: Option<&Scenario>) -> Option<PathBuf> {
        if self.data_dir.is_some() || std::env::var_os("CADRS_DATA_DIR").is_some() {
            return None;
        }
        let from = scenario?.data_from.as_ref()?;
        Some(self.resolved_out_dir().parent()?.join(from))
    }
}

/// Name of the file the runner writes into a scenario's output directory when it finished
/// successfully (removed with the directory when the scenario starts again).
pub const COMPLETE_MARKER: &str = ".complete";

/// Run before a finished scenario's [`COMPLETE_MARKER`] is written: the app's saves still being
/// written in the background, waited for (a relaunch scenario copies the documents as soon as
/// the marker is there, [`prepare_data_from`]).
#[derive(Resource)]
pub struct BeforeComplete(pub fn());

/// Copies the documents of the scenario whose output directory is `from` into `to`, once that
/// scenario has finished (its [`COMPLETE_MARKER`] is there). A relaunch scenario thus always
/// starts from the same saved state, even when it is started while the other one is still
/// running (runs in parallel), and it never writes into the other scenario's documents (it
/// would autosave them when it opens one).
pub fn prepare_data_from(from: &Path, to: &Path) -> Result<(), String> {
    let marker = from.join(COMPLETE_MARKER);
    let start = web_time::Instant::now();
    loop {
        if cadrs_fs::is_file(&marker) {
            let _ = cadrs_fs::remove_dir_all(to);
            // (A run of the other scenario starting meanwhile clears its directory: wait for
            // it to finish again.)
            match copy_dir(&from.join("data"), to) {
                Ok(()) if cadrs_fs::is_file(&marker) => return Ok(()),
                Ok(()) => {}
                Err(e) if start.elapsed() > Duration::from_secs(180) => {
                    return Err(format!("cannot copy {}: {e}", from.display()));
                }
                Err(_) => {}
            }
        }
        if start.elapsed() > Duration::from_secs(180) {
            return Err(format!(
                "{} has not finished (no {}): run that scenario first",
                from.display(),
                COMPLETE_MARKER
            ));
        }
        if !cadrs_fs::is_dir(from) && start.elapsed() > Duration::from_secs(5) {
            return Err(format!(
                "{} does not exist: run that scenario first",
                from.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    cadrs_fs::create_dir_all(to)?;
    for e in cadrs_fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?;
        } else if e.path().extension().is_none_or(|x| x != "tmp") {
            cadrs_fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

/// Bevy's default plugins, configured for windowed or headless runs.
pub fn default_plugins(opts: &HarnessOptions) -> PluginGroupBuilder {
    // Bevy gives its pools a thread per core. The app runs hundreds of small systems a frame, and
    // on many cores handing them out costs more than they do (lock contention, wake-ups): with 10
    // threads in all a 32-core machine ran house_test (1,677 features) at 127 fps, 105 with 32.
    // The kernel works in a process of its own, so the app's threads have no heavy work to spread.
    let plugins = DefaultPlugins.build().set(bevy::app::TaskPoolPlugin {
        task_pool_options: bevy::app::TaskPoolOptions {
            max_total_threads: if opts.no_gpu { 4 } else { 10 },
            ..default()
        },
    });
    if opts.headless {
        plugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                synchronous_pipeline_compilation: true,
                // No backends: Bevy makes no render app, so nothing needs a GPU.
                render_creation: if opts.no_gpu {
                    bevy::render::settings::WgpuSettings {
                        backends: None,
                        ..default()
                    }
                    .into()
                } else {
                    default()
                },
                ..default()
            })
            .disable::<WinitPlugin>()
    } else {
        let mut resolution = WindowResolution::new(opts.size.x, opts.size.y);
        if opts.scenario.is_some() {
            // Scenario replays use exact logical = physical pixels.
            resolution = resolution.with_scale_factor_override(1.0);
        }
        // Latency: what is dragged in a sketch trails the OS cursor (drawn by the compositor
        // at once) by however many frames sit between reading the mouse and showing the
        // result. Bevy's pipelined rendering (the render world drawing frame N while the main
        // world simulates N + 1) adds one, and a surface queue of two (wgpu's default) another:
        // about 50 ms at 60 Hz, 10 to 20 px at a brisk drag. So: no pipelining and one queued
        // frame. `CADRS_PIPELINED=1` and `CADRS_FRAME_LATENCY=<n>` put them back, to compare.
        let latency = std::env::var("CADRS_FRAME_LATENCY")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .and_then(std::num::NonZeroU32::new)
            .unwrap_or(std::num::NonZeroU32::MIN);
        // (A page has one thread and no pipelined rendering to turn off.)
        #[cfg(not(target_arch = "wasm32"))]
        let plugins = if std::env::var_os("CADRS_PIPELINED").is_some_and(|v| v != "0") {
            plugins
        } else {
            plugins.disable::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>()
        };
        plugins.set(WindowPlugin {
            primary_window: Some(Window {
                desired_maximum_frame_latency: Some(latency),
                title: "cadrs".into(),
                // The Wayland app id / X11 class: desktops match it to cadrs.desktop for the icon.
                name: Some("cadrs".into()),
                resolution,
                ..default()
            }),
            // The app closes its window itself, once the open document's thumbnail is saved
            // (`cadrs_app::thumbnail`).
            close_when_requested: false,
            ..default()
        })
    }
}

/// Sets up the render surface, and the scenario runner if a scenario was given.
pub struct HarnessPlugin {
    pub opts: HarnessOptions,
    pub scenario: Option<Scenario>,
}

impl Plugin for HarnessPlugin {
    fn build(&self, app: &mut App) {
        let size = self.opts.size;
        if self.opts.headless {
            app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::ZERO));
            let mut image = Image::new_fill(
                Extent3d {
                    width: size.x,
                    height: size.y,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                &[255, 255, 255, 255],
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            image.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC
                | TextureUsages::COPY_DST
                | TextureUsages::RENDER_ATTACHMENT;
            let handle = app.world_mut().resource_mut::<Assets<Image>>().add(image);
            if self.opts.no_gpu {
                app.insert_resource(runner::NoGpu);
            }
            app.insert_resource(RenderSurface {
                target: RenderTarget::Image(handle.into()),
                size,
                headless: true,
            });
            // A virtual primary window: keyboard focus dispatch needs one, but without winit it
            // never becomes an OS window.
            app.world_mut().spawn((
                Name::new("virtual-window"),
                Window {
                    resolution: WindowResolution::new(size.x, size.y)
                        .with_scale_factor_override(1.0),
                    ..default()
                },
                PrimaryWindow,
            ));
        } else {
            app.insert_resource(RenderSurface { size, ..default() })
                .add_plugins(idle::IdlePlugin);
        }

        // The scenario driver runs while there is a scenario: this one, or a live one an MCP
        // client starts (`runner::start_live`).
        // (Before the gesture layer: a scenario's finger is acted on in the frame it is given.)
        app.add_systems(
            First,
            runner::drive.before(cadrs_ui::gesture::GestureSystems),
        );
        if let Some(scenario) = &self.scenario {
            app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
                1.0 / 60.0,
            )))
            // Keep the caret steadily visible in screenshots.
            .insert_resource(CaretBlinkOverride(Duration::from_secs(1_000_000)));
            let mut scenario = scenario.clone();
            scenario.cursor &= !self.opts.no_cursor;
            runner::add_runner(
                app,
                scenario,
                self.opts.scenario_name(),
                self.opts.resolved_out_dir(),
            );
        }
    }
}
