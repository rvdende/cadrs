//! The MCP server in the app (Model Context Protocol, [`cadrs_mcp`]): with the Preferences'
//! **Enable MCP server** on (or the top bar's AI assistants button, `crate::mcp_button`), AI
//! assistants on this machine drive the running app at `http://127.0.0.1:<port>/mcp`.
//!
//! - [`sync_server`] starts and stops the server as the preference changes (and at startup).
//! - [`run_calls`] takes the waiting tool calls each frame and runs them on the world, every
//!   edit through the command layer, so the assistant's steps show in the feature list and undo
//!   like the user's own. Each call answers with JSON the assistant reads.
//! - A screenshot waits until the app has settled (no [`cadrs_ui::PendingWork`]: a document
//!   loading, a rebuild, a view animation) for two frames, at most 10 s, then [`capture`]
//!   answers when the capture is ready: a PNG of the whole window, scaled to fit.

use bevy::prelude::*;
use cadrs_core::commands::{AddElement, AddExtrude, AddSketch, NewElementKind};
use cadrs_core::document::ElementKind;
use cadrs_core::{
    BooleanOp, Document, DocumentMeta, ElementId, ExtrudeFeature, FeatureId, FeatureKind,
};
use cadrs_mcp::tools::{self, Operation, Plane, SketchEntity};
use cadrs_mcp::{Call, Server};
use cadrs_sketch::constraint::rectangle_constraints;
use cadrs_sketch::{PlaneRef, Sketch, SketchOp, Vec2 as SVec2};
use cadrs_ui::Theme;
use serde_json::{Value, json};

use crate::preferences_ui::LocalPreferences;
use crate::{ActiveDocument, AppClock, DocumentStore, UserProfile};

pub struct McpPlugin;

impl Plugin for McpPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<McpServer>()
            .init_resource::<WaitingShots>()
            .init_resource::<WaitingBuilds>()
            .add_systems(Update, (sync_server, run_calls).chain())
            .add_systems(Last, take_screenshots);
    }
}

/// The server while it runs, and the port it was asked for.
#[derive(Resource, Default)]
pub struct McpServer {
    server: Option<Server>,
    /// The (enabled, port) the server was last set up for.
    applied: Option<cadrs_core::preferences::McpPreferences>,
    /// Why it could not start, when it was last asked to.
    error: Option<String>,
}

impl McpServer {
    /// The endpoint while serving.
    pub fn url(&self) -> Option<String> {
        self.server.as_ref().map(Server::url)
    }

    /// Why the server could not start, when it was last asked to.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// How the app runs a scenario for run_scenario: set by the binary, which has the scenario
/// runner (`cadrs_harness`). It gets the scenario's RON and an answer to call with the
/// screenshots it took, or why it failed.
#[derive(Resource, Clone, Copy)]
pub struct McpScenarioHook(pub fn(&mut World, &str, ScenarioDone) -> Result<(), String>);

/// How a scenario run answers.
pub type ScenarioDone = Box<dyn FnOnce(Result<Vec<std::path::PathBuf>, String>) + Send>;

/// Screenshots waiting for the app to settle.
#[derive(Resource, Default)]
struct WaitingShots(Vec<WaitingShot>);

struct WaitingShot {
    req: cadrs_mcp::Request,
    max: u32,
    /// Frames waited, and settled frames in a row.
    frames: u32,
    idle: u32,
}

/// Frames to wait for the app to settle before capturing anyway (about 10 s).
const SETTLE_LIMIT: u32 = 600;

/// Starts or stops the server when the preference changes.
fn sync_server(world: &mut World) {
    let mut mcp = world.resource::<LocalPreferences>().0.mcp;
    // `CADRS_MCP_PORT=<port>`: this run on that port, whatever the preference (a second
    // window beside one that has it, or an agent's client on another), not saved.
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(port) = std::env::var("CADRS_MCP_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
    {
        mcp.port = port;
    }
    if world.resource::<McpServer>().applied == Some(mcp) {
        return;
    }
    let mut state = world.resource_mut::<McpServer>();
    state.applied = Some(mcp);
    state.server = None;
    state.error = None;
    if !mcp.enabled {
        return;
    }
    // Who may call it (Preferences › AI assistants › Access): this computer only, unless the
    // user chose otherwise.
    let access = match mcp.access {
        cadrs_core::preferences::McpAccess::Local => cadrs_mcp::Access::Local,
        cadrs_core::preferences::McpAccess::Allowed => {
            cadrs_mcp::Access::Allowed(mcp.allowed.iter().collect())
        }
        cadrs_core::preferences::McpAccess::Open => cadrs_mcp::Access::Open,
    };
    let addr = access.listen_on(mcp.port);
    let message = match Server::start(addr, access) {
        Ok(server) => {
            let url = server.url();
            info!("MCP server on {url}");
            state.server = Some(server);
            cadrs_ui::Notification::info(cadrs_ui::i18n::tr_with(
                "model-mcp-server-on",
                &[("url", &url)],
            ))
        }
        Err(e) => {
            warn!("cannot start the MCP server on {addr}: {e}");
            state.error = Some(e.to_string());
            cadrs_ui::Notification::error(cadrs_ui::i18n::tr_with(
                "model-mcp-cannot-start",
                &[("port", &mcp.port.to_string()), ("error", &e.to_string())],
            ))
        }
    };
    let theme = world.resource::<Theme>().clone();
    let mut commands = world.commands();
    cadrs_ui::show_notification(&mut commands, &theme, message.name("mcp-toast"));
    world.flush();
}

/// Runs the tool calls waiting for the app.
/// What a call does once its Part Studio is rebuilt: on the main thread, so it may change the
/// document.
type Finish =
    Box<dyn FnOnce(&mut World, &cadrs_core::rebuild::Build) -> Result<Value, String> + Send + Sync>;

thread_local! {
    /// The rebuild the call being run waits for ([`after_build`]), taken by [`run_calls`].
    static DEFERRED: std::cell::RefCell<Option<(Vec<cadrs_core::Feature>, Finish)>> =
        const { std::cell::RefCell::new(None) };
}

/// Calls waiting for their rebuild on the rebuild thread, answered as each finishes. Waiting for
/// it on the main thread instead froze the app ("not responding") while a big Part Studio
/// rebuilt.
#[derive(Resource, Default)]
struct WaitingBuilds(Vec<(cadrs_mcp::Request, cadrs_core::rebuild::Pending, Finish)>);

/// Answers the call with what `finish` makes of the rebuild of `features`. In the app the
/// rebuild runs on the rebuild thread and the call is answered when it is done; elsewhere (the
/// tests) it is waited for here.
fn after_build(
    world: &World,
    features: Vec<cadrs_core::Feature>,
    finish: impl FnOnce(&cadrs_core::rebuild::Build) -> Result<Value, String> + Send + Sync + 'static,
) -> Result<Value, String> {
    if !world.contains_resource::<WaitingBuilds>() {
        return finish(&cadrs_core::rebuild::build(&features));
    }
    let finish: Finish = Box::new(move |_, b| finish(b));
    DEFERRED.with(|d| *d.borrow_mut() = Some((features, finish)));
    Ok(Value::Null)
}

/// [`after_build`] for a call that changes the document with what the rebuild made.
fn after_build_mut(
    world: &mut World,
    features: Vec<cadrs_core::Feature>,
    finish: impl FnOnce(&mut World, &cadrs_core::rebuild::Build) -> Result<Value, String>
    + Send
    + Sync
    + 'static,
) -> Result<Value, String> {
    if !world.contains_resource::<WaitingBuilds>() {
        let b = cadrs_core::rebuild::build(&features);
        return finish(world, &b);
    }
    DEFERRED.with(|d| *d.borrow_mut() = Some((features, Box::new(finish))));
    Ok(Value::Null)
}

/// Answers the calls whose rebuild finished.
fn answer_built(world: &mut World) {
    let waiting = std::mem::take(&mut world.resource_mut::<WaitingBuilds>().0);
    let mut still = Vec::new();
    for (req, mut pending, finish) in waiting {
        match pending.poll() {
            Some(build) => req.reply(finish(world, &build)),
            None => still.push((req, pending, finish)),
        }
    }
    world.resource_mut::<WaitingBuilds>().0.extend(still);
}

fn run_calls(world: &mut World) {
    answer_built(world);
    let Some(server) = world.resource::<McpServer>().server.as_ref() else {
        return;
    };
    let requests: Vec<_> = std::iter::from_fn(|| server.try_next()).collect();
    for req in requests {
        if let Call::RunScenario(p) = &req.call {
            let ron = p.scenario.clone();
            let Some(hook) = world.get_resource::<McpScenarioHook>().copied() else {
                req.reply(Err("this build of cadrs can't run scenarios".into()));
                continue;
            };
            // The request is answered when the scenario ends (or now, if it can't start).
            let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(req)));
            let answer = slot.clone();
            let done: ScenarioDone = Box::new(move |result| {
                let Some(req) = answer.lock().ok().and_then(|mut r| r.take()) else {
                    return;
                };
                match result {
                    Ok(shots) => {
                        let paths: Vec<String> =
                            shots.iter().map(|p| p.display().to_string()).collect();
                        let caption = json!({ "screenshots": paths }).to_string();
                        match shots.last().and_then(|p| cadrs_fs::read(p).ok()) {
                            Some(png) => req.reply_image(png, caption),
                            None => req.reply(Ok(json!({ "screenshots": paths }))),
                        }
                    }
                    Err(e) => req.reply(Err(e)),
                }
            });
            if let Err(e) = hook.0(world, &ron, done)
                && let Some(req) = slot.lock().ok().and_then(|mut r| r.take())
            {
                req.reply(Err(e));
            }
            continue;
        }
        if let Call::Screenshot(p) = &req.call {
            let max = p.max_size.unwrap_or(1600).clamp(64, 8192);
            if let Some(c) = &p.camera {
                if let Err(e) = aim_camera(world, c) {
                    req.reply(Err(e));
                    continue;
                }
            } else if let Some(v) = &p.view
                && let Err(e) = turn_view(world, v)
            {
                req.reply(Err(e));
                continue;
            }
            world.resource_mut::<WaitingShots>().0.push(WaitingShot {
                req,
                max,
                frames: 0,
                idle: 0,
            });
            continue;
        }
        let started = std::time::Instant::now();
        let result = run(world, &req.call);
        let took = started.elapsed();
        if took > std::time::Duration::from_millis(100) {
            warn!(
                "MCP call {:?} held the main thread {:.0} ms",
                std::mem::discriminant(&req.call),
                took.as_secs_f64() * 1e3
            );
        }
        if let Err(e) = &result {
            info!("MCP call {:?} failed: {e}", req.call);
        }
        match (result, DEFERRED.with(|d| d.borrow_mut().take())) {
            (Ok(_), Some((features, finish))) => {
                if features.iter().any(cadrs_core::Feature::is_part_feature) {
                    let pending = cadrs_core::rebuild::request(features);
                    world
                        .resource_mut::<WaitingBuilds>()
                        .0
                        .push((req, pending, finish));
                } else {
                    let b = cadrs_core::rebuild::Build::default();
                    req.reply(finish(world, &b));
                }
            }
            (result, _) => req.reply(result),
        }
    }
}

pub(crate) fn run(world: &mut World, call: &Call) -> Result<Value, String> {
    match call {
        Call::CreateDocument(p) => create_document(world, &p.name),
        Call::OpenDocument(p) => open_document(world, &p.name),
        Call::GetDocument => describe(world),
        Call::GetFrameStats(p) => {
            let mut stats = world
                .resource::<crate::frame_stats::FrameStats>()
                .describe();
            if let (Some(o), Some(prof)) = (
                stats.as_object_mut(),
                world.get_resource::<crate::frame_profile::FrameProfile>(),
            ) {
                let cpu = *world.resource::<crate::frame_profile::CpuProfiling>();
                o.insert("profile".into(), prof.describe(p.top.unwrap_or(25), cpu));
            }
            Ok(stats)
        }
        Call::Rebuild(p) => rebuild(world, p),
        Call::GetVariables(p) => crate::mcp_vars::get_variables(world, p),
        Call::SetVariable(p) => crate::mcp_vars::set_variable(world, p),
        Call::DeleteVariable(p) => crate::mcp_vars::delete_variable(world, p),
        Call::AddVariableStudio(p) => crate::mcp_vars::add_variable_studio(world, p),
        Call::SetThreadsCosmetic(p) => crate::mcp_vars::set_threads_cosmetic(world, p),
        Call::ListFeatureTypes(p) => list_feature_types(p),
        Call::AddPartStudio(p) => add_part_studio(world, p),
        Call::AddAssembly(p) => add_assembly(world, p),
        Call::AddSketch(p) => add_sketch(world, p),
        Call::Extrude(p) => extrude(world, p),
        Call::Screenshot(_) | Call::RunScenario(_) => Err("handled by run_calls".into()),
        Call::AddFeature(p) => add_feature(world, p),
        Call::EditFeature(p) => edit_feature(world, p),
        Call::EditSketch(p) => {
            edit_sketch(world, p).and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string()))
        }
        Call::GetFeature(p) => get_feature(world, p),
        Call::DeleteFeature(p) => delete_feature(world, p),
        Call::RenameFeature(p) => rename_feature(world, p),
        Call::SetPart(p) => set_part(world, p),
        Call::SetFeatureVisible(p) => set_feature_visible(world, p),
        Call::SetRollback(p) => set_rollback(world, p),
        Call::ShowFeature(p) => {
            let d = doc(world)?;
            let element = part_studio(d, p.part_studio.as_deref())?;
            let id = feature_named(d, element, &p.name)?.id;
            crate::document::reveal_feature(world, id);
            Ok(json!({ "feature": p.name }))
        }
        Call::GetUiLayout(p) => get_ui_layout(world, p),
        Call::SetPreferences(p) => set_preferences(world, p),
        Call::ListFaces(p) => list_faces(world, p.part_studio.as_deref()),
        Call::ListEdges(p) => list_edges(world, p.part_studio.as_deref()),
        Call::ListVertices(p) => list_vertices(world, p.part_studio.as_deref()),
        Call::GetSelection => get_selection(world),
        Call::Undo => {
            let mut d = doc_mut(world)?;
            let what = d.undo().ok_or("nothing to undo")?;
            Ok(json!({ "undone": what }))
        }
        Call::CreateVersion(p) => create_version(world, p),
        Call::ListVersions => list_versions(world),
        Call::RestoreVersion(p) => restore_version(world, p),
        Call::ImportStep(p) => import_step(world, &p.path),
        Call::ImportSolidWorks(p) => import_solidworks(world, &p.path),
        Call::ExportStep(p) => export_step(world, p),
        Call::ExportFile(p) => export_file(world, p),
        // The Drawing tab's calls are its area's (`crate::areas`).
        Call::CreateDrawing(_)
        | Call::AddAnnotation(_)
        | Call::AddView(_)
        | Call::EditView(_)
        | Call::AddSectionView(_)
        | Call::AddNote(_)
        | Call::ShowSection(_) => area_call(world, call),
        Call::RenameTab(p) => rename_tab(world, p),
        Call::DeleteTab(p) => delete_tab(world, &p.name),
        Call::OpenTab(p) => {
            let mut d = doc_mut(world)?;
            let id = d
                .doc
                .elements
                .iter()
                .find(|e| e.name == p.name)
                .map(|e| e.id)
                .ok_or_else(|| format!("no tab named {:?}", p.name))?;
            d.set_active(id);
            describe(world)
        }
        Call::GetAssembly(p) => {
            describe_assembly(doc(world)?, assembly(doc(world)?, p.assembly.as_deref())?)
        }
        Call::InsertInstance(p) => insert_instance(world, p),
        Call::GetNodeGraph(p) => get_node_graph(world, p),
        Call::ConnectParameter(p) => connect_parameter(world, p),
        Call::ImportFile(p) => import_file(world, p),
        Call::AddMate(p) => add_mate(world, p),
        Call::SetMateValues(p) => set_mate_values(world, p),
        Call::MoveInstance(p) => crate::mcp_assembly::move_instance(world, p),
        Call::DragPart(p) => crate::mcp_assembly::drag_part(world, p),
        Call::DeleteInstances(p) => crate::mcp_assembly::delete_instances(world, p),
        Call::SetInstances(p) => crate::mcp_assembly::set_instances(world, p),
        Call::DeleteMates(p) => crate::mcp_assembly::delete_mates(world, p),
        Call::SetMate(p) => crate::mcp_assembly::set_mate(world, p),
        Call::GetMachine(p) => crate::mcp_machine::get_machine(world, p),
        Call::SetMachine(p) => crate::mcp_machine::set_machine(world, p),
        Call::JogMachine(p) => crate::mcp_machine::jog_machine(world, p),
        // The CAM Studio's calls are its area's (`crate::areas`).
        Call::GetCam(_) | Call::SetCamMachine(_) => area_call(world, call),
        // The boards' calls are the PCB Studio area's (`cadrs_app_eda`).
        Call::GetBoard(_)
        | Call::GetBoardFit(_)
        | Call::DeriveBoard(_)
        | Call::CreateBoardFromSketch(_)
        | Call::MoveFootprint(_)
        | Call::AddFootprint(_)
        | Call::RemoveFootprint(_)
        | Call::LinkOutline(_) => area_call(world, call),
        Call::GetConfiguration(p) => crate::mcp_config::get_configuration(world, p),
        Call::SetConfiguration(p) => crate::mcp_config::set_configuration(world, p),
        Call::SetActiveConfiguration(p) => crate::mcp_config::set_active_configuration(world, p),
        Call::SetInstanceConfiguration(p) => {
            crate::mcp_config::set_instance_configuration(world, p)
        }
    }
}

/// A call an area of the app answers (`crate::areas`, a crate above this one).
fn area_call(world: &mut World, call: &Call) -> Result<Value, String> {
    let areas = world.resource::<crate::areas::Areas>().mcp();
    areas
        .into_iter()
        .find_map(|run| run(world, call))
        .unwrap_or_else(|| {
            Err("this build of cadrs doesn't have that tool's part of the app".into())
        })
}

/// Renames a tab.
fn rename_tab(world: &mut World, p: &tools::RenameTab) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let id = d
        .doc
        .elements
        .iter()
        .find(|e| e.name == p.name)
        .map(|e| e.id)
        .ok_or_else(|| format!("no tab named {:?}", p.name))?;
    d.execute(&cadrs_core::commands::RenameElement {
        id,
        name: p.to.clone(),
    })
    .map_err(|e| e.to_string())?;
    describe(world)
}

/// Deletes a tab, unless an assembly has instances of it.
fn delete_tab(world: &mut World, name: &str) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let id = d
        .doc
        .elements
        .iter()
        .find(|e| e.name == name)
        .map(|e| e.id)
        .ok_or_else(|| format!("no tab named {name:?}"))?;
    let users: Vec<&str> = d
        .doc
        .elements
        .iter()
        .filter(|e| {
            e.assembly_model()
                .is_some_and(|a| a.instances.iter().any(|i| i.source.element() == id))
        })
        .map(|e| e.name.as_str())
        .collect();
    if !users.is_empty() {
        return Err(format!(
            "{name:?} has instances in {}: delete them first",
            users.join(", ")
        ));
    }
    d.execute(&cadrs_core::commands::DeleteElement { id })
        .map_err(|e| e.to_string())?;
    describe(world)
}

/// The Assembly tab a call names, or the active tab.
pub(crate) fn assembly(d: &ActiveDocument, name: Option<&str>) -> Result<ElementId, String> {
    let e = match name {
        Some(n) => d
            .doc
            .elements
            .iter()
            .find(|e| e.name == n)
            .ok_or_else(|| format!("no tab named {n:?}"))?,
        None => d.active_element().ok_or("no tab is active")?,
    };
    if !matches!(e.kind, ElementKind::Assembly) {
        return Err(format!(
            "{:?} is a {}, not an Assembly",
            e.name,
            kind_label(&e.kind)
        ));
    }
    Ok(e.id)
}

/// An assembly's instances and mate features.
pub(crate) fn describe_assembly(d: &ActiveDocument, element: ElementId) -> Result<Value, String> {
    use cadrs_core::assembly::InstanceSource;
    let e = d.doc.element(element).ok_or("the Assembly is gone")?;
    let asm = e.assembly_model().ok_or("not an Assembly")?;
    let tab = |id: ElementId| {
        d.doc
            .element(id)
            .map(|e| e.name.clone())
            .unwrap_or_default()
    };
    let instances: Vec<Value> = asm
        .instances
        .iter()
        .map(|i| {
            // Only a part instance's name needs its Part Studio rebuilt (the part's name).
            let build = matches!(i.source, InstanceSource::Part { .. })
                .then(|| d.doc.element(i.source.element()).map(|s| cadrs_core::rebuild::build(&s.part_features())))
                .flatten();
            let mut v = json!({
                "name": i.name(&cadrs_core::assembly::source_part_name(&d.doc, &i.source, build.as_deref())),
                "id": i.id.to_string(),
                "source": tab(i.source.element()),
                "translation_mm": i.pose.translation.map(round),
            });
            // An instance in a configuration: its source is its Part Studio's configured
            // copy; the tab named is the Part Studio (its configuration below).
            if let Some((studio, _)) =
                cadrs_core::configuration::copy_of(&d.doc, i.source.element())
                && let Some(s) = d.doc.element(studio)
            {
                v["source"] = json!(s.name);
            }
            match i.source {
                InstanceSource::Part { .. } => v["kind"] = json!("part"),
                InstanceSource::Studio { board: None, .. } => {
                    v["kind"] = json!("Part Studio (rigid)");
                    v["parts"] = json!(i.parts.len());
                }
                InstanceSource::Studio { board: Some(_), .. } => v["kind"] = json!("board"),
                InstanceSource::Assembly { .. } => v["kind"] = json!("subassembly"),
            }
            if i.pose.rotation != cadrs_core::assembly::Pose::IDENTITY.rotation {
                v["rotation"] = json!(i.pose.rotation.map(|r| r.map(|x| (x * 1e6).round() / 1e6)));
            }
            if let Some(c) = &i.configuration {
                v["configuration"] = crate::mcp_config::instance_label(d, c);
            }
            for (k, on) in [("fixed", i.fixed), ("hidden", i.hidden), ("suppressed", i.suppressed)] {
                if on {
                    v[k] = json!(true);
                }
            }
            v
        })
        .collect();
    // Each mate's current position (connectors on faces need their parts; fixed frames don't).
    let flat = cadrs_core::assembly::structure::solver_model(&d.doc, asm);
    let solids = mate_solids(&d.doc, element, &flat);
    let own: Vec<_> = asm.mates.iter().map(|m| m.id).collect();
    let values = cadrs_core::assembly::positions::mate_values(&flat, &solids, &own);
    // #193: the mates that don't hold where the parts are, with how far each misses.
    let misses = cadrs_core::assembly::unsatisfied_mates(&flat, &solids);
    // #378: each mate's connectors, by the top-level instance an occurrence belongs to.
    let occ = cadrs_core::assembly::structure::occurrences(&d.doc, asm);
    let connector = |c: &cadrs_core::assembly::connector::MateConnector| {
        use cadrs_core::assembly::connector::ConnectorAnchor;
        let top = occ
            .iter()
            .find(|o| o.id == c.instance)
            .map_or(c.instance, |o| o.top);
        let name = if c.is_origin() {
            json!("Origin")
        } else {
            instances
                .iter()
                .find(|i| i["id"] == json!(top.to_string()))
                .map_or(Value::Null, |i| i["name"].clone())
        };
        let mut v = json!({ "instance": name });
        // A frame is the connector; one picked on geometry follows its part.
        if matches!(c.anchor, ConnectorAnchor::Frame) {
            v["origin"] = json!(c.frame.origin.map(round));
            v["z"] = json!(c.frame.z.map(|x| (x * 1e6).round() / 1e6));
            v["x"] = json!(c.frame.x.map(|x| (x * 1e6).round() / 1e6));
        } else {
            v["on"] = json!("geometry");
        }
        v
    };
    let mates: Vec<Value> = asm
        .mates
        .iter()
        .map(|m| {
            let mut v = json!({ "name": m.name, "type": m.type_label() });
            if m.suppressed {
                v["suppressed"] = json!(true);
            }
            if let Some(mate) = m.mate() {
                v["a"] = connector(&mate.connectors[0]);
                v["b"] = connector(&mate.connectors[1]);
                for dof in mate.mate_type.limit_dofs() {
                    if let Some((lo, hi)) = mate.limit(*dof) {
                        let (key, k) = match dof {
                            cadrs_core::assembly::mate::Dof::Angle => {
                                ("angle_deg", 180.0 / std::f64::consts::PI)
                            }
                            cadrs_core::assembly::mate::Dof::X => ("x_mm", 1.0),
                            cadrs_core::assembly::mate::Dof::Y => ("y_mm", 1.0),
                            cadrs_core::assembly::mate::Dof::Z => ("z_mm", 1.0),
                        };
                        v["limits"][key] = json!([round(lo * k), round(hi * k)]);
                    }
                }
            }
            for x in values.iter().filter(|x| x.mate == m.id) {
                let (key, value) = match x.dof {
                    cadrs_core::assembly::mate::Dof::Angle => ("angle_deg", x.value.to_degrees()),
                    cadrs_core::assembly::mate::Dof::X => ("x_mm", x.value),
                    cadrs_core::assembly::mate::Dof::Y => ("y_mm", x.value),
                    cadrs_core::assembly::mate::Dof::Z => ("z_mm", x.value),
                };
                v[key] = json!(round(value));
            }
            if let Some((_, miss)) = misses.iter().find(|(id, _)| *id == m.id) {
                v["misses_mm"] = json!((*miss * 1e6).round() / 1e6);
            }
            v
        })
        .collect();
    Ok(json!({ "assembly": e.name, "instances": instances, "mates": mates }))
}

/// Inserts a whole Part Studio (one rigid instance), one of its parts, or another Assembly into
/// an assembly, as the Insert dialog does; or one on each point of a sketch, as one undo step.
fn insert_instance(world: &mut World, p: &tools::InsertInstance) -> Result<Value, String> {
    use cadrs_core::assembly::{Instance, InstanceId, InstanceSource};
    let element = assembly(doc(world)?, p.assembly.as_deref())?;
    let places = places(world, p)?;
    let many = p.on_sketch_points.is_some();
    let (tab, is_assembly) = {
        let d = doc(world)?;
        let e = d
            .doc
            .elements
            .iter()
            .find(|e| e.name == p.part_studio)
            .ok_or_else(|| format!("no tab named {:?}", p.part_studio))?;
        match e.kind {
            ElementKind::PartStudio { .. } => (e.id, false),
            ElementKind::Assembly => (e.id, true),
            _ => {
                return Err(format!(
                    "{:?} is a {}, not a Part Studio or an Assembly",
                    e.name,
                    kind_label(&e.kind)
                ));
            }
        }
    };
    if is_assembly {
        if p.part.is_some() || p.configuration.is_some() {
            return Err(format!(
                "{:?} is an Assembly: it is inserted whole, without a part or configuration",
                p.part_studio
            ));
        }
        let source = InstanceSource::Assembly { element: tab };
        let instances = places
            .iter()
            .map(|&pose| {
                let mut i = Instance::new(InstanceId::new(), source, pose);
                i.fixed = p.fixed;
                i
            })
            .collect();
        insert_all(world, element, instances, many)?;
        return inserted(world, element, places.len(), many);
    }
    // (A configured Part Studio's parts are the same in every configuration: its configuration
    // is given below, its copy made by the insert.)
    let (studio, features, props) = {
        let d = doc(world)?;
        let el = d.doc.element(tab).ok_or("the Part Studio is gone")?;
        (tab, el.active_features(), el.part_props().to_vec())
    };
    let p = p.clone();
    after_build_mut(world, features, move |world, b| {
        let parts = &b.parts;
        if parts.is_empty() {
            return Err(format!("{:?} has no parts", p.part_studio));
        }
        let source = match &p.part {
            None => None,
            Some(name) => {
                // #378: by the name the Parts list shows (a renamed part's), or its first name.
                let part = parts
                    .iter()
                    .find(|q| cadrs_core::parts::display_name(q, &props) == name.as_str())
                    .or_else(|| parts.iter().find(|q| q.name == *name))
                    .ok_or_else(|| {
                        let names: Vec<&str> = parts
                            .iter()
                            .map(|q| cadrs_core::parts::display_name(q, &props))
                            .collect();
                        format!(
                            "no part named {name:?} in {:?}; its parts are {}",
                            p.part_studio,
                            names.join(", ")
                        )
                    })?;
                Some(InstanceSource::Part {
                    element: studio,
                    part: part.id,
                })
            }
        };
        let configuration = match &p.configuration {
            Some(map) => Some(crate::mcp_config::instance_configuration(
                world, studio, map,
            )?),
            None => None,
        };
        let instances = places
            .iter()
            .map(|&pose| {
                let id = InstanceId::new();
                let mut i = match source {
                    None => {
                        Instance::studio(id, studio, parts.iter().map(|q| q.id).collect(), pose)
                    }
                    Some(s) => Instance::new(id, s, pose),
                };
                i.fixed = p.fixed;
                i.configuration = configuration.clone();
                i
            })
            .collect();
        insert_all(world, element, instances, many)?;
        inserted(world, element, places.len(), many)
    })
}

/// Where an insert's instances go: at `translation`, or on each point of a sketch that no
/// curve uses (its origin on the point, turned to the sketch plane).
fn places(
    world: &World,
    p: &tools::InsertInstance,
) -> Result<Vec<cadrs_core::assembly::Pose>, String> {
    use cadrs_core::assembly::Pose;
    let Some(at) = &p.on_sketch_points else {
        return Ok(vec![
            p.translation
                .map(Pose::translation)
                .unwrap_or(Pose::IDENTITY),
        ]);
    };
    if p.translation.is_some() {
        return Err("give translation or on_sketch_points, not both".into());
    }
    let d = doc(world)?;
    let studio = part_studio(d, Some(&at.part_studio))?;
    let el = d.doc.element(studio).ok_or("the Part Studio is gone")?;
    let sketch = el
        .features()
        .iter()
        .find(|f| f.name == at.sketch)
        .and_then(|f| f.sketch())
        .ok_or_else(|| format!("no sketch named {:?} in {:?}", at.sketch, at.part_studio))?;
    let frame = sketch
        .plane
        .ok_or_else(|| format!("{:?} has no plane", at.sketch))?
        .frame();
    let g = &sketch.geometry;
    let used: std::collections::HashSet<_> = g
        .curves
        .iter()
        .flat_map(|(k, c)| g.kind_points(k, &c.kind))
        .collect();
    let (u, v, n) = (frame.u, frame.v, frame.normal());
    let rotation = [[u[0], v[0], n[0]], [u[1], v[1], n[1]], [u[2], v[2], n[2]]];
    let poses: Vec<Pose> = g
        .points
        .iter()
        .filter(|(id, _)| !used.contains(id) && !g.hollow_point(*id))
        .map(|(_, pt)| Pose {
            rotation,
            translation: frame.to_world(pt.pos),
        })
        .collect();
    if poses.is_empty() {
        return Err(format!(
            "{:?} has no points of its own (points that no curve uses)",
            at.sketch
        ));
    }
    Ok(poses)
}

/// Inserts the instances as one undo step.
fn insert_all(
    world: &mut World,
    element: ElementId,
    instances: Vec<cadrs_core::assembly::Instance>,
    grid: bool,
) -> Result<(), String> {
    use cadrs_core::assembly::commands::InsertInstance;
    let mut inserts: Vec<InsertInstance> = instances
        .into_iter()
        .map(|instance| InsertInstance { element, instance })
        .collect();
    let result = if inserts.len() == 1 && !grid {
        doc_mut(world)?.execute(&inserts.pop().expect("one"))
    } else {
        doc_mut(world)?.execute(&cadrs_core::command::Batch {
            label: "Insert instances".into(),
            scope: cadrs_core::Scope::Element(element),
            commands: inserts
                .into_iter()
                .map(|c| Box::new(c) as Box<dyn cadrs_core::Command>)
                .collect(),
        })
    };
    result.map_err(|e| e.to_string())
}

/// The answer to an insert: the assembly, or for a grid how many went in.
fn inserted(world: &World, element: ElementId, n: usize, grid: bool) -> Result<Value, String> {
    let d = doc(world)?;
    if !grid {
        return describe_assembly(d, element);
    }
    let e = d.doc.element(element).ok_or("the assembly is gone")?;
    let total = e.assembly_model().map_or(0, |a| a.instances.len());
    Ok(json!({ "assembly": e.name, "inserted": n, "instances": total }))
}

/// The source solids the mates of `flat` need for their connectors: none when every connector
/// is a fixed frame (no Part Studio is rebuilt), else every occurrence's.
pub(crate) fn mate_solids(
    doc: &cadrs_core::Document,
    element: ElementId,
    flat: &cadrs_core::assembly::Assembly,
) -> std::collections::HashMap<
    cadrs_core::assembly::InstanceId,
    std::sync::Arc<cadrs_core::solid::Solid>,
> {
    use cadrs_core::assembly::connector::ConnectorAnchor;
    let frames_only = flat.mates.iter().all(|f| {
        f.mate().is_none_or(|m| {
            m.all_connectors()
                .all(|c| matches!(c.anchor, ConnectorAnchor::Frame))
        })
    });
    if frames_only {
        return Default::default();
    }
    cadrs_core::assembly::document_occurrence_solids(doc, element)
}

/// An instance of an assembly by its name ("link_1 <1>") or id.
pub(crate) fn instance_named(
    d: &ActiveDocument,
    asm: &cadrs_core::assembly::Assembly,
    name: &str,
) -> Result<cadrs_core::assembly::InstanceId, String> {
    use cadrs_core::assembly::InstanceSource;
    let mut names = Vec::new();
    for i in &asm.instances {
        if i.id.to_string() == name {
            return Ok(i.id);
        }
        let build = matches!(i.source, InstanceSource::Part { .. })
            .then(|| {
                d.doc
                    .element(i.source.element())
                    .map(|s| cadrs_core::rebuild::build(&s.part_features()))
            })
            .flatten();
        let n = i.name(&cadrs_core::assembly::source_part_name(
            &d.doc,
            &i.source,
            build.as_deref(),
        ));
        if n == name {
            return Ok(i.id);
        }
        names.push(n);
    }
    Err(format!(
        "no instance named {name:?}; the instances are {}",
        names.join(", ")
    ))
}

/// A tool's [`tools::MateFrame`] as a connector: the top-level instance it names, and the
/// connector at that frame. The solver sees a Part Studio instance as one occurrence per part
/// (moving as one), so the connector is on its first part's, as a pick on the part would be.
pub(crate) fn frame_connector(
    d: &ActiveDocument,
    asm: &cadrs_core::assembly::Assembly,
    occ: &[cadrs_core::assembly::structure::Occurrence],
    f: &tools::MateFrame,
) -> Result<
    (
        cadrs_core::assembly::InstanceId,
        cadrs_core::assembly::connector::MateConnector,
    ),
    String,
> {
    use cadrs_core::assembly::connector::{ConnectorFrame, MateConnector};
    let top = instance_named(d, asm, &f.instance)?;
    let on = occ
        .iter()
        .find(|o| o.top == top)
        .map(|o| o.id)
        .ok_or_else(|| format!("{:?} has no parts", f.instance))?;
    let z = f.z.unwrap_or([0.0, 0.0, 1.0]);
    let x =
        f.x.unwrap_or_else(|| cadrs_core::assembly::connector::x_for(z));
    Ok((
        top,
        MateConnector::at(on, ConnectorFrame::new(f.origin, z, x)),
    ))
}

/// Imports a file into the open document as a new Part Studio tab (an Import feature).
fn import_file(world: &mut World, p: &tools::ImportFile) -> Result<Value, String> {
    use cadrs_core::import::{AddImport, ImportFormat, ImportUnit};
    let path = std::path::Path::new(&p.path);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the path has no file name")?
        .to_string();
    // A cadrs document package: a copy of it joins the library and opens.
    if file_name.to_ascii_lowercase().ends_with(".cadrs") {
        let store = world.resource::<DocumentStore>().0.clone();
        let now = world.resource::<AppClock>().now();
        let user = world.resource::<UserProfile>().id.clone();
        let file = cadrs_core::native::import(path, &store, &user, now)?;
        crate::move_document::open_document(world, file.document.id);
        return describe(world);
    }
    if ImportFormat::of_file_name(&file_name).is_none() {
        return Err(format!("{file_name}: not a file Import reads"));
    }
    let units = match p.units.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None => None,
        Some("mm") => Some(ImportUnit::Millimeter),
        Some("cm") => Some(ImportUnit::Centimeter),
        Some("m") => Some(ImportUnit::Meter),
        Some("in") => Some(ImportUnit::Inch),
        Some("ft") => Some(ImportUnit::Foot),
        Some(u) => return Err(format!("unknown unit {u:?}: mm, cm, m, in or ft")),
    };
    let bytes = cadrs_fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = p.name.clone().unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Import")
            .to_string()
    });
    let mut d = doc_mut(world)?;
    let id = ElementId::new();
    let after = d.active;
    d.execute(&AddElement {
        id,
        kind: NewElementKind::PartStudio,
        name: Some(name),
        after,
    })
    .map_err(|e| e.to_string())?;
    if let Err(e) = d.execute(&AddImport {
        element: id,
        feature: cadrs_core::ids::FeatureId::new(),
        file_name,
        bytes: std::sync::Arc::new(bytes),
        y_axis_up: p.y_axis_up,
        units,
    }) {
        d.undo();
        return Err(e.to_string());
    }
    d.set_active(id);
    describe(world)
}

fn mate_type(name: &str) -> Result<cadrs_core::assembly::mate::MateType, String> {
    use cadrs_core::assembly::mate::MateType;
    MateType::ALL
        .into_iter()
        .filter(|t| t.uses_connectors() && *t != MateType::Width && *t != MateType::PinSlot)
        .find(|t| t.label().eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            format!(
                "unknown mate type {name:?}: Fastened, Revolute, Slider, Cylindrical, Planar, Ball or Parallel"
            )
        })
}

/// Adds a mate between fixed frames of two instances, placing the second connector's instance
/// (else the first's, when the second is fixed) so it holds, then solving the assembly.
fn add_mate(world: &mut World, p: &tools::AddMate) -> Result<Value, String> {
    use cadrs_core::assembly::InstanceId;
    use cadrs_core::assembly::commands::AddMateFeature;
    use cadrs_core::assembly::mate::{Mate, MateFeature, MateId, MateKind, MateLimits};
    use cadrs_core::assembly::solver::SolveOptions;
    let d = doc(world)?;
    let element = assembly(d, p.assembly.as_deref())?;
    let asm = d
        .doc
        .element(element)
        .and_then(|e| e.assembly_model())
        .ok_or("not an Assembly")?
        .clone();
    let ty = mate_type(&p.mate_type)?;
    let occ = cadrs_core::assembly::structure::occurrences(&d.doc, &asm);
    let ((a_top, a), (b_top, b)) = (
        frame_connector(d, &asm, &occ, &p.a)?,
        frame_connector(d, &asm, &occ, &p.b)?,
    );
    if a_top == b_top {
        return Err("a mate needs two instances".into());
    }
    let mut mate = Mate::new(ty, a, b);
    if let Some([lo, hi]) = p.limits {
        let dof = *ty
            .limit_dofs()
            .first()
            .ok_or_else(|| format!("a {} mate has no limits", ty.label()))?;
        let k = if dof.is_angle() {
            std::f64::consts::PI / 180.0
        } else {
            1.0
        };
        let mut l = MateLimits::default();
        l.set(dof, Some((lo.min(hi) * k, lo.max(hi) * k)));
        mate.limits = Some(l);
    }
    let name = p.name.clone().unwrap_or_else(|| {
        let n = asm
            .mates
            .iter()
            .filter(|m| m.type_label() == ty.label())
            .count();
        format!("{} {}", ty.label(), n + 1)
    });
    if asm.mates.iter().any(|m| m.name == name) {
        return Err(format!("there is already a mate named {name:?}"));
    }
    let feature = MateFeature::new(MateId::new(), name, MateKind::Mate(mate.clone()));
    // As a mate dialog's pick (#312): a mover already held by other mates is solved with them
    // from where the parts are, so it moves only within the freedom they leave; one with no
    // other mates is snapped onto the new mate with its free motion held where it is. The rest
    // of the assembly then settles with the new mate in.
    let fixed = |id| asm.instance(id).is_some_and(|i| i.fixed);
    let mover = if fixed(b_top) && !fixed(a_top) {
        a_top
    } else {
        b_top
    };
    let mut model = cadrs_core::assembly::structure::solver_model(&d.doc, &asm);
    model.mates.push(feature.clone());
    let moving: Vec<InstanceId> = occ
        .iter()
        .filter(|o| o.top == mover)
        .map(|o| o.id)
        .collect();
    let held = moving
        .first()
        .is_some_and(|m| cadrs_core::assembly::solver::mated_elsewhere(&model, *m, feature.id));
    let solids = mate_solids(&d.doc, element, &model);
    if held {
        // The pick: every mate solved from where the parts are.
        let sol = cadrs_core::assembly::solve(
            &model,
            &solids,
            &SolveOptions {
                movers: moving.clone(),
                ..Default::default()
            },
        );
        // The new mate can't hold with the others: it breaks (it is last in the list, the
        // weakest), the others stay held (#193).
        apply_poses(&mut model, &sol.poses);
    } else {
        // The pick: only the mover is snapped (the snap places the first movable connector's
        // body, so the other side is held still while it runs).
        let mut pick = model.clone();
        for i in pick.instances.iter_mut() {
            if !moving.contains(&i.id) {
                i.fixed = true;
            }
        }
        let sol = cadrs_core::assembly::solve(
            &pick,
            &solids,
            &SolveOptions {
                movers: moving.clone(),
                snap: Some(feature.id),
                snap_only: true,
                hold_free: true,
                ..Default::default()
            },
        );
        apply_poses(&mut model, &sol.poses);
    }
    // ✓: the whole assembly settles with the new mate in, from the pick's placement.
    let sol = cadrs_core::assembly::solve(
        &model,
        &solids,
        &SolveOptions {
            movers: moving,
            ..Default::default()
        },
    );
    // The mates can't all hold (#193): the mate is added, those that break (the list's order is
    // their priority: the new one first) are left out, the rest hold, and the reply says
    // solved: false with broken naming them (misses_mm: how far off each is).
    let poses: Vec<_> = sol.poses.iter().map(|(id, p)| (*id, *p)).collect();
    doc_mut(world)?
        .execute(&AddMateFeature {
            element,
            feature,
            poses,
        })
        .map_err(|e| e.to_string())?;
    let mut out = describe_assembly(doc(world)?, element)?;
    out["solved"] = json!(sol.converged);
    if !sol.broken.is_empty() {
        let a = doc(world)?
            .doc
            .element(element)
            .and_then(|e| e.assembly_model());
        let names: Vec<String> = sol
            .broken
            .iter()
            .filter_map(|id| a.and_then(|a| a.mate(*id)).map(|f| f.name.clone()))
            .collect();
        out["broken"] = json!(names);
    }
    Ok(out)
}

/// Moves a solver model's instances to a solution's placements.
fn apply_poses(
    model: &mut cadrs_core::assembly::Assembly,
    poses: &[(cadrs_core::assembly::InstanceId, cadrs_core::assembly::Pose)],
) {
    for (id, pose) in poses {
        if let Some(i) = model.instance_mut(*id) {
            i.pose = *pose;
        }
    }
}

/// Drives mates to positions and moves the instances to the solution (one undo step).
fn set_mate_values(world: &mut World, p: &tools::SetMateValues) -> Result<Value, String> {
    use cadrs_core::assembly::commands::MoveInstances;
    use cadrs_core::assembly::mate::Dof;
    use cadrs_core::assembly::positions::{MateValue, NamedPosition, NamedPositionId, solve_to};
    let d = doc(world)?;
    let element = assembly(d, p.assembly.as_deref())?;
    let asm = d
        .doc
        .element(element)
        .and_then(|e| e.assembly_model())
        .ok_or("not an Assembly")?;
    let mut values = Vec::new();
    let mut clamped = Vec::new();
    for v in &p.values {
        let f = asm
            .mates
            .iter()
            .find(|m| m.name == v.mate)
            .ok_or_else(|| format!("no mate named {:?}", v.mate))?;
        let m = f
            .mate()
            .ok_or_else(|| format!("{:?} is not a mate", v.mate))?;
        let dofs = m.mate_type.dof();
        let dof = match v.dof.as_deref().map(str::to_ascii_lowercase).as_deref() {
            None => *dofs
                .first()
                .ok_or_else(|| format!("a {} mate doesn't move", m.mate_type.label()))?,
            Some("angle") => Dof::Angle,
            Some("x") => Dof::X,
            Some("y") => Dof::Y,
            Some("z") => Dof::Z,
            Some(o) => return Err(format!("unknown dof {o:?}: angle, x, y or z")),
        };
        if !dofs.contains(&dof) {
            return Err(format!("{:?} can't move along {}", v.mate, dof.label()));
        }
        let mut value = if dof.is_angle() {
            v.value.to_radians()
        } else {
            v.value
        };
        // Within its limits (the solver can't hold a mate past them).
        if let Some((lo, hi)) = m.limit(dof) {
            if value < lo || value > hi {
                clamped.push(json!(v.mate));
            }
            value = value.clamp(lo, hi);
        }
        values.push(MateValue {
            mate: f.id,
            dof,
            value,
        });
    }
    let flat = cadrs_core::assembly::structure::solver_model(&d.doc, asm);
    let solids = mate_solids(&d.doc, element, &flat);
    let named = values.clone();
    // The mates not named hold where they are.
    let own: Vec<_> = asm.mates.iter().map(|m| m.id).collect();
    for now in cadrs_core::assembly::positions::mate_values(&flat, &solids, &own) {
        if !values
            .iter()
            .any(|v| v.mate == now.mate && v.dof == now.dof)
        {
            values.push(now);
        }
    }
    let position = NamedPosition {
        id: NamedPositionId::new(),
        name: String::new(),
        values,
        poses: Vec::new(),
    };
    let mut sol = solve_to(&flat, &solids, &position);
    if !sol.converged {
        // Mates that share a motion (a Cylindrical and a Planar on the same link both read its
        // angle) can't hold one where it is while the other is driven: the named values alone,
        // from where the parts are, the other mates free.
        let named = NamedPosition {
            values: named,
            ..position
        };
        let only = solve_to(&flat, &solids, &named);
        if only.converged {
            sol = only;
        }
    }
    let poses: Vec<_> = sol.poses.iter().map(|(id, p)| (*id, *p)).collect();
    if !poses.is_empty() && sol.converged {
        doc_mut(world)?
            .execute(&MoveInstances {
                element,
                poses,
                label: "Set mate values".into(),
            })
            .map_err(|e| e.to_string())?;
    }
    let mut out = describe_assembly(doc(world)?, element)?;
    out["solved"] = json!(sol.converged);
    out["residual"] = json!(sol.residual);
    if !clamped.is_empty() {
        out["held_at_limit"] = json!(clamped);
    }
    Ok(out)
}

/// Turns the 3D view to a standard view and zooms to fit.
fn turn_view(world: &mut World, name: &str) -> Result<(), String> {
    use crate::camera::StandardView as V;
    let s = match name.to_ascii_lowercase().as_str() {
        "front" => V::Front,
        "back" => V::Back,
        "left" => V::Left,
        "right" => V::Right,
        "top" => V::Top,
        "bottom" => V::Bottom,
        "iso" | "isometric" => V::Isometric,
        _ => {
            return Err(format!(
                "unknown view {name:?}: front, back, left, right, top, bottom or iso"
            ));
        }
    };
    let mut view = world.resource_mut::<crate::viewport::ViewportView>();
    let to = view.target().oriented(s);
    view.animate_to(to);
    crate::viewport::zoom_to_fit(world);
    Ok(())
}

/// Points the view from `c.eye` at `c.target`, framed at the target.
fn aim_camera(world: &mut World, c: &tools::ShotCamera) -> Result<(), String> {
    let (eye, target) = (Vec3::from(c.eye), Vec3::from(c.target));
    let d = eye - target;
    let dist = d.length();
    if !dist.is_finite() || dist < 1.0 {
        return Err("the eye must be at least 1 mm from the target".into());
    }
    let back = d / dist;
    let width = world
        .resource::<crate::viewport::ViewportRect>()
        .0
        .size()
        .x
        .max(1.0);
    let mut view = world.resource_mut::<crate::viewport::ViewportView>();
    // In perspective the eye sits FOCAL_PX x scale in front of the focus; in orthographic the
    // viewport spans what a 50 degree lens would see at the target.
    let scale = if view.view.perspective {
        dist / crate::camera::FOCAL_PX
    } else {
        dist * 0.93 / width
    };
    let to = crate::camera::ViewState {
        azimuth: back.x.atan2(-back.y).to_degrees(),
        elevation: back.z.clamp(-1.0, 1.0).asin().to_degrees(),
        roll: 0.0,
        focus: target,
        scale,
        ..view.target()
    };
    view.animate_to(to);
    Ok(())
}

/// Takes the waiting screenshots once the app has settled (after every system that flags
/// pending work this frame).
fn take_screenshots(world: &mut World) {
    if world.resource::<WaitingShots>().0.is_empty() {
        return;
    }
    let busy = world
        .get_resource::<cadrs_ui::PendingWork>()
        .is_some_and(|w| w.0);
    let why = world
        .get_resource::<cadrs_ui::PendingWhy>()
        .map(|w| w.0.join(", "))
        .unwrap_or_default();
    let shots = std::mem::take(&mut world.resource_mut::<WaitingShots>().0);
    let mut keep = Vec::new();
    for mut shot in shots {
        shot.frames += 1;
        shot.idle = if busy { 0 } else { shot.idle + 1 };
        if shot.idle >= 2 {
            capture(world, shot.req, shot.max, None);
        } else if shot.frames >= SETTLE_LIMIT {
            capture(world, shot.req, shot.max, Some(why.clone()));
        } else {
            keep.push(shot);
        }
    }
    world.resource_mut::<WaitingShots>().0.extend(keep);
}

/// Captures the app's window (or, headless, the surface it renders to) and answers `req` with
/// it as a PNG whose longest side is at most `max` pixels. `busy`: what the app was still doing.
fn capture(world: &mut World, req: cadrs_mcp::Request, max: u32, busy: Option<String>) {
    use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
    let screenshot = if let Some(surface) = world.get_resource::<cadrs_ui::RenderSurface>() {
        Screenshot(surface.target.clone())
    } else if world
        .query_filtered::<(), With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .next()
        .is_some()
    {
        Screenshot::primary_window()
    } else {
        req.reply(Err("cadrs has no window to capture".into()));
        return;
    };
    // The observer may run more than once in principle; the request is answered once.
    let req = std::sync::Mutex::new(Some(req));
    world
        .spawn(screenshot)
        .observe(move |shot: On<ScreenshotCaptured>| {
            let Some(req) = req.lock().ok().and_then(|mut r| r.take()) else {
                return;
            };
            let img = match shot.image.clone().try_into_dynamic() {
                Ok(img) => img,
                Err(e) => {
                    req.reply(Err(format!("cannot read the screenshot: {e:?}")));
                    return;
                }
            };
            let (w, h) = (img.width(), img.height());
            let img = if w.max(h) > max {
                img.resize(max, max, image::imageops::FilterType::Triangle)
            } else {
                img
            };
            let mut caption = format!(
                "The cadrs window ({w} × {h} px, shown at {} × {}).",
                img.width(),
                img.height()
            );
            if let Some(why) = &busy {
                caption += &format!(" Taken while cadrs was still busy ({why}).");
            }
            let mut png = Vec::new();
            match img
                .to_rgb8()
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            {
                Ok(()) => req.reply_image(png, caption),
                Err(e) => req.reply(Err(format!("cannot encode the screenshot: {e}"))),
            }
        });
}

/// Creates a stored document (Part Studio 1 and Assembly 1) and opens it, as the documents
/// page's Create does; the open document is saved first.
fn create_document(world: &mut World, name: &str) -> Result<Value, String> {
    let name = match name.trim() {
        "" => "Untitled document",
        n => n,
    };
    let store = world.resource::<DocumentStore>().0.clone();
    let now = world.resource::<AppClock>().now();
    let user = world.resource::<UserProfile>().id.clone();
    let doc = Document::new(name);
    let meta = DocumentMeta::new(&user, now);
    let id = doc.id;
    store
        .create(&doc, &meta)
        .map_err(|e| format!("cannot create the document: {e}"))?;
    crate::move_document::open_document(world, id);
    let mut active = world
        .get_resource_mut::<ActiveDocument>()
        .ok_or("the document did not open")?;
    active.fresh = true;
    describe(world)
}

/// Opens a stored document by name or id.
fn open_document(world: &mut World, name: &str) -> Result<Value, String> {
    let (lib, _) = world.resource::<DocumentStore>().0.list();
    let name = name.trim();
    let id = lib
        .entries
        .iter()
        .filter(|e| e.meta.trashed.is_none())
        .find(|e| e.id.to_string() == name || e.name == name)
        .map(|e| e.id)
        .ok_or_else(|| format!("no document named {name:?}"))?;
    crate::move_document::open_document(world, id);
    describe(world)
}

pub fn doc(world: &World) -> Result<&ActiveDocument, String> {
    world
        .get_resource::<ActiveDocument>()
        .ok_or_else(|| "no document is open: call create_document or open_document first".into())
}

pub fn doc_mut(world: &mut World) -> Result<Mut<'_, ActiveDocument>, String> {
    world
        .get_resource_mut::<ActiveDocument>()
        .ok_or_else(|| "no document is open: call create_document or open_document first".into())
}

fn kind_label(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::PartStudio { .. } => "Part Studio",
        ElementKind::Assembly => "Assembly",
        ElementKind::Drawing(_) => "Drawing",
        ElementKind::PcbStudio(_) => "PCB Studio",
        ElementKind::Render(_) => "Render Studio",
        ElementKind::CamStudio(_) => "CAM Studio",
        ElementKind::VariableStudio(_) => "Variable Studio",
    }
}

/// The Part Studio a call names, or the active tab.
pub fn part_studio(d: &ActiveDocument, name: Option<&str>) -> Result<ElementId, String> {
    let e = match name {
        Some(n) => d
            .doc
            .elements
            .iter()
            .find(|e| e.name == n)
            .ok_or_else(|| format!("no tab named {n:?}"))?,
        None => d.active_element().ok_or("no tab is active")?,
    };
    if !matches!(e.kind, ElementKind::PartStudio { .. }) {
        return Err(format!(
            "{:?} is a {}, not a Part Studio",
            e.name,
            kind_label(&e.kind)
        ));
    }
    Ok(e.id)
}

/// The document, its tabs, and the active Part Studio's features and parts.
pub(crate) fn describe(world: &World) -> Result<Value, String> {
    describe_with(world, serde_json::Map::new())
}

/// [`describe`] with `extra` fields added to the answer (also when it waits for a rebuild).
pub(crate) fn describe_with(
    world: &World,
    extra: serde_json::Map<String, Value>,
) -> Result<Value, String> {
    let d = doc(world)?;
    let tabs: Vec<Value> = d
        .doc
        .elements
        .iter()
        .map(|e| json!({ "name": e.name, "kind": kind_label(&e.kind), "active": d.active == Some(e.id) }))
        .collect();
    let mut out = json!({ "document": d.doc.name, "tabs": tabs });
    if d.meta.is_some() {
        out["id"] = json!(d.doc.id.to_string());
    }
    if let Some(o) = out.as_object_mut() {
        o.extend(extra);
    }
    let Some(e) = d
        .active_element()
        .filter(|e| matches!(e.kind, ElementKind::PartStudio { .. }))
    else {
        return Ok(out);
    };
    let (name, features, props) = (
        e.name.clone(),
        e.features().to_vec(),
        e.part_props().to_vec(),
    );
    let config = e
        .configuration()
        .and_then(|_| crate::mcp_config::describe(world, e.id).ok());
    after_build(world, e.active_features(), move |b| {
        out["part_studio"] = studio_state(&name, &features, &props, b);
        if let Some(c) = config {
            out["part_studio"]["configuration"] = c;
        }
        Ok(out)
    })
}

/// The configuration (as get_configuration describes it) and the parts the active one builds
/// (suppressed features left out).
fn configuration_state(world: &mut World, element: ElementId) -> Result<Value, String> {
    let configuration = crate::mcp_config::describe(world, element)?;
    let d = doc(world)?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let mut out = json!({ "part_studio": e.name, "configuration": configuration });
    let (name, features, props) = (
        e.name.clone(),
        e.features().to_vec(),
        e.part_props().to_vec(),
    );
    after_build(world, e.active_features(), move |b| {
        let state = studio_state(&name, &features, &props, b);
        out["features"] = state["features"].clone();
        out["parts"] = state["parts"].clone();
        Ok(out)
    })
}

/// The studio's node graph ([`crate::node_view::node_graph_json`]); the Parts node's parts, and
/// the wires the rebuild knows of (a cut into the part it cuts), when it is the studio shown
/// (they are built for that one).
fn get_node_graph(world: &mut World, p: &tools::PartStudio) -> Result<Value, String> {
    let d = doc(world)?;
    let element = part_studio(d, p.part_studio.as_deref())?;
    let el = d.doc.element(element).ok_or("no such Part Studio")?.clone();
    let shown = d.active_element().is_some_and(|a| a.id == element);
    let (parts, uses) = match world.get_resource::<crate::parts::PartCache>() {
        Some(c) if shown => (c.parts.clone(), c.uses.clone()),
        _ => Default::default(),
    };
    let mut out = crate::node_view::node_graph_json(&el, &parts, &uses);
    out["part_studio"] = json!(el.name);
    Ok(out)
}

fn run_cmd(world: &mut World, cmd: &dyn cadrs_core::Command) -> Result<(), String> {
    doc_mut(world)?.execute(cmd).map_err(|e| e.to_string())
}

fn connect_parameter(world: &mut World, p: &tools::ConnectParameter) -> Result<Value, String> {
    use cadrs_core::configuration as cfg;
    let element = part_studio(doc(world)?, p.part_studio.as_deref())?;
    let feature = doc(world)?
        .doc
        .element(element)
        .and_then(|e| e.features().iter().find(|f| f.name == p.feature))
        .map(|f| f.id)
        .ok_or_else(|| format!("no feature named {:?}", p.feature))?;
    let expr = p.expr.as_ref().map(|e| {
        let e = e.trim();
        if cadrs_sketch::units::is_variable_name(e) {
            format!("#{e}")
        } else {
            e.to_string()
        }
    });
    // A sketch's dimension, by its name in the sketch (`D1`, `D2`, …).
    let dimension = doc(world)?
        .doc
        .element(element)
        .and_then(|e| e.feature(feature))
        .and_then(|f| {
            cfg::dimension_slots(f)
                .into_iter()
                .find(|d| d.label.eq_ignore_ascii_case(p.field.trim()))
        });
    if let Some(d) = dimension {
        match expr {
            Some(expr) => run_cmd(
                world,
                &cfg::ConnectDimension {
                    element,
                    feature,
                    dimension: d.id,
                    expr,
                },
            )?,
            None => run_cmd(
                world,
                &cfg::DisconnectDimension {
                    element,
                    feature,
                    dimension: d.id,
                },
            )?,
        }
    } else if p.field.eq_ignore_ascii_case("bypass") {
        let rule = expr.map(|expr| cadrs_core::variables::SuppressByVariable {
            expr,
            invert: false,
        });
        run_cmd(
            world,
            &cadrs_core::commands::SetSuppressByVariable {
                element,
                feature,
                rule,
            },
        )?;
    } else {
        match expr {
            Some(expr) => run_cmd(
                world,
                &cfg::ConnectParameter {
                    element,
                    feature,
                    slot: p.field.clone(),
                    expr,
                },
            )?,
            None => run_cmd(
                world,
                &cfg::DisconnectParameter {
                    element,
                    feature,
                    slot: p.field.clone(),
                },
            )?,
        }
    }
    configuration_state(world, element)
}

fn studio_state(
    name: &str,
    features: &[cadrs_core::Feature],
    props: &[cadrs_core::PartProps],
    build: &cadrs_core::rebuild::Build,
) -> Value {
    let problem = |id: FeatureId, list: &[(FeatureId, String)]| {
        list.iter().find(|(f, _)| *f == id).map(|(_, m)| m.clone())
    };
    let features: Vec<Value> = features
        .iter()
        .map(|f| {
            let mut v =
                json!({ "name": f.name, "type": cadrs_core::feature_list::type_label(&f.kind) });
            if let Some(e) = problem(f.id, &build.errors) {
                v["error"] = json!(e);
            }
            if let Some(w) = problem(f.id, &build.warnings) {
                v["warning"] = json!(w);
            }
            v
        })
        .collect();
    let parts: Vec<Value> = build
        .parts
        .iter()
        .map(|p| {
            let mut v = json!({ "name": cadrs_core::parts::display_name(p, props), "id": p.id });
            if let Some(m) = &p.mass {
                v["volume_mm3"] = json!(round(m.volume));
            }
            if let Some((lo, hi)) = p.solid.bounds() {
                v["bbox_mm"] = json!([lo.map(round), hi.map(round)]);
            }
            v
        })
        .collect();
    json!({ "name": name, "features": features, "parts": parts })
}

/// To the micrometre (and no "-0").
fn round(x: f64) -> f64 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

fn add_part_studio(world: &mut World, p: &tools::AddPartStudio) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let id = ElementId::new();
    let after = d.active;
    d.execute(&AddElement {
        id,
        kind: NewElementKind::PartStudio,
        name: p.name.clone(),
        after,
    })
    .map_err(|e| e.to_string())?;
    d.set_active(id);
    describe(world)
}

/// A new, empty Assembly tab after the active one. It is not made active: the active Part
/// Studio's tools keep working on it.
fn add_assembly(world: &mut World, p: &tools::AddPartStudio) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let id = ElementId::new();
    let after = d.active;
    d.execute(&AddElement {
        id,
        kind: NewElementKind::Assembly,
        name: p.name.clone(),
        after,
    })
    .map_err(|e| e.to_string())?;
    describe_assembly(&d, id)
}

fn plane_ref(p: Plane) -> PlaneRef {
    match p {
        Plane::Top => PlaneRef::Top,
        Plane::Front => PlaneRef::Front,
        Plane::Right => PlaneRef::Right,
    }
}

/// The sketch operations that draw the entities.
fn sketch_ops(entities: &[SketchEntity]) -> Result<Vec<SketchOp>, String> {
    let v = SVec2::new;
    let mut ops = Vec::new();
    for e in entities {
        match *e {
            SketchEntity::Rectangle { x0, y0, x1, y1 } => {
                if (x1 - x0).abs() < 1e-9 || (y1 - y0).abs() < 1e-9 {
                    return Err("a rectangle needs a width and a height".into());
                }
                let corners = [v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)];
                ops.push(SketchOp::AddPolyline {
                    points: corners.to_vec(),
                    closed: true,
                    construction: false,
                    label: "Add rectangle",
                });
                ops.push(SketchOp::AddConstraints(rectangle_constraints(corners)));
            }
            SketchEntity::Circle { cx, cy, r } => {
                if r <= 0.0 {
                    return Err("a circle's radius must be positive".into());
                }
                ops.push(SketchOp::AddCircle {
                    center: v(cx, cy),
                    radius: r,
                    construction: false,
                });
            }
            SketchEntity::Polygon { ref points } => {
                if points.len() < 3 {
                    return Err("a polygon needs at least 3 points".into());
                }
                ops.push(SketchOp::AddPolyline {
                    points: points.iter().map(|p| v(p[0], p[1])).collect(),
                    closed: true,
                    construction: false,
                    label: "Add polygon",
                });
            }
            SketchEntity::Line { x0, y0, x1, y1 } => {
                ops.push(SketchOp::AddPolyline {
                    points: vec![v(x0, y0), v(x1, y1)],
                    closed: false,
                    construction: false,
                    label: "Add line",
                });
            }
            SketchEntity::Outline {
                start,
                ref segments,
            } => ops.extend(outline_ops(start, segments)?),
            SketchEntity::Arc {
                cx,
                cy,
                sx,
                sy,
                ex,
                ey,
            } => {
                ops.push(SketchOp::AddArc {
                    center: v(cx, cy),
                    start: v(sx, sy),
                    end: v(ex, ey),
                    construction: false,
                });
            }
            SketchEntity::Point { x, y } => ops.push(SketchOp::AddPoint { pos: v(x, y) }),
        }
    }
    Ok(ops)
}

/// An outline's segments as sketch lines and arcs. Each line and arc is its own curve; the sketch
/// merges their ends where they meet, so the segments close into one loop.
fn outline_ops(start: [f64; 2], segments: &[tools::PathSegment]) -> Result<Vec<SketchOp>, String> {
    let v = |p: [f64; 2]| SVec2::new(p[0], p[1]);
    if segments.len() < 2 {
        return Err("an outline needs at least two segments to close".into());
    }
    let mut ops = Vec::new();
    let mut from = start;
    for (i, seg) in segments.iter().enumerate() {
        let n = i + 1;
        match seg {
            tools::PathSegment::Line { to } => {
                if v(*to).distance(v(from)) < 1e-9 {
                    return Err(format!("outline segment {n} has no length"));
                }
                ops.push(SketchOp::AddPolyline {
                    points: vec![v(from), v(*to)],
                    closed: false,
                    construction: false,
                    label: "Add line",
                });
                from = *to;
            }
            tools::PathSegment::Arc { to, center, ccw } => {
                let c = v(*center);
                let r = c.distance(v(from));
                if r < 1e-9 || (c.distance(v(*to)) - r).abs() > 1e-6 * r.max(1.0) {
                    return Err(format!(
                        "outline segment {n}: the arc's end is not on its circle about its center"
                    ));
                }
                if v(*to).distance(v(from)) < 1e-9 {
                    return Err(format!("outline segment {n} has no length"));
                }
                // AddArc runs counter-clockwise from its start: a clockwise arc is one from `to` back to `from`.
                let (s, e) = if *ccw { (from, *to) } else { (*to, from) };
                ops.push(SketchOp::AddArc {
                    center: c,
                    start: v(s),
                    end: v(e),
                    construction: false,
                });
                from = *to;
            }
        }
    }
    if v(from).distance(v(start)) > 1e-6 {
        return Err("the outline must end where it starts".into());
    }
    Ok(ops)
}

/// A point well inside a region: the centroid of its largest triangle.
fn inside(r: &cadrs_sketch::region::Region) -> SVec2 {
    let (pts, tris) = r.triangulate();
    let mut best = (f64::MIN, SVec2::new(0.0, 0.0));
    for t in tris.chunks(3) {
        let (a, b, c) = (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
        let area = ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)).abs() / 2.0;
        if area > best.0 {
            best = (
                area,
                SVec2::new((a.x + b.x + c.x) / 3.0, (a.y + b.y + c.y) / 3.0),
            );
        }
    }
    best.1
}

fn sketch_regions(g: &Sketch) -> Vec<Value> {
    cadrs_sketch::region::regions(g)
        .iter()
        .map(|r| {
            let p = inside(r);
            json!({ "point": [round(p.x), round(p.y)], "area_mm2": round(r.area()) })
        })
        .collect()
}

pub(crate) fn add_sketch(world: &mut World, p: &tools::AddSketch) -> Result<Value, String> {
    let ops = sketch_ops(&p.entities)?;
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    // As the rebuild sees them: after the Variable Studios' variables.
    let features = d
        .doc
        .element(element)
        .ok_or("the Part Studio is gone")?
        .part_features()
        .to_vec();
    let plane = match (&p.plane, &p.face, &p.plane_feature) {
        (Some(pl), None, None) => plane_ref(*pl),
        (None, Some(face), None) => {
            let face: cadrs_core::FaceRef =
                serde_json::from_value(face.clone()).map_err(|e| format!("face: {e}"))?;
            cadrs_core::parts::face_plane(&features, FeatureId(face.face.op), face.face)
                .ok_or("that face is not a planar face of a part")?
        }
        (None, None, Some(name)) => {
            let f = features
                .iter()
                .find(|f| &f.name == name)
                .ok_or_else(|| format!("no feature named {name:?}"))?;
            cadrs_core::parts::plane_feature_ref(&features, f.id)
                .ok_or_else(|| format!("{name:?} is not a Plane feature"))?
        }
        _ => return Err("give exactly one of plane, face or plane_feature".into()),
    };
    let frame = plane.frame();
    let feature = FeatureId::new();
    d.execute(&AddSketch {
        element,
        feature,
        plane: Some(plane),
    })
    .map_err(|e| e.to_string())?;
    let before: std::collections::HashSet<cadrs_sketch::CurveId> = d
        .doc
        .element(element)
        .and_then(|e| e.feature(feature))
        .and_then(|f| f.sketch())
        .map(|s| s.geometry.curves.keys().collect())
        .unwrap_or_default();
    if !ops.is_empty() {
        d.execute(&cadrs_core::commands::EditSketch {
            element,
            feature,
            op: SketchOp::Batch(ops),
        })
        .map_err(|e| e.to_string())?;
    }
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let f = e.feature(feature).ok_or("the sketch is gone")?;
    let s = f.sketch().ok_or("not a sketch")?;
    let n = cross(frame.u, frame.v);
    let curves: Vec<Value> = s
        .geometry
        .curves
        .iter()
        .filter(|(id, _)| !before.contains(id))
        .map(|(id, c)| json!({ "id": id, "kind": format!("{c:?}").split(['(', ' ', '{']).next().unwrap_or("") }))
        .collect();
    Ok(json!({
        "sketch": f.name,
        "id": f.id.0.to_string(),
        "curves": curves,
        "frame": { "origin": frame.origin.map(round), "x": frame.u.map(round), "y": frame.v.map(round), "normal": n.map(round) },
        "regions": sketch_regions(&s.geometry),
    }))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// A feature type's defaults, for add_feature.
/// A feature type add_feature takes: its name, the other names it answers to, and its
/// defaults (None: built from the params by hand, as a Variable's and an Image's are).
pub(crate) struct FeatureType {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub template: Option<fn() -> FeatureKind>,
}

const fn ty(
    name: &'static str,
    aliases: &'static [&'static str],
    template: fn() -> FeatureKind,
) -> FeatureType {
    FeatureType {
        name,
        aliases,
        template: Some(template),
    }
}

/// Every type add_feature takes (sketches are add_sketch's), in the toolbar's order.
pub(crate) const FEATURE_TYPES: &[FeatureType] = {
    use cadrs_core::sheetmetal_features::SheetMetalFeature as Sm;
    use cadrs_core::sheetmetal_tools::SheetMetalTool as Tool;
    use cadrs_core::{
        advanced, applied, direct_edit, draft, frame, pattern, plane, sheetmetal_features as smf,
        sheetmetal_tools as smt, surfacing, transform,
    };
    use direct_edit::{DirectEditFeature, DirectEditKind};
    use pattern::{PatternFeature, PatternKind};
    &[
        ty("Extrude", &[], || {
            FeatureKind::Extrude(ExtrudeFeature::default())
        }),
        ty("Revolve", &[], || FeatureKind::Revolve(Default::default())),
        ty("Sweep", &[], || {
            FeatureKind::Sweep(advanced::SweepFeature::default())
        }),
        ty("Loft", &[], || {
            FeatureKind::Loft(advanced::LoftFeature::default())
        }),
        ty("Thicken", &[], || {
            FeatureKind::Thicken(surfacing::ThickenFeature::default())
        }),
        ty("Enclose", &[], || {
            FeatureKind::Enclose(surfacing::EncloseFeature::default())
        }),
        ty("Sketch3d", &["3dsketch"], || {
            FeatureKind::Sketch3d(cadrs_core::sketch3d::Sketch3dFeature::default())
        }),
        ty("Fillet", &[], || {
            FeatureKind::Fillet(applied::FilletFeature::default())
        }),
        ty("Chamfer", &[], || {
            FeatureKind::Chamfer(applied::ChamferFeature::default())
        }),
        ty("Draft", &[], || {
            FeatureKind::Draft(draft::DraftFeature::default())
        }),
        // A wall along sketch curves (lines and arcs) up to the parts, normal or parallel to
        // the sketch's plane.
        ty("Rib", &[], || {
            FeatureKind::Rib(cadrs_core::rib::RibFeature::default())
        }),
        ty("Shell", &[], || {
            FeatureKind::Shell(applied::ShellFeature::default())
        }),
        ty("Dome", &[], || {
            FeatureKind::Dome(applied::DomeFeature::default())
        }),
        ty("Wrap", &[], || {
            FeatureKind::Wrap(cadrs_core::wrap::WrapFeature::default())
        }),
        ty("Hole", &[], || {
            FeatureKind::Hole(applied::HoleFeature::default())
        }),
        ty("Thread", &[], || {
            FeatureKind::Thread(cadrs_core::thread::ThreadFeature::default())
        }),
        ty("Gear", &[], || {
            FeatureKind::Gear(cadrs_core::gear::GearFeature::default())
        }),
        ty("Frame", &[], || {
            FeatureKind::Frame(frame::FrameFeature::default())
        }),
        ty("FrameTrim", &[], || {
            FeatureKind::FrameTrim(frame::FrameTrimFeature::default())
        }),
        ty("CutList", &[], || {
            FeatureKind::CutList(frame::CutListFeature::default())
        }),
        ty("DeleteFace", &[], || {
            FeatureKind::DirectEdit(DirectEditFeature::default())
        }),
        ty("MoveFace", &[], || {
            FeatureKind::DirectEdit(DirectEditFeature {
                kind: DirectEditKind::MoveFace,
                ..Default::default()
            })
        }),
        ty("Simplify", &[], || {
            FeatureKind::DirectEdit(DirectEditFeature {
                kind: DirectEditKind::Simplify,
                ..Default::default()
            })
        }),
        ty("Pattern", &["LinearPattern"], || {
            FeatureKind::Pattern(PatternFeature::new(PatternKind::Linear))
        }),
        ty("CircularPattern", &[], || {
            FeatureKind::Pattern(PatternFeature::new(PatternKind::Circular))
        }),
        ty("CurvePattern", &[], || {
            FeatureKind::Pattern(PatternFeature::new(PatternKind::Curve))
        }),
        ty("Mirror", &[], || {
            FeatureKind::Mirror(pattern::MirrorFeature::default())
        }),
        ty("Boolean", &[], || FeatureKind::Boolean(Default::default())),
        ty("Split", &[], || {
            FeatureKind::Split(advanced::SplitFeature::default())
        }),
        ty("Transform", &[], || {
            FeatureKind::Transform(transform::TransformFeature::default())
        }),
        ty("DeletePart", &[], || {
            FeatureKind::DeletePart(Default::default())
        }),
        ty("CompositePart", &["Composite"], || {
            FeatureKind::Composite(transform::CompositeFeature::default())
        }),
        ty("PublishGeometry", &["Publish"], || {
            FeatureKind::Publish(cadrs_core::publish::PublishFeature::default())
        }),
        ty("Plane", &[], || {
            FeatureKind::Plane(plane::PlaneFeature::default())
        }),
        ty("MateConnector", &[], || {
            FeatureKind::MateConnector(cadrs_core::mate::MateConnectorFeature::default())
        }),
        ty("Helix", &[], || {
            FeatureKind::Helix(surfacing::HelixFeature::default())
        }),
        ty("ProjectedCurve", &["ProjectCurve"], || {
            FeatureKind::ProjectCurve(surfacing::ProjectCurveFeature::default())
        }),
        ty("FaceBlend", &[], || {
            FeatureKind::FaceBlend(surfacing::FaceBlendFeature::default())
        }),
        ty("Fill", &[], || {
            FeatureKind::Fill(surfacing::FillFeature::default())
        }),
        FeatureType {
            name: "Variable",
            aliases: &[],
            template: None,
        },
        FeatureType {
            name: "Image",
            aliases: &[],
            template: None,
        },
        ty("Derived", &[], || FeatureKind::Derived(Box::default())),
        // A Custom feature (#476): a Derived of the Part Studio that defines it (its
        // configuration inputs are the feature's parameters: `configuration`), merged with
        // parts of this one (`merge: {op: Union | Subtract | Intersect, targets: [part ids]}`).
        ty("Custom", &["CustomFeature"], || {
            FeatureKind::Derived(Box::new(cadrs_core::derived::DerivedFeature {
                merge: Some(cadrs_core::derived::DerivedMerge::default()),
                ..Default::default()
            }))
        }),
        ty("SheetMetalModel", &["SheetMetal"], || {
            FeatureKind::SheetMetalModel(cadrs_core::sheetmetal::SheetMetalModelFeature::default())
        }),
        ty("Flange", &[], || {
            FeatureKind::SheetMetal(Sm::Flange(smf::FlangeFeature::default()))
        }),
        ty("Hem", &[], || {
            FeatureKind::SheetMetal(Sm::Hem(smf::HemFeature::default()))
        }),
        ty("MakeJoint", &[], || {
            FeatureKind::SheetMetal(Sm::MakeJoint(smf::MakeJointFeature::default()))
        }),
        ty("Tab", &[], || {
            FeatureKind::SheetMetalTool(Tool::Tab(smt::TabFeature::default()))
        }),
        ty("Bend", &[], || {
            FeatureKind::SheetMetalTool(Tool::Bend(smt::BendFeature::default()))
        }),
        ty("Jog", &[], || {
            FeatureKind::SheetMetalTool(Tool::Jog(smt::JogFeature::default()))
        }),
        ty("Corner", &[], || {
            FeatureKind::SheetMetalTool(Tool::Corner(smt::CornerFeature::default()))
        }),
        ty("BendRelief", &[], || {
            FeatureKind::SheetMetalTool(Tool::BendRelief(smt::BendReliefFeature::default()))
        }),
        ty("CornerBreak", &[], || {
            FeatureKind::SheetMetalTool(Tool::CornerBreak(smt::CornerBreakFeature::default()))
        }),
        ty("ModifyJoint", &[], || {
            FeatureKind::ModifyJoint(cadrs_core::sheetmetal_joint::ModifyJointFeature::default())
        }),
        ty("SheetMetalLoft", &[], || {
            FeatureKind::SheetMetalLoft(
                cadrs_core::sheetmetal_loft::SheetMetalLoftFeature::default(),
            )
        }),
        ty("Form", &[], || {
            FeatureKind::Form(cadrs_core::sheetmetal_form::FormFeature::default())
        }),
        ty("TagForm", &["Tag"], || {
            FeatureKind::TagForm(cadrs_core::sheetmetal_form::TagFormFeature::default())
        }),
        ty("FlatExtrude", &[], || {
            FeatureKind::FlatExtrude(cadrs_core::sheetmetal_flat::FlatExtrudeFeature::default())
        }),
        ty(
            "FinishSheetMetal",
            &["Finish", "FinishSheetMetalModel"],
            || FeatureKind::SheetMetalTool(Tool::Finish(smt::FinishFeature::default())),
        ),
    ]
};

/// A type's fields with their defaults, as add_feature's `params` take them (under the enum
/// tags, see [`innermost`]). Variable and Image are built from their params by hand, so theirs
/// are written out here.
fn type_defaults(t: &FeatureType) -> Value {
    match (t.name, t.template) {
        ("Variable", _) => json!({
            "name": "", "expr": "0 mm", "var_type": "Length", "description": "",
        }),
        ("Image", _) => json!({
            "file": "", "plane": "Top", "plane_feature": null, "center": [0.0, 0.0],
            "width": null, "height": null, "dpi": null, "rotation": 0.0,
        }),
        (_, Some(make)) => {
            let mut v = serde_json::to_value(make()).unwrap_or(Value::Null);
            match v.as_object_mut().and_then(|o| o.values_mut().next()) {
                Some(inner) => innermost(inner).clone(),
                None => Value::Null,
            }
        }
        (_, None) => Value::Null,
    }
}

/// list_feature_types: every type's names and fields, or one type's defaults.
fn list_feature_types(p: &tools::ListFeatureTypes) -> Result<Value, String> {
    if let Some(name) = &p.kind {
        let t = feature_type(name).ok_or_else(|| unknown_type(name))?;
        return Ok(json!({
            "type": t.name,
            "aliases": t.aliases,
            "defaults": type_defaults(t),
        }));
    }
    let types: Vec<Value> = FEATURE_TYPES
        .iter()
        .map(|t| {
            let fields: Vec<String> = match type_defaults(t) {
                Value::Object(o) => o.keys().cloned().collect(),
                _ => Vec::new(),
            };
            json!({ "type": t.name, "aliases": t.aliases, "fields": fields })
        })
        .collect();
    Ok(json!({
        "types": types,
        "note": "list_feature_types {\"type\": name} gives a type's defaults; sketches are add_sketch's",
    }))
}

/// A type name as add_feature compares it: any case, without spaces, `_` or `-`.
fn type_key(name: &str) -> String {
    name.to_ascii_lowercase().replace([' ', '_', '-'], "")
}

/// The feature type named `name` (or one of its other names).
pub(crate) fn feature_type(name: &str) -> Option<&'static FeatureType> {
    let k = type_key(name);
    FEATURE_TYPES
        .iter()
        .find(|t| type_key(t.name) == k || t.aliases.iter().any(|a| type_key(a) == k))
}

/// The defaults of the type named `kind`.
#[cfg(test)]
fn template(kind: &str) -> Option<FeatureKind> {
    feature_type(kind)?.template.map(|t| t())
}

/// Why add_feature can't make `kind`: a sketch (add_sketch's), or an unknown name (with the
/// list of the ones it takes).
fn unknown_type(kind: &str) -> String {
    match type_key(kind).as_str() {
        "sketch" => "use add_sketch for sketches".into(),
        _ => format!(
            "unknown feature type {kind:?}; the types are {}",
            FEATURE_TYPES
                .iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `patch` merged into `base`: objects key by key, anything else replaced.
fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// The fields of a feature's JSON under its enum tags: a sheet metal Flange is
/// {"Flange": {fields}} inside its FeatureKind's tag. A tag is a one-key object whose key starts
/// with a capital (fields are snake_case).
fn innermost(v: &mut Value) -> &mut Value {
    let is_tag = |v: &Value| {
        v.as_object().is_some_and(|o| {
            o.len() == 1
                && o.iter()
                    .all(|(k, x)| k.starts_with(|c: char| c.is_ascii_uppercase()) && x.is_object())
        })
    };
    if is_tag(v) {
        let inner = v
            .as_object_mut()
            .and_then(|o| o.values_mut().next())
            .expect("a tag has one value");
        innermost(inner)
    } else {
        v
    }
}

/// `kind` with the JSON fields of `patch` merged over its own (its innermost ones).
fn patched(kind: &FeatureKind, patch: &Value) -> Result<FeatureKind, String> {
    let mut v = serde_json::to_value(kind).map_err(|e| e.to_string())?;
    if !patch.is_null() {
        let inner = innermost(
            v.as_object_mut()
                .and_then(|o| o.values_mut().next())
                .ok_or("this feature has no fields to set")?,
        );
        merge(inner, patch);
    }
    serde_json::from_value(v).map_err(|e| format!("bad params: {e}"))
}

/// What a change left: the feature's name, its error or warning, and the parts.
fn outcome(world: &World, element: ElementId, feature: FeatureId) -> Result<Value, String> {
    let d = doc(world)?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let name = e
        .feature(feature)
        .map(|f| f.name.clone())
        .unwrap_or_default();
    let (studio, features, props) = (
        e.name.clone(),
        e.features().to_vec(),
        e.part_props().to_vec(),
    );
    after_build(world, e.active_features(), move |b| {
        let state = studio_state(&studio, &features, &props, b);
        let mut out = json!({ "feature": name, "parts": state["parts"] });
        if let Some(f) = state["features"]
            .as_array()
            .and_then(|fs| fs.iter().find(|f| f["name"] == name.as_str()))
        {
            for k in ["error", "warning"] {
                if let Some(m) = f.get(k) {
                    out[k] = m.clone();
                }
            }
        }
        Ok(out)
    })
}

/// The Document menu's Full rebuild, answered with the rebuild's times once it is done.
fn rebuild(world: &mut World, p: &tools::Rebuild) -> Result<Value, String> {
    let element = part_studio(doc(world)?, p.part_studio.as_deref())?;
    crate::document::full_rebuild(world);
    let d = doc(world)?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let studio = e.name.clone();
    let features = e.features().to_vec();
    let ms = |d: std::time::Duration| (d.as_secs_f64() * 10_000.0).round() / 10.0;
    after_build(world, e.active_features(), move |b| {
        let name = |id: &FeatureId| {
            features
                .iter()
                .find(|f| f.id == *id)
                .map(|f| f.name.clone())
                .unwrap_or_default()
        };
        Ok(json!({
            "part_studio": studio,
            "features": features.len(),
            "computed": b.computed,
            "parts": b.parts.len(),
            "elapsed_ms": ms(b.elapsed),
            "times": b.times.iter().map(|(id, t)| json!({ "feature": name(id), "ms": ms(*t) })).collect::<Vec<_>>(),
            "errors": b.errors.iter().map(|(id, e)| json!({ "feature": name(id), "error": e })).collect::<Vec<_>>(),
        }))
    })
}

fn feature_named(
    d: &ActiveDocument,
    element: ElementId,
    name: &str,
) -> Result<cadrs_core::Feature, String> {
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    e.features()
        .iter()
        .find(|f| f.name == name)
        .cloned()
        .ok_or_else(|| format!("no feature named {name:?}"))
}

/// Replaces a patch's `region_points` ({"sketch": name, "points": [[x, y], …]}, the points
/// omitted for every region) with the `regions` they pick.
fn expand_regions(d: &ActiveDocument, element: ElementId, patch: &Value) -> Result<Value, String> {
    let mut patch = patch.clone();
    let Some(rp) = patch
        .as_object_mut()
        .and_then(|o| o.remove("region_points"))
    else {
        return Ok(patch);
    };
    let name = rp["sketch"]
        .as_str()
        .ok_or("region_points needs a sketch name")?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let sketch = e
        .features()
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(|| format!("no feature named {name:?}"))?;
    let FeatureKind::Sketch(s) = &sketch.kind else {
        return Err(format!("{name:?} is not a sketch"));
    };
    let regions = cadrs_sketch::region::regions(&s.geometry);
    let picked: Vec<usize> = match rp.get("points").and_then(|p| p.as_array()) {
        None => (0..regions.len()).collect(),
        Some(points) => points
            .iter()
            .map(|q| {
                let (x, y) = (
                    q[0].as_f64().unwrap_or(f64::NAN),
                    q[1].as_f64().unwrap_or(f64::NAN),
                );
                cadrs_sketch::region::region_at(&regions, SVec2::new(x, y))
                    .ok_or_else(|| format!("no region of {name:?} contains [{x}, {y}]"))
            })
            .collect::<Result<_, _>>()?,
    };
    let refs: Vec<cadrs_core::RegionRef> = picked
        .iter()
        .map(|&i| cadrs_core::RegionRef::new(sketch.id, &regions[i]))
        .collect();
    if let Some(o) = patch.as_object_mut() {
        o.insert(
            "regions".into(),
            serde_json::to_value(refs).map_err(|e| e.to_string())?,
        );
    }
    Ok(patch)
}

pub(crate) fn add_feature(world: &mut World, p: &tools::AddFeature) -> Result<Value, String> {
    let element = part_studio(doc(world)?, p.part_studio.as_deref())?;
    let ty = feature_type(&p.kind).ok_or_else(|| unknown_type(&p.kind))?;
    let kind = match (ty.name, ty.template) {
        ("Variable", _) => variable_feature(doc(world)?, element, &p.params)?,
        ("Image", _) => image_feature(doc(world)?, element, &p.params)?,
        (_, Some(template)) => {
            let params = expand_regions(doc(world)?, element, &p.params)?;
            patched(&template(), &params)?
        }
        (name, None) => return Err(format!("{name} has no template")),
    };
    if matches!(kind, FeatureKind::Sketch(_)) {
        return Err("use add_sketch for sketches".into());
    }
    // Curves picked one by one (a thin wall's) extrude from their sketches.
    let mut kind = kind;
    if let FeatureKind::Extrude(x) = &mut kind {
        for (sketch, _) in &x.curves {
            if !x.sketches.contains(sketch) {
                x.sketches.push(*sketch);
            }
        }
    }
    // Where it goes: above `before`, or at the rollback bar.
    let to = match &p.before {
        Some(name) => Some(
            doc(world)?
                .doc
                .element(element)
                .ok_or("the Part Studio is gone")?
                .features()
                .iter()
                .position(|f| &f.name == name)
                .ok_or_else(|| format!("no feature named {name:?}"))?,
        ),
        None => None,
    };
    let mut d = doc_mut(world)?;
    let mark = d.history.undo_len();
    let feature = FeatureId::new();
    let base_name = cadrs_core::feature_list::type_label(&kind).to_string();
    let label = format!("Insert {}", base_name.to_lowercase());
    d.execute(&cadrs_core::commands::AddFeature {
        element,
        feature,
        base_name,
        kind,
    })
    .map_err(|e| e.to_string())?;
    if let Some(to) = to {
        let moved = d.execute(&cadrs_core::commands::MoveFeature {
            element,
            feature,
            to,
            label: label.clone(),
        });
        if let Err(e) = moved {
            d.discard_element_since(mark, element);
            return Err(e.to_string());
        }
        d.squash_element_since(mark, element, label);
    }
    outcome(world, element, feature)
}

/// A Variable from add_feature's params: {"name", "expr" (or "value", a number in the type's
/// unit), "var_type": "Length" | "Angle" | "Number" | "Any", "description"}.
fn variable_feature(
    d: &ActiveDocument,
    element: ElementId,
    params: &Value,
) -> Result<FeatureKind, String> {
    use cadrs_core::variables::{VariableFeature, VariableType};
    let p = params
        .as_object()
        .ok_or("params: give the variable's name and expr")?;
    let name = p
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim_start_matches('#');
    let var_type: VariableType = match p.get("var_type").or_else(|| p.get("type")) {
        Some(t) => serde_json::from_value(t.clone()).map_err(|e| format!("var_type: {e}"))?,
        None => VariableType::Length,
    };
    let expr = match (p.get("expr"), p.get("value")) {
        (Some(Value::String(e)), _) => e.clone(),
        (Some(Value::Number(n)), _) | (None, Some(Value::Number(n))) => {
            let n = n.as_f64().unwrap_or_default();
            match var_type {
                VariableType::Length => format!("{n} mm"),
                VariableType::Angle => format!("{n} deg"),
                _ => n.to_string(),
            }
        }
        (None, Some(Value::String(e))) => e.clone(),
        _ => return Err("give the variable's expr (\"10 mm\", \"#width / 2\") or value".into()),
    };
    let mut v = VariableFeature::typed(var_type, name, &expr);
    if let Some(desc) = p.get("description").and_then(Value::as_str) {
        v.description = desc.to_string();
    }
    if let Some(problem) = v.problem() {
        return Err(problem.into());
    }
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let named =
        |f: &cadrs_core::Feature| matches!(&f.kind, FeatureKind::Variable(o) if o.name == v.name);
    // A configuration's inputs are Variables ahead of the list; a Variable Studio's may be
    // shadowed by one of the tab's own, so they don't count.
    if e.studio_features()
        .iter()
        .any(|f| f.name.starts_with(cadrs_core::configuration::INPUT_FEATURE) && named(f))
    {
        return Err(format!(
            "#{} is a configuration input: give this Variable another name",
            v.name
        ));
    }
    if e.features().iter().any(named) {
        return Err(format!(
            "#{} is already a variable of this Part Studio",
            v.name
        ));
    }
    Ok(FeatureKind::Variable(v))
}

/// An Image from add_feature's params: {"file": a PNG, JPEG or GIF path, "plane": "Top" |
/// "Front" | "Right" or "plane_feature": a Plane feature's name, "center": [u, v] mm, its size
/// as "width" and/or "height" mm (one keeps the picture's aspect) or "dpi" (a scan's: its pixels
/// at that resolution), "rotation": degrees counter-clockwise}.
fn image_feature(
    d: &ActiveDocument,
    element: ElementId,
    params: &Value,
) -> Result<FeatureKind, String> {
    let p = params.as_object().ok_or("params: give the image's file")?;
    let path = std::path::Path::new(
        p.get("file")
            .and_then(Value::as_str)
            .ok_or("give the image's file (a path)")?,
    );
    let bytes = cadrs_fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image")
        .to_string();
    let plane = match (p.get("plane"), p.get("plane_feature")) {
        (Some(pl), None) => {
            let pl: tools::Plane =
                serde_json::from_value(pl.clone()).map_err(|e| format!("plane: {e}"))?;
            plane_ref(pl)
        }
        (None, Some(name)) => {
            let name = name.as_str().ok_or("plane_feature: a feature's name")?;
            let features = d
                .doc
                .element(element)
                .ok_or("the Part Studio is gone")?
                .part_features()
                .to_vec();
            let f = features
                .iter()
                .find(|f| f.name == name)
                .ok_or_else(|| format!("no feature named {name:?}"))?;
            cadrs_core::parts::plane_feature_ref(&features, f.id)
                .ok_or_else(|| format!("{name:?} is not a Plane feature"))?
        }
        (None, None) => PlaneRef::Top,
        _ => return Err("give plane or plane_feature, not both".into()),
    };
    let num = |k: &str| p.get(k).and_then(Value::as_f64);
    let center = match p.get("center").and_then(Value::as_array) {
        Some(c) if c.len() == 2 => [c[0].as_f64().unwrap_or(0.0), c[1].as_f64().unwrap_or(0.0)],
        Some(_) => return Err("center: [u, v] in mm".into()),
        None => [0.0, 0.0],
    };
    let mut x =
        cadrs_core::picture::ImageFeature::from_file(&file_name, bytes.clone(), plane, center)?;
    let aspect = x.height / x.width;
    match (num("width"), num("height"), num("dpi")) {
        (Some(w), Some(h), _) => (x.width, x.height) = (w, h),
        (Some(w), None, _) => (x.width, x.height) = (w, w * aspect),
        (None, Some(h), _) => (x.width, x.height) = (h / aspect, h),
        (None, None, Some(dpi)) if dpi > 0.0 => {
            let (pw, ph) = cadrs_core::picture::pixel_size(&bytes, x.format)?;
            (x.width, x.height) = (pw as f64 * 25.4 / dpi, ph as f64 * 25.4 / dpi);
        }
        (None, None, Some(_)) => return Err("dpi must be above 0".into()),
        (None, None, None) => {}
    }
    if !(x.width > 0.0 && x.height > 0.0) {
        return Err("width and height must be above 0".into());
    }
    x.rotation = num("rotation").unwrap_or(0.0);
    Ok(FeatureKind::Image(x))
}

pub(crate) fn edit_feature(world: &mut World, p: &tools::EditFeature) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let f = feature_named(&d, element, &p.name)?;
    let params = expand_regions(&d, element, &p.params)?;
    let kind = patched(&f.kind, &params)?;
    d.execute(&cadrs_core::commands::SetFeature {
        element,
        feature: f.id,
        kind,
        label: format!("Edit {}", f.name),
    })
    .map_err(|e| e.to_string())?;
    outcome(world, element, f.id)
}

/// A sketch edit as the engine's op. An array is a batch (one undoable step), and an
/// {"type": "batch", "ops": [...]}, or {"type": "add_constraints", "specs": [...]}, is read by
/// hand: the engine's `Batch` and `AddConstraints` are tuple variants, which tagged JSON can't carry.
fn sketch_op_from_json(v: &Value) -> Result<SketchOp, String> {
    let ops = |items: &Value| -> Result<Vec<SketchOp>, String> {
        items
            .as_array()
            .ok_or("expected an array of edits")?
            .iter()
            .map(sketch_op_from_json)
            .collect()
    };
    if v.is_array() {
        return Ok(SketchOp::Batch(ops(v)?));
    }
    match v.get("type").and_then(Value::as_str) {
        Some("batch") => Ok(SketchOp::Batch(ops(v.get("ops").unwrap_or(&Value::Null))?)),
        Some("add_constraints") => {
            let specs = serde_json::from_value(v.get("specs").cloned().unwrap_or(Value::Null))
                .map_err(|e| format!("specs: {e}"))?;
            Ok(SketchOp::AddConstraints(specs))
        }
        _ => serde_json::from_value(v.clone()).map_err(|e| format!("bad sketch edit: {e}")),
    }
}

/// A sketch key as the id get_feature shows it ({"idx", "version"}).
fn entity_id(k: impl serde::Serialize) -> tools::EntityId {
    let v = serde_json::to_value(k).expect("a sketch key serializes");
    serde_json::from_value(v).expect("a sketch key is {idx, version}")
}

/// A sketch's ids of each kind, to tell what an edit created and removed.
fn sketch_ids(s: &Sketch) -> tools::SketchIds {
    tools::SketchIds {
        curves: s.curves.keys().map(entity_id).collect(),
        points: s.points.keys().map(entity_id).collect(),
        dimensions: s.dimensions.keys().map(entity_id).collect(),
        constraints: s.constraints.keys().map(entity_id).collect(),
        omitted: 0,
    }
}

/// At most this many ids of each kind in an edit's reply (a 50 × 50 pattern's were 100 000
/// characters, more than a client takes).
const MAX_IDS: usize = 20;

/// `ids` with each list cut to [`MAX_IDS`], the rest counted.
fn short_ids(mut ids: tools::SketchIds) -> tools::SketchIds {
    for l in [
        &mut ids.curves,
        &mut ids.points,
        &mut ids.dimensions,
        &mut ids.constraints,
    ] {
        if l.len() > MAX_IDS {
            ids.omitted += l.len() - MAX_IDS;
            l.truncate(MAX_IDS);
        }
    }
    ids
}

/// The ids in `now` that `was` lacks.
fn new_ids(now: &tools::SketchIds, was: &tools::SketchIds) -> tools::SketchIds {
    let only = |a: &[tools::EntityId], b: &[tools::EntityId]| {
        let b: std::collections::HashSet<_> = b.iter().collect();
        a.iter()
            .copied()
            .filter(|id| !b.contains(id))
            .collect::<Vec<_>>()
    };
    tools::SketchIds {
        curves: only(&now.curves, &was.curves),
        points: only(&now.points, &was.points),
        dimensions: only(&now.dimensions, &was.dimensions),
        constraints: only(&now.constraints, &was.constraints),
        omitted: 0,
    }
}

/// The sketch's closed regions, each with a point inside it.
fn typed_regions(g: &Sketch) -> Vec<tools::SketchRegion> {
    cadrs_sketch::region::regions(g)
        .iter()
        .map(|r| {
            let p = inside(r);
            tools::SketchRegion {
                point: [round(p.x), round(p.y)],
                area_mm2: round(r.area()),
            }
        })
        .collect()
}

/// Any sketch edit: its ids created and removed, the regions, and the solve's state.
fn edit_sketch(world: &mut World, p: &tools::EditSketch) -> Result<tools::SketchEdited, String> {
    let op = sketch_op_from_json(&p.op)?;
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let f = feature_named(&d, element, &p.sketch)?;
    let before = sketch_ids(
        &f.sketch()
            .ok_or_else(|| format!("{:?} is not a sketch", p.sketch))?
            .geometry,
    );
    d.execute(&cadrs_core::commands::EditSketch {
        element,
        feature: f.id,
        op,
    })
    .map_err(|e| e.to_string())?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let g = &e
        .feature(f.id)
        .and_then(|f| f.sketch())
        .ok_or("the sketch is gone")?
        .geometry;
    let after = sketch_ids(g);
    let analysis = cadrs_sketch::solve::analyze(g);
    let conflicts = cadrs_sketch::solve::conflicts(g)
        .into_iter()
        .map(|c| match c {
            cadrs_sketch::solve::Source::Constraint(id) => {
                tools::SketchConflict::Constraint { id: entity_id(id) }
            }
            cadrs_sketch::solve::Source::Dimension(id) => {
                tools::SketchConflict::Dimension { id: entity_id(id) }
            }
            cadrs_sketch::solve::Source::Arc(curve) => tools::SketchConflict::Arc {
                curve: entity_id(curve),
            },
            _ => tools::SketchConflict::Other {
                description: format!("{c:?}"),
            },
        })
        .collect();
    Ok(tools::SketchEdited {
        sketch: p.sketch.clone(),
        created: short_ids(new_ids(&after, &before)),
        removed: short_ids(new_ids(&before, &after)),
        regions: typed_regions(g),
        fully_constrained: analysis.fully_constrained(),
        has_conflicts: analysis.has_conflicts(),
        conflicts,
    })
}

fn get_feature(world: &mut World, p: &tools::FeatureName) -> Result<Value, String> {
    let d = doc(world)?;
    let element = part_studio(d, p.part_studio.as_deref())?;
    let f = feature_named(d, element, &p.name)?;
    let kind = serde_json::to_value(&f.kind).map_err(|e| e.to_string())?;
    Ok(json!({ "name": f.name, "id": f.id.0.to_string(), "feature": kind }))
}

fn delete_feature(world: &mut World, p: &tools::FeatureName) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let f = feature_named(&d, element, &p.name)?;
    d.execute(&cadrs_core::commands::DeleteFeature {
        element,
        feature: f.id,
        label: format!("Delete {}", f.name),
    })
    .map_err(|e| e.to_string())?;
    describe(world)
}

/// Makes a named version of the document as it is (committed changes only).
fn create_version(world: &mut World, p: &tools::CreateVersion) -> Result<Value, String> {
    doc(world)?;
    if world
        .get_resource::<crate::history_panel::DocLog>()
        .and_then(|l| l.log.as_ref())
        .is_none()
    {
        return Err("the open document keeps no history".into());
    }
    let before = versions(world).len();
    crate::history_panel::create_version(world, &p.name, p.description.as_deref().unwrap_or(""));
    // Someone else's shared document: its owner's cadrs makes the version, which arrives here
    // a moment later.
    if crate::collab::live::is_guest(world) {
        return Ok(
            json!({ "asked": "the owner's cadrs makes the version; list_versions shows it once it arrives" }),
        );
    }
    if versions(world).len() == before {
        return Err("no version was made: finish the open dialog or edit first".into());
    }
    list_versions(world)
}

fn versions(world: &World) -> Vec<cadrs_core::history_log::Version> {
    world
        .get_resource::<crate::history_panel::DocLog>()
        .and_then(|l| l.log.as_ref())
        .map(|l| l.versions().to_vec())
        .unwrap_or_default()
}

fn list_versions(world: &mut World) -> Result<Value, String> {
    doc(world)?;
    let entries = world
        .get_resource::<crate::history_panel::DocLog>()
        .and_then(|l| l.log.as_ref())
        .map_or(0, |l| l.len());
    let list: Vec<Value> = versions(world)
        .iter()
        .map(|v| {
            json!({ "name": v.name(), "description": v.description(), "entry": v.entry(),
                    "time": v.time() })
        })
        .collect();
    Ok(json!({ "versions": list, "history_entries": entries }))
}

/// Restores the whole document to a version's entry (one undoable step), then answers like
/// get_document once the active Part Studio has rebuilt.
fn restore_version(world: &mut World, p: &tools::VersionName) -> Result<Value, String> {
    doc(world)?;
    let v = versions(world)
        .into_iter()
        .rev()
        .find(|v| v.name() == p.name)
        .ok_or_else(|| format!("no version named {:?}", p.name))?;
    crate::history_panel::restore(world, v.entry());
    describe(world)
}

fn rename_feature(world: &mut World, p: &tools::RenameFeature) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let f = feature_named(&d, element, &p.name)?;
    d.execute(&cadrs_core::commands::RenameFeature {
        element,
        feature: f.id,
        name: p.to.clone(),
    })
    .map_err(|e| e.to_string())?;
    Ok(json!({ "renamed": p.name, "to": p.to }))
}

/// Shows or hides a sketch or plane with its eye.
fn set_feature_visible(world: &mut World, p: &tools::SetFeatureVisible) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let f = feature_named(&d, element, &p.name)?;
    d.execute(&cadrs_core::commands::SetSketchVisibility {
        element,
        sketch: f.id,
        visible: Some(p.visible),
    })
    .map_err(|e| e.to_string())?;
    Ok(json!({ "feature": p.name, "visible": p.visible }))
}

/// Moves the rollback bar: below `index` features, or just below the feature `after`.
fn set_rollback(world: &mut World, p: &tools::SetRollback) -> Result<Value, String> {
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let names: Vec<String> = {
        let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
        e.features().iter().map(|f| f.name.clone()).collect()
    };
    let index = match (&p.after, p.index) {
        (Some(name), _) => Some(
            names
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("no feature named {name:?}"))?
                + 1,
        ),
        (None, i) => i,
    }
    .filter(|&i| i < names.len());
    d.execute(&cadrs_core::commands::SetRollback { element, index })
        .map_err(|e| e.to_string())?;
    let at = index.unwrap_or(names.len());
    Ok(json!({
        "rollback": at,
        "features": names.len(),
        "last_built": at.checked_sub(1).and_then(|i| names.get(i)),
        "next": names.get(at),
    }))
}

/// The named UI nodes' rectangles (logical pixels), top to bottom.
fn get_ui_layout(world: &mut World, p: &tools::GetUiLayout) -> Result<Value, String> {
    let want = p.name.as_deref().map(str::to_lowercase);
    let mut q = world.query::<(
        &Name,
        &ComputedNode,
        &bevy::ui::UiGlobalTransform,
        &InheritedVisibility,
        Option<&ChildOf>,
    )>();
    let mut nodes: Vec<(f32, f32, Value)> = q
        .iter(world)
        .filter(|(n, ..)| {
            want.as_ref()
                .is_none_or(|w| n.as_str().to_lowercase().contains(w))
        })
        .map(|(n, node, t, vis, parent)| {
            let k = node.inverse_scale_factor();
            let size = node.size() * k;
            let top_left = t.translation * k - size / 2.0;
            let parent = parent
                .and_then(|c| world.get::<Name>(c.parent()))
                .map(|n| n.as_str().to_string());
            let round = |v: f32| (v * 10.0).round() / 10.0;
            (
                top_left.y,
                top_left.x,
                json!({
                    "name": n.as_str(),
                    "x": round(top_left.x),
                    "y": round(top_left.y),
                    "w": round(size.x),
                    "h": round(size.y),
                    "shown": vis.get(),
                    "parent": parent,
                }),
            )
        })
        .collect();
    nodes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let total = nodes.len();
    let limit = p.limit.unwrap_or(200);
    Ok(json!({
        "nodes": nodes.into_iter().take(limit).map(|(.., v)| v).collect::<Vec<_>>(),
        "matched": total,
    }))
}

/// Sets and saves the preferences given; answers with all of them.
fn set_preferences(world: &mut World, p: &tools::SetPreferences) -> Result<Value, String> {
    use cadrs_core::preferences::{FrameStatsMode, GizmoStyle, GridStyle, IconStyle, OriginStyle};
    // All checked before any is set.
    fn code<T>(
        what: &str,
        v: &Option<String>,
        from: fn(&str) -> Option<T>,
        all: &[&str],
    ) -> Result<Option<T>, String> {
        v.as_deref()
            .map(|c| from(c).ok_or_else(|| format!("{what}: {c:?} is not one of {all:?}")))
            .transpose()
    }
    let grid = code(
        "grid",
        &p.grid,
        GridStyle::from_code,
        &["off", "crossed", "lines"],
    )?;
    let origin = code(
        "origin",
        &p.origin,
        OriginStyle::from_code,
        &["hidden", "dot", "axes"],
    )?;
    let frame_stats = code(
        "frame_stats",
        &p.frame_stats,
        FrameStatsMode::from_code,
        &["off", "fps", "details"],
    )?;
    let display_quality = code(
        "display_quality",
        &p.display_quality,
        cadrs_core::preferences::DisplayChoice::from_code,
        &["automatic", "draft", "low", "medium", "full"],
    )?;
    let gizmo = code(
        "gizmo",
        &p.gizmo,
        GizmoStyle::from_code,
        &["sphere-xyz", "onshape", "wire-cube"],
    )?;
    let icons = code(
        "icons",
        &p.icons,
        IconStyle::from_code,
        &["coloured", "mono"],
    )?;
    let touchpad_swipe = code(
        "touchpad_swipe",
        &p.touchpad_swipe,
        cadrs_core::preferences::TouchpadSwipe::from_code,
        &["rotate", "pan", "zoom"],
    )?;
    let scroll_device = code(
        "scroll_device",
        &p.scroll_device,
        cadrs_core::preferences::ScrollDevice::from_code,
        &["automatic", "wheel", "touchpad"],
    )?;
    if let Some(on) = p.vsync {
        crate::preferences_ui::set_vsync(world, on);
    }
    if let Some(s) = touchpad_swipe {
        crate::preferences_ui::set_touchpad_swipe(world, s);
    }
    if let Some(d) = scroll_device {
        crate::preferences_ui::set_scroll_device(world, d);
    }
    if let Some(g) = gizmo {
        crate::preferences_ui::set_gizmo(world, g);
    }
    if let Some(i) = icons {
        crate::preferences_ui::set_icons(world, i);
    }
    if let Some(g) = grid {
        crate::preferences_ui::set_grid(world, g);
    }
    if let Some(o) = origin {
        crate::preferences_ui::set_origin(world, o);
    }
    if let Some(c) = display_quality {
        crate::preferences_ui::set_display_quality(world, c);
    }
    if let Some(f) = frame_stats {
        crate::preferences_ui::set_frame_stats(world, f);
    }
    let prefs = world.resource::<LocalPreferences>().0;
    let mut v = serde_json::to_value(prefs).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() {
        // What the window does now: `CADRS_NO_VSYNC=1` turns vsync off for the run.
        let vsync_now = prefs.vsync && std::env::var_os("CADRS_NO_VSYNC").is_none();
        o.insert("vsync_in_force".into(), json!(vsync_now));
    }
    Ok(v)
}

/// Renames a part and/or sets its colour.
fn set_part(world: &mut World, p: &tools::SetPart) -> Result<Value, String> {
    let (element, features, props) = {
        let d = doc(world)?;
        let element = part_studio(d, p.part_studio.as_deref())?;
        let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
        (element, e.active_features(), e.part_props().to_vec())
    };
    let p = p.clone();
    after_build_mut(world, features, move |world, b| {
        let part = b
            .parts
            .iter()
            .find(|q| cadrs_core::parts::display_name(q, &props) == p.part || q.name == p.part)
            .ok_or_else(|| format!("no part named {:?}", p.part))?
            .id;
        let mut d = doc_mut(world)?;
        if let Some(rgb) = p.color {
            let appearance = cadrs_core::Appearance::rgb(rgb[0], rgb[1], rgb[2])
                .with_alpha(p.alpha.unwrap_or(255));
            if let Some(faces) = &p.faces {
                let faces = faces
                    .iter()
                    .map(|f| {
                        serde_json::from_value::<cadrs_core::FaceRef>(f.clone())
                            .map_err(|e| format!("a face is not a list_faces ref: {e}"))
                            .and_then(|f| {
                                (f.part == part)
                                    .then_some(f.face)
                                    .ok_or_else(|| format!("a face is not of {:?}", p.part))
                            })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                d.execute(&cadrs_core::commands::SetFaceAppearance {
                    element,
                    part,
                    faces,
                    appearance: Some(appearance),
                })
                .map_err(|e| e.to_string())?;
            } else {
                d.execute(&cadrs_core::commands::SetPartAppearance {
                    element,
                    parts: vec![part],
                    appearance: Some(appearance),
                })
                .map_err(|e| e.to_string())?;
            }
        }
        if let Some(hidden) = p.hidden {
            d.execute(&cadrs_core::commands::SetPartsHidden {
                element,
                parts: vec![part],
                hidden,
            })
            .map_err(|e| e.to_string())?;
        }
        if let Some(name) = &p.name {
            d.execute(&cadrs_core::commands::RenamePart {
                element,
                part,
                name: name.clone(),
            })
            .map_err(|e| e.to_string())?;
        }
        Ok(json!({ "part": p.name.as_ref().unwrap_or(&p.part), "id": part }))
    })
}

/// A Part Studio's features (the active one's, or the named one's).
fn studio_features(
    world: &World,
    studio: Option<&str>,
) -> Result<Vec<cadrs_core::Feature>, String> {
    let d = doc(world)?;
    let element = part_studio(d, studio)?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    Ok(e.active_features())
}

/// What the user has selected in the 3D view (issue #177): the document and tab, and each pick
/// in the order selected. In a Part Studio its faces, edges and vertices are found on the
/// rebuilt parts (the refs list_faces and list_edges give, with their geometry); a pick a
/// rebuild has since removed is stale. Reading it changes nothing.
fn get_selection(world: &mut World) -> Result<Value, String> {
    use crate::viewport::Pick;
    let picks: Vec<Pick> = world
        .get_resource::<crate::viewport::Selection>()
        .map(|s| s.0.clone())
        .unwrap_or_default();
    // Editing a sketch, the view's selection is set aside (the sketch has its own).
    let sketching = world
        .get_resource::<State<crate::sketch::PartStudioMode>>()
        .is_some_and(|m| *m.get() == crate::sketch::PartStudioMode::Sketching);
    let d = doc(world)?;
    let tab = d.active_element().ok_or("no tab is open")?;
    let mut head = json!({
        "document": d.doc.name,
        "tab": tab.name,
        "tab_kind": kind_label(&tab.kind),
        "mode": if sketching { "sketch" } else { "view" },
    });
    if sketching {
        head["note"] = json!("a sketch is being edited: what is selected in it isn't reported");
    }
    let feature_name = |f: FeatureId| tab.feature(f).map(|f| f.name.clone());
    // What doesn't need the parts: planes, features, sketch picks.
    let plain: Vec<Option<Value>> = picks
        .iter()
        .map(|p| match *p {
            Pick::Plane(k) => Some(json!({ "kind": "plane", "name": k.name() })),
            Pick::Origin => Some(json!({ "kind": "origin" })),
            Pick::OriginAxis(a) => Some(json!({
                "kind": "origin_axis",
                "axis": format!("{a:?}").to_lowercase(),
            })),
            Pick::Feature(f) => Some(json!({
                "kind": "feature", "name": feature_name(f), "id": f,
                "stale": feature_name(f).is_none(),
            })),
            // A sketch's picks carry its id (a hole's points and a revolve's axis name it).
            Pick::Region(f, i) => Some(json!({
                "kind": "sketch_region", "sketch": feature_name(f), "sketch_id": f, "index": i,
                "stale": feature_name(f).is_none(),
            })),
            Pick::SketchCurve(f, c) => Some(json!({
                "kind": "sketch_curve", "sketch": feature_name(f), "sketch_id": f, "curve": c,
                "stale": feature_name(f).is_none(),
            })),
            Pick::SketchPoint(f, q) => Some(json!({
                "kind": "sketch_point", "sketch": feature_name(f), "sketch_id": f, "point": q,
                "stale": feature_name(f).is_none(),
            })),
            Pick::Assembly => Some(json!({ "kind": "assembly" })),
            Pick::Instance(f, i, j) => Some(json!({
                "kind": "pattern_instance", "feature": feature_name(f), "feature_id": f,
                "index": [i, j], "stale": feature_name(f).is_none(),
            })),
            Pick::Face(..) | Pick::Edge(..) | Pick::Vertex(..) | Pick::Part(_) => None,
        })
        .collect();
    let studio = matches!(tab.kind, ElementKind::PartStudio { .. });
    if !studio || plain.iter().all(Option::is_some) {
        // Outside a Part Studio the parts are instances' (no refs to give): their ids.
        let items: Vec<Value> = picks
            .iter()
            .zip(plain)
            .map(|(p, v)| v.unwrap_or_else(|| json!({ "kind": pick_kind(p), "part": p.part() })))
            .collect();
        let mut out = head;
        out["selection"] = json!(items);
        return Ok(out);
    }
    // The parts the view shows: above the rollback bar, without suppressed features.
    let features = if tab.cam().is_some() {
        tab.active_part_features()
    } else {
        tab.active_features()
    };
    let props = tab.part_props().to_vec();
    after_build(world, features, move |b| {
        let items: Vec<Value> = picks
            .iter()
            .zip(plain)
            .map(|(p, v)| v.unwrap_or_else(|| part_pick(&b.parts, &props, p)))
            .collect();
        let mut out = head;
        out["selection"] = json!(items);
        Ok(out)
    })
}

/// A face, edge, vertex or part pick's kind.
fn pick_kind(p: &crate::viewport::Pick) -> &'static str {
    use crate::viewport::Pick;
    match p {
        Pick::Face(..) => "face",
        Pick::Edge(..) => "edge",
        Pick::Vertex(..) => "vertex",
        _ => "part",
    }
}

/// A face, edge, vertex or part pick on the rebuilt `parts`: as list_faces and list_edges give
/// it (the part by the name it shows, `props`), or stale, saying why.
fn part_pick(
    parts: &[cadrs_core::parts::Part],
    props: &[cadrs_core::PartProps],
    p: &crate::viewport::Pick,
) -> Value {
    use crate::viewport::Pick;
    let kind = pick_kind(p);
    let stale = |why: &str| json!({ "kind": kind, "part": p.part(), "stale": true, "why": why });
    let Some(part) = p.part().and_then(|id| parts.iter().find(|q| q.id == id)) else {
        return stale("the part is gone");
    };
    let shown = cadrs_core::parts::display_name(part, props);
    let mut v = match *p {
        Pick::Face(_, name) => {
            let Some(i) = part.solid.faces.iter().position(|f| f.name == name) else {
                return stale("the face is gone");
            };
            // A face with nothing to seed a ref (no surface point): named, without a ref.
            face_json(part, i).unwrap_or_else(|| json!({ "face": name, "ref": null }))
        }
        Pick::Edge(_, name) => {
            let Some(e) = part.solid.edges.iter().find(|e| e.name == name) else {
                return stale("the edge is gone");
            };
            edge_json(part, e).unwrap_or_else(|| json!({ "edge": name, "ref": null }))
        }
        Pick::Vertex(_, name) => {
            let Some(v) = part.solid.vertices.iter().find(|v| v.name == name) else {
                return stale("the vertex is gone");
            };
            json!({ "vertex": name, "position": v.point.map(round) })
        }
        _ => json!({ "id": part.id, "name": shown }),
    };
    v["kind"] = json!(kind);
    v["part"] = json!(shown);
    v
}

fn list_faces(world: &mut World, studio: Option<&str>) -> Result<Value, String> {
    let features = studio_features(world, studio)?;
    after_build(world, features, |b| Ok(faces_of(&b.parts)))
}

fn faces_of(parts: &[cadrs_core::parts::Part]) -> Value {
    let out: Vec<Value> = parts
        .iter()
        .flat_map(|p| (0..p.solid.faces.len()).filter_map(move |i| face_json(p, i)))
        .collect();
    json!({ "faces": out })
}

/// A face of a part as list_faces gives it: its ref, part and geometry.
fn face_json(p: &cadrs_core::parts::Part, i: usize) -> Option<Value> {
    let f = p.solid.faces.get(i)?;
    let seed = p.solid.face_point(i)?;
    let r = cadrs_core::FaceRef {
        part: p.id,
        face: f.name,
        seed,
    };
    let mut v = json!({ "ref": r, "part": p.name });
    if let Some(k) = &f.kind {
        v["surface"] = json!(format!("{k:?}"));
    }
    if let Some(a) = f.area {
        v["area"] = json!(round(a));
    }
    if let Some(c) = f.center {
        v["center"] = json!(c.map(round));
    }
    if let Some(pl) = &f.plane {
        v["normal"] = json!(cross(pl.u, pl.v).map(round));
    }
    if let Some((o, d)) = f.axis {
        v["axis"] = json!({ "point": o.map(round), "direction": d.map(round) });
    }
    if let Some(r) = f.radius {
        v["radius"] = json!(round(r));
    }
    if let Some(r) = f.fillet_radius {
        v["fillet_radius"] = json!(round(r));
    }
    Some(v)
}

fn list_edges(world: &mut World, studio: Option<&str>) -> Result<Value, String> {
    let features = studio_features(world, studio)?;
    after_build(world, features, |b| Ok(edges_of(&b.parts)))
}

/// Every vertex of the parts: its ref (a variable fillet's vertex), part and position.
fn list_vertices(world: &mut World, studio: Option<&str>) -> Result<Value, String> {
    let features = studio_features(world, studio)?;
    after_build(world, features, |b| {
        let out: Vec<Value> = b
            .parts
            .iter()
            .flat_map(|p| {
                p.solid.vertices.iter().map(move |v| {
                    let r = cadrs_core::document::VertexRef {
                        part: p.id,
                        vertex: v.name,
                        point: v.point,
                    };
                    json!({ "ref": r, "part": p.name, "point": v.point.map(round) })
                })
            })
            .collect();
        Ok(json!({ "vertices": out }))
    })
}

fn edges_of(parts: &[cadrs_core::parts::Part]) -> Value {
    let out: Vec<Value> = parts
        .iter()
        .flat_map(|p| p.solid.edges.iter().filter_map(move |e| edge_json(p, e)))
        .collect();
    json!({ "edges": out })
}

/// An edge of a part as list_edges gives it: its ref, part, ends, length and circle or line.
fn edge_json(p: &cadrs_core::parts::Part, e: &cadrs_core::solid::SolidEdge) -> Option<Value> {
    let (a, b) = (e.points.first()?, e.points.last()?);
    let r = cadrs_core::EdgeRef {
        part: p.id,
        edge: e.name,
        seed: e.midpoint(),
    };
    let len: f64 = e
        .points
        .windows(2)
        .map(|w| {
            ((w[1][0] - w[0][0]).powi(2)
                + (w[1][1] - w[0][1]).powi(2)
                + (w[1][2] - w[0][2]).powi(2))
            .sqrt()
        })
        .sum();
    let mut v = json!({ "ref": r, "part": p.name, "start": a.map(round), "end": b.map(round), "length": round(len) });
    if let Some(c) = &e.circle {
        v["circle"] = json!({ "center": c.center.map(round), "normal": c.normal.map(round), "radius": round(c.radius) });
    } else if e.points.len() == 2 {
        v["line"] = json!(true);
    }
    Some(v)
}

/// Imports a STEP file (or another CAD program's file, through cadmpeg) as a new stored document
/// (its parts flattened into a Part Studio) and opens it, as the documents page's Import files
/// does.
fn import_step(world: &mut World, path: &str) -> Result<Value, String> {
    use cadrs_core::import::{ImportAs, ImportFormat, ImportIds, imported_document};
    let path = std::path::Path::new(path);
    let format = ImportFormat::of_path(path)
        .filter(|f| f.kernel().is_some())
        .ok_or("only STEP, IGES, BREP, Parasolid and other CAD programs' files can be imported")?;
    let bytes = cadrs_fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Another CAD program's file: the STEP cadmpeg makes of it.
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let data = cadrs_core::import::readable(name, bytes)?;
    let plan = cadrs_core::rebuild::exchange::plan_import(format, data.clone())
        .wait()
        .ok_or("the kernel thread stopped")??;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let doc = imported_document(
        &plan,
        &file_name,
        data,
        ImportAs::PartStudio,
        ImportIds::fresh(),
    );
    let store = world.resource::<DocumentStore>().0.clone();
    let now = world.resource::<AppClock>().now();
    let user = world.resource::<UserProfile>().id.clone();
    let meta = DocumentMeta::new(&user, now);
    let id = doc.id;
    store
        .create(&doc, &meta)
        .map_err(|e| format!("cannot create the document: {e}"))?;
    crate::move_document::open_document(world, id);
    let mut d = doc_mut(world)?;
    d.fresh = true;
    if let Some(ps) = d
        .doc
        .elements
        .iter()
        .find(|e| matches!(e.kind, ElementKind::PartStudio { .. }))
        .map(|e| e.id)
    {
        d.set_active(ps);
    }
    describe(world)
}

/// Imports a SolidWorks part with its history as a new stored document and opens it.
fn import_solidworks(world: &mut World, path: &str) -> Result<Value, String> {
    let path = std::path::Path::new(path);
    let bytes = cadrs_fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let now = world.resource::<AppClock>().now();
    let user = world.resource::<UserProfile>().id.clone();
    let imported = if crate::solidworks_import::is_assembly(path) {
        let dir = path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default();
        let resolve = |name: &str| cadrs_solidworks::assembly::find_beside(&dir, name);
        cadrs_solidworks::assembly::import_assembly(&bytes, &file_name, &resolve, &user, now)?
    } else {
        cadrs_solidworks::import_part(&bytes, &file_name, &user, now)?
    };
    let report = imported.report.to_string();
    let store = world.resource::<DocumentStore>().0.clone();
    let id = imported.doc.id;
    store
        .create(&imported.doc, &imported.meta)
        .map_err(|e| format!("cannot create the document: {e}"))?;
    crate::move_document::open_document(world, id);
    let mut d = doc_mut(world)?;
    d.fresh = true;
    // The first tab: the assembly, or the part (its history when that builds it).
    if let Some(first) = d.doc.elements.first().map(|e| e.id) {
        d.set_active(first);
    }
    let mut extra = serde_json::Map::new();
    extra.insert("import_report".into(), Value::String(report));
    describe_with(world, extra)
}

fn export_step(world: &mut World, p: &tools::ExportStep) -> Result<Value, String> {
    let d = doc(world)?;
    let element = part_studio(d, p.part_studio.as_deref())?;
    let features = d
        .doc
        .element(element)
        .ok_or("the Part Studio is gone")?
        .active_features();
    let parts = cadrs_core::rebuild::build(&features).parts.clone();
    if parts.is_empty() {
        return Err("the Part Studio has no parts".into());
    }
    let request = cadrs_core::export::StepRequest {
        parts: parts.iter().map(|p| (p.id, p.name.clone())).collect(),
        y_up: false,
        individual: false,
    };
    let files = cadrs_core::rebuild::export_step(features, request).wait()?;
    let file = files.into_iter().next().ok_or("nothing was written")?;
    cadrs_fs::write(&p.path, &file.bytes).map_err(|e| format!("{}: {e}", p.path))?;
    Ok(
        json!({ "path": p.path, "bytes": file.bytes.len(), "parts": parts.iter().map(|p| p.name.clone()).collect::<Vec<_>>() }),
    )
}

/// Exports the active tab's parts (a Part Studio's, or an Assembly's instances where they are)
/// as the export dialog does, its format by the path's extension.
fn export_file(world: &mut World, p: &tools::ExportFile) -> Result<Value, String> {
    use crate::export_dialog::ExportSource;
    use cadrs_core::rebuild::exchange::{ExportRequest, ModelFormat};
    let path = std::path::Path::new(&p.path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = match ext.as_str() {
        "step" | "stp" => ModelFormat::Step,
        "igs" | "iges" => ModelFormat::Iges,
        "brep" => ModelFormat::Brep,
        "stl" => ModelFormat::Stl { binary: true },
        "obj" => ModelFormat::Obj,
        "glb" => ModelFormat::Glb,
        _ => {
            return Err(format!(
                "unknown format {ext:?}: .step, .igs, .brep, .stl, .obj or .glb"
            ));
        }
    };
    let d = doc(world)?;
    let e = d.active_element().ok_or("no tab is active")?;
    let (source, assembly) = match e.kind {
        ElementKind::PartStudio { .. } => (ExportSource::Parts(Vec::new()), false),
        ElementKind::Assembly => (ExportSource::Assembly(Vec::new()), true),
        _ => return Err(format!("{:?} is not a Part Studio or an Assembly", e.name)),
    };
    let name = e.name.clone();
    let items = crate::export_dialog::items(world, &source)?;
    if items.is_empty() {
        return Err(format!("{name:?} has nothing to export"));
    }
    let parts: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
    let mut req = ExportRequest::new(format, name, items);
    req.assembly = assembly && matches!(format, ModelFormat::Step | ModelFormat::Iges);
    let files = cadrs_core::rebuild::exchange::export_files(req)
        .wait()
        .ok_or("the kernel stopped")??;
    let file = files.into_iter().next().ok_or("nothing was written")?;
    cadrs_fs::write(path, &file.bytes).map_err(|e| format!("{}: {e}", p.path))?;
    Ok(json!({ "path": p.path, "bytes": file.bytes.len(), "parts": parts }))
}

pub(crate) fn extrude(world: &mut World, p: &tools::Extrude) -> Result<Value, String> {
    if p.depth.is_nan() || p.depth <= 0.0 {
        return Err("the depth must be positive (use flip to extrude the other way)".into());
    }
    let mut d = doc_mut(world)?;
    let element = part_studio(&d, p.part_studio.as_deref())?;
    let e = d.doc.element(element).ok_or("the Part Studio is gone")?;
    let sketch = e
        .features()
        .iter()
        .find(|f| f.name == p.sketch)
        .ok_or_else(|| format!("no feature named {:?}", p.sketch))?;
    let FeatureKind::Sketch(s) = &sketch.kind else {
        return Err(format!("{:?} is not a sketch", p.sketch));
    };
    let regions = cadrs_sketch::region::regions(&s.geometry);
    if regions.is_empty() {
        return Err(format!("{:?} has no closed regions", p.sketch));
    }
    let picked: Vec<usize> = match &p.regions {
        None => (0..regions.len()).collect(),
        Some(points) => points
            .iter()
            .map(|q| {
                cadrs_sketch::region::region_at(&regions, SVec2::new(q[0], q[1])).ok_or_else(|| {
                    format!("no region of {:?} contains [{}, {}]", p.sketch, q[0], q[1])
                })
            })
            .collect::<Result<_, _>>()?,
    };
    let refs = picked
        .iter()
        .map(|&i| cadrs_core::RegionRef::new(sketch.id, &regions[i]))
        .collect();
    let extrude = ExtrudeFeature {
        regions: refs,
        depth: p.depth,
        depth_expr: format!("{} mm", p.depth),
        op: match p.operation {
            Operation::New => BooleanOp::New,
            Operation::Add => BooleanOp::Add,
            Operation::Remove => BooleanOp::Remove,
            Operation::Intersect => BooleanOp::Intersect,
        },
        symmetric: p.symmetric,
        flip: p.flip,
        ..ExtrudeFeature::default()
    };
    let feature = FeatureId::new();
    d.execute(&AddExtrude {
        element,
        feature,
        extrude,
    })
    .map_err(|e| e.to_string())?;
    outcome(world, element, feature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::Feature;
    use cadrs_core::plane::{PlaneEntity, PlaneFeature};

    fn line(x: f64, y: f64) -> tools::PathSegment {
        tools::PathSegment::Line { to: [x, y] }
    }

    fn arc(to: [f64; 2], center: [f64; 2], ccw: bool) -> tools::PathSegment {
        tools::PathSegment::Arc { to, center, ccw }
    }

    fn hole(cx: f64, cy: f64, r: f64) -> SketchEntity {
        SketchEntity::Circle { cx, cy, r }
    }

    #[test]
    fn a_rounded_outline_with_holes_is_one_region() {
        // The bracket's base: 72 × 35, R12 at the front corners, two Ø12 holes 48 apart.
        let base = SketchEntity::Outline {
            start: [-24.0, 0.0],
            segments: vec![
                line(24.0, 0.0),
                arc([36.0, 12.0], [24.0, 12.0], true),
                line(36.0, 35.0),
                line(-36.0, 35.0),
                line(-36.0, 12.0),
                arc([-24.0, 0.0], [-24.0, 12.0], true),
            ],
        };
        let entities = [base, hole(24.0, 12.0, 6.0), hole(-24.0, 12.0, 6.0)];
        let ops = sketch_ops(&entities).unwrap();
        let mut s = Sketch::new();
        for op in &ops {
            op.apply(&mut s).unwrap();
        }
        let regions = cadrs_sketch::region::regions(&s);
        // Each hole circle is also a region of its own; the outline's region has both as holes.
        assert_eq!(regions.len(), 3);
        let base = regions
            .iter()
            .find(|r| r.holes.len() == 2)
            .expect("the outline with its holes");
        // 72 × 35, less two R12 corners (2 × (144 − 36π)), less two Ø12 holes (2 × 36π).
        assert!((base.area() - 2232.0).abs() < 0.01, "area {}", base.area());
        // Extrude takes the region at a point: the outline at (0, 17.5) keeps the holes, the hole at (24, 12) is the pin.
        let at = |x, y| {
            cadrs_sketch::region::region_at(&regions, SVec2::new(x, y))
                .map(|i| regions[i].holes.len())
        };
        assert_eq!(at(0.0, 17.5), Some(2));
        assert_eq!(at(24.0, 12.0), Some(0));
    }

    #[test]
    fn an_arc_must_end_on_its_circle_and_the_outline_must_close() {
        let off_circle = [line(10.0, 0.0), arc([0.0, 5.0], [0.0, 0.0], true)];
        assert!(outline_ops([10.0, 0.0], &off_circle).is_err());
        let open = [line(10.0, 0.0), line(10.0, 10.0)];
        assert!(outline_ops([0.0, 0.0], &open).is_err());
    }

    /// A sketch feature on `plane` with `entities`, and its id.
    fn sketch(
        features: &mut Vec<Feature>,
        name: &str,
        plane: PlaneRef,
        entities: &[SketchEntity],
    ) -> FeatureId {
        let mut geometry = Sketch::new();
        for op in sketch_ops(entities).unwrap() {
            op.apply(&mut geometry).unwrap();
        }
        let id = FeatureId::new();
        let kind = FeatureKind::Sketch(cadrs_core::document::SketchFeature {
            plane: Some(plane),
            disable_imprinting: false,
            geometry,
        });
        features.push(Feature::new(id, name, kind));
        id
    }

    /// An extrude of the sketch region at `point` (the loop's point, not a hole's).
    fn extrude(
        features: &mut Vec<Feature>,
        sketch_id: FeatureId,
        point: [f64; 2],
        depth: f64,
        op: BooleanOp,
        flip: bool,
        symmetric: bool,
    ) {
        let geometry = match &features.iter().find(|f| f.id == sketch_id).unwrap().kind {
            FeatureKind::Sketch(s) => s.geometry.clone(),
            _ => unreachable!(),
        };
        let regions = cadrs_sketch::region::regions(&geometry);
        let i = cadrs_sketch::region::region_at(&regions, SVec2::new(point[0], point[1]))
            .expect("no region at the point");
        let feature = ExtrudeFeature {
            regions: vec![cadrs_core::RegionRef::new(sketch_id, &regions[i])],
            depth,
            depth_expr: format!("{depth} mm"),
            op,
            symmetric,
            flip,
            ..ExtrudeFeature::default()
        };
        features.push(Feature::new(
            FeatureId::new(),
            "Extrude",
            FeatureKind::Extrude(feature),
        ));
    }

    /// A Plane offset from the Front plane (as the add_feature call would make it).
    fn plane_from_front(features: &mut Vec<Feature>, offset: f64) -> PlaneRef {
        let plane = PlaneFeature {
            entities: vec![PlaneEntity::Plane(PlaneRef::Front)],
            offset,
            offset_expr: format!("{offset} mm"),
            flip: true,
            ..PlaneFeature::default()
        };
        let id = FeatureId::new();
        features.push(Feature::new(id, "Plane", FeatureKind::Plane(plane)));
        cadrs_core::parts::plane_feature_ref(features, id).expect("the plane")
    }

    /// The bracket: a base in two layers, an upright (its lower part 8 deep, the boss at its top
    /// 13 deep), and a 60° gusset. Sketch coordinates are as the sketch's plane gives them.
    #[test]
    fn the_bracket_rebuilds_to_its_drawing() {
        let rounded_base = |back: f64| SketchEntity::Outline {
            start: [-24.0, 0.0],
            segments: vec![
                line(24.0, 0.0),
                arc([36.0, 12.0], [24.0, 12.0], true),
                line(36.0, back),
                line(-36.0, back),
                line(-36.0, 12.0),
                arc([-24.0, 0.0], [-24.0, 12.0], true),
            ],
        };
        let mut f = Vec::new();

        // Base: the full 72 × 35 footprint 6 thick, then the 72 × 30 part 10 high.
        let base_low = sketch(
            &mut f,
            "Sketch 1",
            PlaneRef::Top,
            &[
                rounded_base(35.0),
                hole(24.0, 12.0, 6.0),
                hole(-24.0, 12.0, 6.0),
            ],
        );
        extrude(
            &mut f,
            base_low,
            [0.0, 17.5],
            6.0,
            BooleanOp::New,
            false,
            false,
        );
        let base_high = sketch(
            &mut f,
            "Sketch 2",
            PlaneRef::Top,
            &[
                rounded_base(30.0),
                hole(24.0, 12.0, 6.0),
                hole(-24.0, 12.0, 6.0),
            ],
        );
        extrude(
            &mut f,
            base_high,
            [0.0, 15.0],
            10.0,
            BooleanOp::Add,
            false,
            false,
        );

        // Upright, 22 mm from the front (its face), 8 deep toward the back.
        let face = plane_from_front(&mut f, 22.0);
        let upright = [
            SketchEntity::Outline {
                start: [-30.0, 10.0],
                segments: vec![
                    arc([-15.0, 25.0], [-30.0, 25.0], true),
                    line(-15.0, 60.0),
                    arc([15.0, 60.0], [0.0, 60.0], false),
                    line(15.0, 25.0),
                    arc([30.0, 10.0], [30.0, 25.0], true),
                    line(-30.0, 10.0),
                ],
            },
            hole(0.0, 60.0, 6.0),
        ];
        let upright_id = sketch(&mut f, "Sketch 3", face, &upright);
        extrude(
            &mut f,
            upright_id,
            [0.0, 30.0],
            8.0,
            BooleanOp::Add,
            true,
            false,
        );

        // Boss: the top 13 deep, 5 more toward the back.
        let back = plane_from_front(&mut f, 30.0);
        let boss = [
            SketchEntity::Outline {
                start: [-15.0, 45.0],
                segments: vec![
                    line(15.0, 45.0),
                    line(15.0, 60.0),
                    arc([-15.0, 60.0], [0.0, 60.0], true),
                    line(-15.0, 45.0),
                ],
            },
            hole(0.0, 60.0, 6.0),
        ];
        let boss_id = sketch(&mut f, "Sketch 4", back, &boss);
        extrude(
            &mut f,
            boss_id,
            [0.0, 50.0],
            5.0,
            BooleanOp::Add,
            true,
            false,
        );

        // Gusset: 10 wide, from the front edge up the 60° slope to the upright.
        let gusset = [SketchEntity::Polygon {
            points: vec![[0.0, 10.0], [22.0, 10.0], [22.0, 48.0]],
        }];
        let gusset_id = sketch(&mut f, "Sketch 5", PlaneRef::Right, &gusset);
        extrude(
            &mut f,
            gusset_id,
            [15.0, 25.0],
            10.0,
            BooleanOp::Add,
            false,
            true,
        );

        let build = cadrs_core::rebuild::build(&f);
        assert!(
            build.errors.is_empty(),
            "rebuild errors: {:?}",
            build.errors
        );
        assert_eq!(build.parts.len(), 1);
        let part = &build.parts[0];
        let (lo, hi) = part.solid.bounds().expect("bounds");
        for (got, want) in lo
            .iter()
            .chain(hi.iter())
            .zip([-36.0, 0.0, 0.0, 36.0, 35.0, 75.0])
        {
            assert!((got - want).abs() < 1e-3, "bounds {lo:?} {hi:?}");
        }
        // Base 2232 × 6 + 1872 × 4, upright 1836.9 × 8, boss 690.3 × 5, gusset 418 × 10.
        let volume = part.mass.as_ref().expect("mass").volume;
        assert!((volume - 43206.8).abs() < 5.0, "volume {volume}");
    }

    /// get_selection (issue #177): the picks in order, faces and edges with the refs list_faces
    /// and list_edges give (which a fillet then takes), a removed face stale, and nothing
    /// selected an empty list.
    #[test]
    fn the_selection_comes_back_with_refs_features_take() {
        use crate::viewport::{Pick, PlaneKind, Selection};
        let mut world = World::new();
        world.insert_resource(ActiveDocument::new(Document::new("Doc")));
        fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
            serde_json::from_value(v).unwrap()
        }
        let sketch = add_sketch(
            &mut world,
            &p(json!({ "plane": "Top", "entities": [
                { "type": "rectangle", "x0": 0, "y0": 0, "x1": 10, "y1": 10 },
            ] })),
        )
        .unwrap();
        super::extrude(
            &mut world,
            &p(json!({ "sketch": sketch["sketch"], "depth": 5 })),
        )
        .unwrap();
        let v = get_selection(&mut world).unwrap();
        assert_eq!(v["selection"], json!([]));
        assert_eq!(v["tab"], "Part Studio 1");

        let b = cadrs_core::rebuild::build(&studio_features(&world, None).unwrap());
        let part = &b.parts[0];
        let (face, edge) = (part.solid.faces[0].name, part.solid.edges[0].name);
        // A part no rebuild makes any more (its feature deleted, say).
        let gone = cadrs_core::PartId::new(FeatureId::new(), 0);
        world.insert_resource(Selection(vec![
            Pick::Face(part.id, face),
            Pick::Edge(part.id, edge),
            Pick::Plane(PlaneKind::Top),
            Pick::Part(part.id),
            Pick::Face(gone, face),
        ]));
        let v = get_selection(&mut world).unwrap();
        let sel = v["selection"].as_array().unwrap();
        assert_eq!(sel.len(), 5);
        assert_eq!(sel[0]["kind"], "face");
        let faces = list_faces(&mut world, None).unwrap();
        assert!(
            faces["faces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["ref"] == sel[0]["ref"])
        );
        assert!(sel[0]["normal"].is_array() || sel[0]["axis"].is_object());
        assert_eq!(sel[1]["kind"], "edge");
        let edges = list_edges(&mut world, None).unwrap();
        assert!(
            edges["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["ref"] == sel[1]["ref"])
        );
        assert_eq!(sel[2], json!({ "kind": "plane", "name": "Top" }));
        assert_eq!(
            (&sel[3]["kind"], &sel[3]["name"]),
            (&json!("part"), &json!(part.name))
        );
        assert_eq!(sel[4]["stale"], true);
        assert_eq!(sel[4]["why"], "the part is gone");
        assert_eq!(v["mode"], "view");
        // Reading it changed nothing.
        assert_eq!(world.resource::<Selection>().0.len(), 5);

        // The selected edge's ref is what a fillet takes.
        add_feature(
            &mut world,
            &p(json!({ "type": "fillet", "params": {
                "entities": [{ "Edge": sel[1]["ref"] }], "size": 1.0, "size_expr": "1 mm",
            } })),
        )
        .unwrap();
        let b = cadrs_core::rebuild::build(&studio_features(&world, None).unwrap());
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.parts.len(), 1);
    }

    /// insert_instance puts a whole Part Studio (rigid) or one part into the assembly, get_assembly
    /// lists them, and delete_tab refuses a tab an assembly uses.
    #[test]
    fn studios_and_parts_go_into_an_assembly() {
        let mut world = World::new();
        world.insert_resource(ActiveDocument::new(Document::new("Doc")));
        fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
            serde_json::from_value(v).unwrap()
        }
        let sketch = add_sketch(
            &mut world,
            &p(json!({ "plane": "Top", "entities": [
            { "type": "rectangle", "x0": 0, "y0": 0, "x1": 10, "y1": 10 },
            { "type": "rectangle", "x0": 20, "y0": 0, "x1": 30, "y1": 10 },
        ] })),
        )
        .unwrap();
        super::extrude(
            &mut world,
            &p(json!({ "sketch": sketch["sketch"], "depth": 5 })),
        )
        .unwrap();

        let asm = insert_instance(
            &mut world,
            &p(json!({ "assembly": "Assembly 1", "part_studio": "Part Studio 1", "fixed": true })),
        )
        .unwrap();
        assert_eq!(asm["instances"][0]["kind"], "Part Studio (rigid)");
        assert_eq!(asm["instances"][0]["parts"], 2);
        assert_eq!(asm["instances"][0]["fixed"], true);
        let asm = insert_instance(&mut world, &p(json!({ "assembly": "Assembly 1", "part_studio": "Part Studio 1", "part": "Part 2", "translation": [0, 0, 50] }))).unwrap();
        assert_eq!(asm["instances"][1]["name"], "Part 2 <1>");
        assert_eq!(
            asm["instances"][1]["translation_mm"],
            json!([0.0, 0.0, 50.0])
        );
        let e = insert_instance(&mut world, &p(json!({ "assembly": "Assembly 1", "part_studio": "Part Studio 1", "part": "Part 9" }))).unwrap_err();
        assert!(e.contains("Part 1, Part 2"), "{e}");
        assert!(
            insert_instance(
                &mut world,
                &p(json!({ "assembly": "Part Studio 1", "part_studio": "Part Studio 1" }))
            )
            .is_err()
        );
        let listed = run(
            &mut world,
            &Call::GetAssembly(p(json!({ "assembly": "Assembly 1" }))),
        )
        .unwrap();
        assert_eq!(listed["instances"].as_array().unwrap().len(), 2);

        let e = delete_tab(&mut world, "Part Studio 1").unwrap_err();
        assert!(e.contains("Assembly 1"), "{e}");
        let doc = delete_tab(&mut world, "Assembly 1").unwrap();
        assert_eq!(doc["tabs"].as_array().unwrap().len(), 1);
        assert!(
            delete_tab(&mut world, "Part Studio 1").is_err(),
            "the last tab stays"
        );

        // A new, empty assembly; the Part Studio stays active.
        let site = run(&mut world, &Call::AddAssembly(p(json!({ "name": "Site" })))).unwrap();
        assert_eq!(site["instances"].as_array().unwrap().len(), 0);
        let asm = insert_instance(
            &mut world,
            &p(json!({ "assembly": "Site", "part_studio": "Part Studio 1" })),
        )
        .unwrap();
        assert_eq!(asm["instances"].as_array().unwrap().len(), 1);
    }

    /// The configuration tools on the merged model: a Value input and a Checkbox wired with
    /// connect_parameter (as the node view's wires), a List whose column configures a field
    /// (as the Configuration panel's table), the configuration shown picked, the node graph's
    /// wires, and assembly instances in two configurations of one Part Studio.
    #[test]
    fn configurations_through_the_tools() {
        let mut world = World::new();
        world.insert_resource(ActiveDocument::new(Document::new("Doc")));
        world.insert_resource(crate::WorkspaceUnits::default());
        fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
            serde_json::from_value(v).unwrap()
        }
        // The Part Studio's parts' volume as it shows them.
        fn volume(world: &World) -> f64 {
            let d = &world.resource::<ActiveDocument>().doc;
            cadrs_core::rebuild::build(&d.elements[0].active_features())
                .parts
                .iter()
                .map(|q| q.mass.as_ref().unwrap().volume)
                .sum()
        }
        let sketch = add_sketch(
            &mut world,
            &p(json!({ "plane": "Top", "entities": [
            { "type": "rectangle", "x0": 0, "y0": 0, "x1": 10, "y1": 10 },
        ] })),
        )
        .unwrap();
        super::extrude(
            &mut world,
            &p(json!({ "sketch": sketch["sketch"], "depth": 5 })),
        )
        .unwrap();
        let c = crate::mcp_config::set_configuration(
            &mut world,
            &p(json!({ "inputs": [
                { "name": "height", "kind": "Length", "default": 5 },
                { "name": "on", "kind": "Checkbox", "default": true },
            ] })),
        )
        .unwrap();
        assert_eq!(c["inputs"][0]["variable"], "#height");
        // A Value wired into Depth, set per configuration.
        let c = connect_parameter(
            &mut world,
            &p(json!({ "feature": "Extrude 1", "field": "Depth", "expr": "height" })),
        )
        .unwrap();
        assert_eq!(c["parts"][0]["volume_mm3"], 500.0);
        crate::mcp_config::set_active_configuration(
            &mut world,
            &p(json!({ "values": { "height": 20 } })),
        )
        .unwrap();
        assert!((volume(&world) - 2000.0).abs() < 1e-6);
        // A Checkbox wired into Bypass: unchecked, no extrude.
        connect_parameter(
            &mut world,
            &p(json!({ "feature": "Extrude 1", "field": "Bypass", "expr": "#on" })),
        )
        .unwrap();
        crate::mcp_config::set_active_configuration(
            &mut world,
            &p(json!({ "values": { "on": false } })),
        )
        .unwrap();
        assert_eq!(volume(&world), 0.0);
        // The node graph: the sketch into the extrude, the inputs (a node each) into its Depth
        // and Bypass.
        let g = get_node_graph(&mut world, &p(json!({}))).unwrap();
        let wire = |g: &Value, from: &str, socket: &str, to: &str, to_socket: &str| {
            g["wires"].as_array().unwrap().iter().any(|w| {
                w["from"]["node"] == from
                    && w["from"]["socket"] == socket
                    && w["to"]["node"] == to
                    && w["to"]["socket"] == to_socket
            })
        };
        assert!(
            wire(&g, "Sketch 1", "geometry out", "Extrude 1", "geometry in"),
            "{g}"
        );
        assert!(wire(&g, "height", "height", "Extrude 1", "Depth"), "{g}");
        assert!(wire(&g, "on", "on", "Extrude 1", "bypass"), "{g}");
        assert!(
            connect_parameter(
                &mut world,
                &p(json!({ "feature": "Extrude 1", "field": "Width", "expr": "#height" }))
            )
            .is_err()
        );
        // A List whose column configures Depth: Thin is 5, Thick twice #height.
        crate::mcp_config::set_configuration(
            &mut world,
            &p(json!({
                "inputs": [
                    { "name": "height", "kind": "Length", "default": 5 },
                    { "name": "on", "kind": "Checkbox", "default": true },
                    { "name": "Size", "kind": "List", "rows": ["Thin", "Thick"], "parameters": [
                        { "parameter": "Extrude 1 · Depth", "values": ["5 mm", "#height * 2"], "name": "depth" },
                    ] },
                ],
                "active": { "on": true, "Size": "Thin" },
            })),
        )
        .unwrap();
        let depth = |world: &World| {
            let d = &world.resource::<ActiveDocument>().doc;
            d.elements[0].features()[1]
                .extrude()
                .unwrap()
                .depth_expr
                .clone()
        };
        assert_eq!(depth(&world), "#depth");
        assert!((volume(&world) - 500.0).abs() < 1e-6);
        crate::mcp_config::set_active_configuration(
            &mut world,
            &p(json!({ "values": { "Size": "Thick", "height": 20 } })),
        )
        .unwrap();
        assert!((volume(&world) - 4000.0).abs() < 1e-6);
        let g = get_node_graph(&mut world, &p(json!({}))).unwrap();
        assert!(wire(&g, "Size", "depth", "Extrude 1", "Depth"), "{g}");
        // An instance in each configuration of the List.
        for size in ["Thin", "Thick"] {
            insert_instance(
                &mut world,
                &p(json!({ "assembly": "Assembly 1", "part_studio": "Part Studio 1", "part": "Part 1",
                    "configuration": { "Size": size } })),
            )
            .unwrap();
        }
        let asm = run(
            &mut world,
            &Call::GetAssembly(p(json!({ "assembly": "Assembly 1" }))),
        )
        .unwrap();
        let shows: Vec<String> = asm["instances"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["configuration"]["shows"].as_str().unwrap().to_string())
            .collect();
        assert!(
            shows[0].contains("Thin") && shows[1].contains("Thick"),
            "{shows:?}"
        );
        assert_eq!(asm["instances"][0]["source"], "Part Studio 1");
        let d = &world.resource::<ActiveDocument>().doc;
        let vols: Vec<f64> = d.elements[1]
            .assembly
            .instances
            .iter()
            .map(|i| {
                let b = cadrs_core::rebuild::build(
                    &d.element(i.source.element()).unwrap().active_features(),
                );
                b.parts[0].mass.as_ref().unwrap().volume
            })
            .collect();
        // Thin: 5 mm; Thick: twice #height, which the instance has as the studio shows it (20).
        assert!(
            (vols[0] - 500.0).abs() < 1e-6 && (vols[1] - 4000.0).abs() < 1e-6,
            "{vols:?}"
        );
    }

    /// Ground sections 5 m apart (three lines and the ground as one spline), lofted pair by pair:
    /// each loft is the slab between its two sections, its volume their mean area × 5 m.
    #[test]
    fn ground_sections_loft_without_twisting() {
        let sections: &[(f64, &[[f64; 2]])] = &[
            (
                15000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 250.0],
                    [-12000.0, 448.0],
                    [-10000.0, 255.0],
                    [-8000.0, -44.0],
                    [-6000.0, -362.0],
                    [-4000.0, -730.0],
                    [-2000.0, -1058.0],
                    [0.0, -1353.0],
                    [2000.0, -1604.0],
                    [4000.0, -1899.0],
                    [6000.0, -2231.0],
                    [8000.0, -2751.0],
                    [10000.0, -3196.0],
                    [12000.0, -3643.0],
                    [14000.0, -4108.0],
                    [16000.0, -4490.0],
                    [18000.0, -4859.0],
                    [20000.0, -5271.0],
                    [22000.0, -5696.0],
                    [24000.0, -6048.0],
                    [26000.0, -6390.0],
                    [28000.0, -6732.0],
                    [30000.0, -7090.0],
                    [32000.0, -7453.0],
                    [34000.0, -7841.0],
                    [36000.0, -8318.0],
                    [38000.0, -8674.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                10000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 650.0],
                    [-12000.0, 455.0],
                    [-10000.0, 260.0],
                    [-8000.0, 33.0],
                    [-6000.0, -195.0],
                    [-4000.0, -468.0],
                    [-2000.0, -753.0],
                    [0.0, -1027.0],
                    [2000.0, -1277.0],
                    [4000.0, -1494.0],
                    [6000.0, -1711.0],
                    [8000.0, -2038.0],
                    [10000.0, -2518.0],
                    [12000.0, -2970.0],
                    [14000.0, -3489.0],
                    [16000.0, -4029.0],
                    [18000.0, -4486.0],
                    [20000.0, -4925.0],
                    [22000.0, -5371.0],
                    [24000.0, -5808.0],
                    [26000.0, -6177.0],
                    [28000.0, -6561.0],
                    [30000.0, -6913.0],
                    [32000.0, -7273.0],
                    [34000.0, -7661.0],
                    [36000.0, -8121.0],
                    [38000.0, -8499.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                5000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 604.0],
                    [-12000.0, 432.0],
                    [-10000.0, 259.0],
                    [-8000.0, 57.0],
                    [-6000.0, -146.0],
                    [-4000.0, -363.0],
                    [-2000.0, -591.0],
                    [0.0, -816.0],
                    [2000.0, -1043.0],
                    [4000.0, -1267.0],
                    [6000.0, -1483.0],
                    [8000.0, -1700.0],
                    [10000.0, -2177.0],
                    [12000.0, -2250.0],
                    [14000.0, -2640.0],
                    [16000.0, -3308.0],
                    [18000.0, -4010.0],
                    [20000.0, -4612.0],
                    [22000.0, -5110.0],
                    [24000.0, -5588.0],
                    [26000.0, -6011.0],
                    [28000.0, -6391.0],
                    [30000.0, -6745.0],
                    [32000.0, -7116.0],
                    [34000.0, -7507.0],
                    [36000.0, -7924.0],
                    [38000.0, -8356.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                0.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 532.0],
                    [-12000.0, 372.0],
                    [-10000.0, 203.0],
                    [-8000.0, 9.0],
                    [-6000.0, -181.0],
                    [-4000.0, -381.0],
                    [-2000.0, -584.0],
                    [0.0, -797.0],
                    [2000.0, -1027.0],
                    [4000.0, -1239.0],
                    [6000.0, -1451.0],
                    [8000.0, -1663.0],
                    [10000.0, -1881.0],
                    [12000.0, -2084.0],
                    [14000.0, -2232.0],
                    [16000.0, -2958.0],
                    [18000.0, -3510.0],
                    [20000.0, -4021.0],
                    [22000.0, -4737.0],
                    [24000.0, -5167.0],
                    [26000.0, -5370.0],
                    [28000.0, -6156.0],
                    [30000.0, -6571.0],
                    [32000.0, -6977.0],
                    [34000.0, -7389.0],
                    [36000.0, -7819.0],
                    [38000.0, -8231.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                -5000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 445.0],
                    [-12000.0, 277.0],
                    [-10000.0, 77.0],
                    [-8000.0, -126.0],
                    [-6000.0, -327.0],
                    [-4000.0, -534.0],
                    [-2000.0, -735.0],
                    [0.0, -960.0],
                    [2000.0, -1169.0],
                    [4000.0, -1378.0],
                    [6000.0, -1586.0],
                    [8000.0, -1795.0],
                    [10000.0, -2004.0],
                    [12000.0, -2213.0],
                    [14000.0, -2423.0],
                    [16000.0, -3209.0],
                    [18000.0, -3439.0],
                    [20000.0, -3640.0],
                    [22000.0, -4057.0],
                    [24000.0, -4827.0],
                    [26000.0, -5345.0],
                    [28000.0, -5853.0],
                    [30000.0, -6303.0],
                    [32000.0, -6745.0],
                    [34000.0, -7208.0],
                    [36000.0, -7661.0],
                    [38000.0, -8083.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                -10000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 342.0],
                    [-12000.0, 138.0],
                    [-10000.0, -102.0],
                    [-8000.0, -324.0],
                    [-6000.0, -483.0],
                    [-4000.0, -642.0],
                    [-2000.0, -801.0],
                    [0.0, -1037.0],
                    [2000.0, -1347.0],
                    [4000.0, -1657.0],
                    [6000.0, -1895.0],
                    [8000.0, -2104.0],
                    [10000.0, -2313.0],
                    [12000.0, -2522.0],
                    [14000.0, -2731.0],
                    [16000.0, -2984.0],
                    [18000.0, -3490.0],
                    [20000.0, -3623.0],
                    [22000.0, -3826.0],
                    [24000.0, -4245.0],
                    [26000.0, -4992.0],
                    [28000.0, -5511.0],
                    [30000.0, -6017.0],
                    [32000.0, -6496.0],
                    [34000.0, -6972.0],
                    [36000.0, -7457.0],
                    [38000.0, -7918.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                -15000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, 92.0],
                    [-12000.0, -135.0],
                    [-10000.0, -357.0],
                    [-8000.0, -470.0],
                    [-6000.0, -549.0],
                    [-4000.0, -708.0],
                    [-2000.0, -867.0],
                    [0.0, -1053.0],
                    [2000.0, -1363.0],
                    [4000.0, -1674.0],
                    [6000.0, -1984.0],
                    [8000.0, -2294.0],
                    [10000.0, -2605.0],
                    [12000.0, -2830.0],
                    [14000.0, -3039.0],
                    [16000.0, -3248.0],
                    [18000.0, -3563.0],
                    [20000.0, -3735.0],
                    [22000.0, -3993.0],
                    [24000.0, -4298.0],
                    [26000.0, -4678.0],
                    [28000.0, -5180.0],
                    [30000.0, -5709.0],
                    [32000.0, -6257.0],
                    [34000.0, -6713.0],
                    [36000.0, -7254.0],
                    [38000.0, -7751.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                -20000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, -187.0],
                    [-12000.0, -408.0],
                    [-10000.0, -618.0],
                    [-8000.0, -741.0],
                    [-6000.0, -785.0],
                    [-4000.0, -830.0],
                    [-2000.0, -933.0],
                    [0.0, -1092.0],
                    [2000.0, -1380.0],
                    [4000.0, -1690.0],
                    [6000.0, -2000.0],
                    [8000.0, -2310.0],
                    [10000.0, -2621.0],
                    [12000.0, -2931.0],
                    [14000.0, -3241.0],
                    [16000.0, -3552.0],
                    [18000.0, -3767.0],
                    [20000.0, -3999.0],
                    [22000.0, -4234.0],
                    [24000.0, -4550.0],
                    [26000.0, -4846.0],
                    [28000.0, -5193.0],
                    [30000.0, -5574.0],
                    [32000.0, -5950.0],
                    [34000.0, -6501.0],
                    [36000.0, -7078.0],
                    [38000.0, -7601.0],
                    [40000.0, -8500.0],
                ],
            ),
            (
                -25000.0,
                &[
                    [-16000.0, 600.0],
                    [-14000.0, -250.0],
                    [-12000.0, -679.0],
                    [-10000.0, -803.0],
                    [-8000.0, -881.0],
                    [-6000.0, -959.0],
                    [-4000.0, -1037.0],
                    [-2000.0, -1117.0],
                    [0.0, -1190.0],
                    [2000.0, -1396.0],
                    [4000.0, -1722.0],
                    [6000.0, -2086.0],
                    [8000.0, -2454.0],
                    [10000.0, -2822.0],
                    [12000.0, -3191.0],
                    [14000.0, -3560.0],
                    [16000.0, -3859.0],
                    [18000.0, -4086.0],
                    [20000.0, -4331.0],
                    [22000.0, -4633.0],
                    [24000.0, -4899.0],
                    [26000.0, -5144.0],
                    [28000.0, -5390.0],
                    [30000.0, -5653.0],
                    [32000.0, -5976.0],
                    [34000.0, -6361.0],
                    [36000.0, -6877.0],
                    [38000.0, -7406.0],
                    [40000.0, -8500.0],
                ],
            ),
        ];
        let mut f = Vec::new();
        let mut ids = Vec::new();
        let mut areas = Vec::new();
        for (y, top) in sections {
            let plane = if *y == 0.0 {
                PlaneRef::Front
            } else {
                plane_from_front(&mut f, -*y)
            };
            let (l, r) = (top[0], top[top.len() - 1]);
            let mut geometry = Sketch::new();
            let mut ops = sketch_ops(&[
                SketchEntity::Line {
                    x0: l[0],
                    y0: l[1],
                    x1: l[0],
                    y1: -16000.0,
                },
                SketchEntity::Line {
                    x0: l[0],
                    y0: -16000.0,
                    x1: r[0],
                    y1: -16000.0,
                },
                SketchEntity::Line {
                    x0: r[0],
                    y0: -16000.0,
                    x1: r[0],
                    y1: r[1],
                },
            ])
            .unwrap();
            ops.push(SketchOp::AddSpline {
                points: top.iter().map(|p| SVec2::new(p[0], p[1])).collect(),
                periodic: false,
                start_tangent: None,
                end_tangent: None,
                construction: false,
            });
            for op in ops {
                op.apply(&mut geometry).unwrap();
            }
            let regions = cadrs_sketch::region::regions(&geometry);
            assert_eq!(regions.len(), 1);
            areas.push(regions[0].area());
            let id = FeatureId::new();
            let kind = FeatureKind::Sketch(cadrs_core::document::SketchFeature {
                plane: Some(plane),
                disable_imprinting: false,
                geometry,
            });
            f.push(Feature::new(id, "Section", kind));
            ids.push(id);
        }
        let mut bad = Vec::new();
        for i in 0..ids.len() - 1 {
            let mut g = f.clone();
            let loft = cadrs_core::advanced::LoftFeature {
                profiles: vec![
                    cadrs_core::advanced::LoftProfile::Sketch(ids[i]),
                    cadrs_core::advanced::LoftProfile::Sketch(ids[i + 1]),
                ],
                ..Default::default()
            };
            g.push(Feature::new(
                FeatureId::new(),
                "Loft",
                FeatureKind::Loft(loft),
            ));
            let build = cadrs_core::rebuild::build(&g);
            let volume = build
                .parts
                .first()
                .and_then(|p| p.mass.as_ref())
                .map(|m| m.volume)
                .unwrap_or(0.0);
            let want = (areas[i] + areas[i + 1]) / 2.0 * 5000.0;
            eprintln!(
                "loft {i}->{}: {volume:.4e} want {want:.4e} errors {:?}",
                i + 1,
                build.errors
            );
            if (volume / want - 1.0).abs() > 0.01 {
                bad.push(i);
            }
        }
        assert!(bad.is_empty(), "twisted lofts: {bad:?}");
        // All nine in one loft: the same ground, smooth across the sections.
        let mut g = f.clone();
        let loft = cadrs_core::advanced::LoftFeature {
            profiles: ids
                .iter()
                .map(|id| cadrs_core::advanced::LoftProfile::Sketch(*id))
                .collect(),
            ..Default::default()
        };
        g.push(Feature::new(
            FeatureId::new(),
            "Loft",
            FeatureKind::Loft(loft),
        ));
        let t = std::time::Instant::now();
        let build = cadrs_core::rebuild::build(&g);
        let volume = build
            .parts
            .first()
            .and_then(|p| p.mass.as_ref())
            .map(|m| m.volume)
            .unwrap_or(0.0);
        let want: f64 = (0..ids.len() - 1)
            .map(|i| (areas[i] + areas[i + 1]) / 2.0 * 5000.0)
            .sum();
        eprintln!(
            "loft all: {volume:.4e} want {want:.4e} in {:?} errors {:?}",
            t.elapsed(),
            build.errors
        );
        assert!(
            (volume / want - 1.0).abs() < 0.01,
            "the nine-section loft: {volume} against {want}"
        );
    }

    #[test]
    fn a_plane_offset_from_front_takes_json_params() {
        // The upright's front face: 22 mm from the Front plane, on the side it faces away from.
        let params = json!({ "entities": [{ "Plane": "Front" }], "offset": 22.0, "offset_expr": "22 mm", "flip": true });
        let FeatureKind::Plane(p) = patched(&template("plane").unwrap(), &params).unwrap() else {
            panic!("not a plane")
        };
        assert_eq!(p.kind, cadrs_core::plane::PlaneType::Offset);
        assert_eq!(
            p.entities,
            vec![cadrs_core::plane::PlaneEntity::Plane(PlaneRef::Front)]
        );
        assert_eq!(p.offset, 22.0);
        assert!(p.flip);
    }

    #[test]
    fn sketch_ids_are_the_ids_the_sketch_serializes_with() {
        let mut s = Sketch::new();
        SketchOp::AddCircle {
            center: SVec2::new(0.0, 0.0),
            radius: 5.0,
            construction: false,
        }
        .apply(&mut s)
        .unwrap();
        let ids = sketch_ids(&s);
        assert_eq!(ids.curves.len(), 1);
        assert_eq!(ids.points.len(), 1);
        assert_ne!(ids.curves[0].idx, 0);
        let json = serde_json::to_string(&s).unwrap();
        let c = ids.curves[0];
        assert!(
            json.contains(&format!("{{\"idx\":{},\"version\":{}}}", c.idx, c.version)),
            "curve id {c:?} not in {json}"
        );
        // Created: what is in `after` and not `before`.
        let created = new_ids(&ids, &tools::SketchIds::default());
        assert_eq!(created, ids);
        assert_eq!(
            new_ids(&tools::SketchIds::default(), &ids),
            tools::SketchIds::default()
        );
    }

    #[test]
    fn sketch_edits_come_as_an_object_an_array_or_a_batch() {
        let circle = json!({ "type": "add_circle", "center": { "x": 0.0, "y": 0.0 }, "radius": 5.0, "construction": false });
        assert!(matches!(
            sketch_op_from_json(&circle),
            Ok(SketchOp::AddCircle { .. })
        ));
        let array = json!([circle.clone(), circle.clone()]);
        assert!(matches!(sketch_op_from_json(&array), Ok(SketchOp::Batch(ops)) if ops.len() == 2));
        let batch = json!({ "type": "batch", "ops": [circle.clone()] });
        assert!(matches!(sketch_op_from_json(&batch), Ok(SketchOp::Batch(ops)) if ops.len() == 1));
        let specs = json!({ "type": "add_constraints", "specs": [] });
        assert!(
            matches!(sketch_op_from_json(&specs), Ok(SketchOp::AddConstraints(v)) if v.is_empty())
        );
        assert!(sketch_op_from_json(&json!({ "type": "not_an_edit" })).is_err());
    }

    /// The forms the edit_sketch reference gives, each as the engine reads it.
    #[test]
    fn the_edit_sketch_reference_examples_parse() {
        let p = json!({ "x": 1.0, "y": 2.0 });
        let id = json!({ "idx": 1, "version": 1 });
        let examples = [
            json!({ "type": "add_polyline", "points": [p, p], "closed": false, "construction": false }),
            json!({ "type": "add_center_rectangle", "center": p, "corners": [p, p, p, p], "construction": false }),
            json!({ "type": "add_arc", "center": p, "start": p, "end": p, "construction": false }),
            json!({ "type": "add_point", "pos": p }),
            json!({ "type": "add_ellipse", "center": p, "major": p, "minor": 2.0, "construction": false }),
            json!({ "type": "add_bezier", "points": [p, p, p, p], "construction": false }),
            json!({ "type": "add_spline", "points": [p, p, p], "periodic": false, "start_tangent": null, "end_tangent": null, "construction": false }),
            json!({ "type": "add_polygon", "center": p, "radius": 10.0, "angle": 0.0, "sides": 6, "inscribed": false, "construction": false }),
            json!({ "type": "slot", "source": id, "width": 4.0, "equal_to": null, "construction": false }),
            json!({ "type": "fillet", "corner": id, "radius": 3.0, "equal_to": null }),
            json!({ "type": "chamfer", "corner": id, "d1": 1.0, "d2": 1.0, "equal_to": null }),
            json!({ "type": "trim", "picks": [[id, p]], "points": [] }),
            json!({ "type": "extend", "curve": id, "end": id, "to": p, "by": null }),
            json!({ "type": "split", "curve": id, "at": [p] }),
            json!({ "type": "delete", "curves": [id], "points": [], "dimensions": [], "constraints": [] }),
            json!({ "type": "set_construction", "curves": [id], "construction": true }),
            json!({ "type": "move_points", "moves": [[id, p]] }),
            json!({ "type": "set_geometry", "points": [[id, p]], "radii": [[id, 5.0]] }),
            json!({ "type": "scale", "center": p, "factor": 2.0 }),
            json!({ "type": "mirror", "axis": id, "curves": [id] }),
            json!({ "type": "mirror", "axis": "YAxis", "curves": [id] }),
            json!({ "type": "mirror", "axis": { "Curve": id }, "curves": [id] }),
            json!({ "type": "offset", "chain": [[id, false]], "distance": 2.0, "left": true, "label": [0.0, 0.0] }),
            json!({ "type": "add_constraint", "constraints": [{ "Coincident": [{ "Point": id }, { "Point": id }] }], "label": "Add coincident" }),
            json!({ "type": "add_constraint", "constraints": [{ "Horizontal": { "Line": { "Curve": id } } }] }),
            json!({ "type": "add_constraint", "constraints": [{ "Equal": [{ "Curve": id }, { "Curve": id }] }] }),
            json!({ "type": "add_constraint", "constraints": [{ "FixPoint": { "Point": id } }] }),
            json!({ "type": "add_constraints", "specs": [{ "Coincident": [{ "At": p }, { "Origin": null }] }] }),
            json!({ "type": "set_dimension_value", "id": id, "value": 12.0 }),
            json!({ "type": "set_dimension_driven", "id": id, "driven": true }),
            json!({ "type": "set_dimension_expr", "id": id, "expr": null }),
            json!({ "type": "move_dimension_label", "id": id, "offset": 1.0, "along": 0.0 }),
            json!({
                "type": "set_dimension",
                "dimension": { "kind": { "Horizontal": { "a": id, "b": id } }, "value": 30.0, "offset": 5.0, "along": 0.0, "driven": false },
                "moves": [], "radii": []
            }),
            json!({ "type": "set_dimension", "dimension": { "kind": { "Diameter": { "curve": id } }, "value": 12.0, "offset": 0.0 }, "moves": [], "radii": [] }),
            json!({ "type": "add_text", "origin": p, "dir": p, "height": 5.0, "style": { "text": "Hi", "font": "Inter", "bold": false, "italic": false, "mirror_h": false, "mirror_v": false } }),
        ];
        for ex in &examples {
            if let Err(e) = sketch_op_from_json(ex) {
                panic!("{ex} does not parse: {e}");
            }
        }
    }

    /// add_feature makes a Variable (listed as #name) above the feature `before` names, which a
    /// feature's expression then follows, and an Image a scan's size at its dpi; an unknown
    /// type's error lists the types.
    #[test]
    fn add_feature_makes_variables_and_images() {
        let mut world = World::new();
        world.insert_resource(ActiveDocument::new(Document::new("Doc")));
        world.insert_resource(crate::WorkspaceUnits::default());
        fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
            serde_json::from_value(v).unwrap()
        }
        fn volume(world: &World) -> f64 {
            let d = &world.resource::<ActiveDocument>().doc;
            cadrs_core::rebuild::build(&d.elements[0].active_features())
                .parts
                .iter()
                .map(|q| q.mass.as_ref().unwrap().volume)
                .sum()
        }
        let sketch = add_sketch(
            &mut world,
            &p(json!({ "plane": "Top", "entities": [
            { "type": "rectangle", "x0": 0, "y0": 0, "x1": 10, "y1": 10 },
        ] })),
        )
        .unwrap();
        super::extrude(
            &mut world,
            &p(json!({ "sketch": sketch["sketch"], "depth": 5 })),
        )
        .unwrap();
        add_feature(
            &mut world,
            &p(json!({ "type": "Variable", "before": "Sketch 1",
                "params": { "name": "height", "expr": "12 mm", "description": "tall" } })),
        )
        .unwrap();
        let features = studio_features(&world, None).unwrap();
        assert_eq!(features[0].name, "#height");
        let FeatureKind::Variable(v) = &features[0].kind else {
            panic!("a Variable first");
        };
        assert_eq!((v.value, v.description.as_str()), (12.0, "tall"));
        // One undo step takes it away again, wherever it went.
        let undo = world.resource::<ActiveDocument>().history.undo_len();
        assert!(undo > 0);
        edit_feature(
            &mut world,
            &p(json!({ "name": "Extrude 1", "params": { "depth_expr": "#height + 1 mm" } })),
        )
        .unwrap();
        assert!((volume(&world) - 1300.0).abs() < 1e-6, "{}", volume(&world));
        // A number is taken in the type's unit; a name in use, or a bad one, is refused.
        add_feature(
            &mut world,
            &p(json!({ "type": "variable", "params": { "name": "turn", "var_type": "Angle", "value": 30 } })),
        )
        .unwrap();
        let features = studio_features(&world, None).unwrap();
        let FeatureKind::Variable(v) = &features.last().unwrap().kind else {
            panic!("a Variable last");
        };
        assert_eq!(v.expr, "30 deg");
        for bad in [
            json!({ "name": "height", "expr": "1 mm" }),
            json!({ "name": "1x", "expr": "1 mm" }),
        ] {
            assert!(
                add_feature(&mut world, &p(json!({ "type": "Variable", "params": bad }))).is_err()
            );
        }
        assert!(
            add_feature(&mut world, &p(json!({ "type": "Variable", "before": "Nope", "params": { "name": "w", "expr": "1 mm" } })))
                .unwrap_err()
                .contains("Nope")
        );

        // A 60 × 30 px picture at 300 dpi is 5.08 × 2.54 mm.
        let dir = std::env::temp_dir().join(format!("cadrs-mcp-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("scan.png");
        image::RgbaImage::from_pixel(60, 30, image::Rgba([200, 30, 30, 255]))
            .save(&file)
            .unwrap();
        add_feature(
            &mut world,
            &p(json!({ "type": "Image", "params": {
                "file": file, "plane": "Front", "center": [1, 2], "dpi": 300, "rotation": 5,
            } })),
        )
        .unwrap();
        let features = studio_features(&world, None).unwrap();
        let FeatureKind::Image(x) = &features.last().unwrap().kind else {
            panic!("an Image last");
        };
        assert!((x.width - 5.08).abs() < 1e-9 && (x.height - 2.54).abs() < 1e-9);
        assert_eq!(
            (x.plane, x.center, x.rotation),
            (PlaneRef::Front, [1.0, 2.0], 5.0)
        );
        // A width alone keeps the aspect.
        add_feature(
            &mut world,
            &p(json!({ "type": "image", "params": { "file": file, "width": 40 } })),
        )
        .unwrap();
        let features = studio_features(&world, None).unwrap();
        let FeatureKind::Image(x) = &features.last().unwrap().kind else {
            panic!("an Image last");
        };
        assert_eq!((x.width, x.height, x.plane), (40.0, 20.0, PlaneRef::Top));
        std::fs::remove_dir_all(&dir).ok();

        let e = add_feature(&mut world, &p(json!({ "type": "Ribbon" }))).unwrap_err();
        assert!(e.contains("Variable") && e.contains("Image"), "{e}");
    }

    /// Every type in the table answers to its name in any spelling, builds its defaults and
    /// takes an empty patch; the names don't collide; a nested type (a sheet metal Flange)
    /// takes its fields at the top of `params`, in add_feature and edit_feature alike.
    #[test]
    fn every_feature_type_builds_and_takes_its_fields() {
        let mut seen = std::collections::HashSet::new();
        for t in FEATURE_TYPES {
            for n in std::iter::once(t.name).chain(t.aliases.iter().copied()) {
                assert!(seen.insert(type_key(n)), "{n} twice");
                assert_eq!(feature_type(&n.to_ascii_uppercase()).unwrap().name, t.name);
            }
            if let Some(make) = t.template {
                let kind = make();
                assert_eq!(patched(&kind, &Value::Null).unwrap(), kind, "{}", t.name);
                assert_eq!(patched(&kind, &json!({})).unwrap(), kind, "{}", t.name);
            }
        }
        assert_eq!(
            feature_type("sheet_metal_model").unwrap().name,
            "SheetMetalModel"
        );
        assert_eq!(feature_type("bend-relief").unwrap().name, "BendRelief");

        let mut world = World::new();
        world.insert_resource(ActiveDocument::new(Document::new("Doc")));
        world.insert_resource(crate::WorkspaceUnits::default());
        fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
            serde_json::from_value(v).unwrap()
        }
        fn flange(world: &World) -> (f64, f64) {
            let features = studio_features(world, None).unwrap();
            match &features.last().unwrap().kind {
                FeatureKind::SheetMetal(
                    cadrs_core::sheetmetal_features::SheetMetalFeature::Flange(f),
                ) => (f.distance, f.angle),
                k => panic!("a Flange last, not {k:?}"),
            }
        }
        let out = add_feature(
            &mut world,
            &p(json!({ "type": "flange", "params": { "distance": 12.5, "angle": 60 } })),
        )
        .unwrap();
        assert_eq!(out["feature"], "Flange 1");
        assert_eq!(flange(&world), (12.5, 60.0));
        edit_feature(
            &mut world,
            &p(json!({ "name": "Flange 1", "params": { "angle": 75 } })),
        )
        .unwrap();
        assert_eq!(flange(&world), (12.5, 75.0));
        for t in [
            "MateConnector",
            "CompositePart",
            "PublishGeometry",
            "SheetMetalModel",
            "Bend",
            "Derived",
        ] {
            add_feature(&mut world, &p(json!({ "type": t }))).unwrap();
        }

        assert!(add_feature(&mut world, &p(json!({ "type": "Custom" }))).is_ok());
        assert!(add_feature(&mut world, &p(json!({ "type": "CustomFeature" }))).is_ok());
        let e = add_feature(&mut world, &p(json!({ "type": "Nope" }))).unwrap_err();
        assert!(
            e.contains("SheetMetalModel") && e.contains("MateConnector"),
            "{e}"
        );
    }

    /// A Rib: a wall along an open sketch line on a plane above a plate, its thickness split
    /// across the line, run down to the plate and joined to it.
    #[test]
    fn a_rib_is_a_wall_down_to_the_part() {
        let mut world = World::new();
        world.insert_resource(ActiveDocument::new(Document::new("Doc")));
        world.insert_resource(crate::WorkspaceUnits::default());
        fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
            serde_json::from_value(v).unwrap()
        }
        fn parts(world: &World) -> Vec<f64> {
            let d = &world.resource::<ActiveDocument>().doc;
            cadrs_core::rebuild::build(&d.elements[0].active_features())
                .parts
                .iter()
                .map(|q| q.mass.as_ref().unwrap().volume)
                .collect()
        }
        // A 40 × 40 × 5 plate.
        let plate = add_sketch(
            &mut world,
            &p(json!({ "plane": "Top", "entities": [
                { "type": "rectangle", "x0": -20, "y0": -20, "x1": 20, "y1": 20 },
            ] })),
        )
        .unwrap();
        super::extrude(
            &mut world,
            &p(json!({ "sketch": plate["sketch"], "depth": 5 })),
        )
        .unwrap();
        add_feature(
            &mut world,
            &p(json!({ "type": "Plane", "params": {
                "entities": [{ "Plane": "Top" }], "offset": 20, "offset_expr": "20 mm",
            } })),
        )
        .unwrap();
        // A 30 mm line 20 mm above the plate.
        let line = add_sketch(
            &mut world,
            &p(json!({ "plane_feature": "Plane 1", "entities": [
                { "type": "line", "x0": -15, "y0": 0, "x1": 15, "y1": 0 },
            ] })),
        )
        .unwrap();
        let curve = &line["curves"][0]["id"];
        let out = add_feature(
            &mut world,
            &p(json!({ "type": "rib", "params": {
                "curves": [[line["id"], curve]], "flip": true,
                "thickness": 3.0, "thickness_expr": "3 mm",
            } })),
        )
        .unwrap();
        assert_eq!(out["feature"], "Rib 1");
        assert!(out.get("error").is_none(), "{out}");
        // One part: the plate (8000) and a 30 × 3 wall from z 20 down to the plate's top at 5.
        let v = parts(&world);
        assert_eq!(v.len(), 1, "{v:?}");
        assert!((v[0] - (8000.0 + 30.0 * 3.0 * 15.0)).abs() < 1e-3, "{v:?}");
    }

    /// list_feature_types names every type add_feature takes, with fields; one type's defaults
    /// are the JSON add_feature merges `params` over (a Flange's under its two tags); an
    /// unknown name is refused with the list.
    #[test]
    fn list_feature_types_matches_add_feature() {
        let all = list_feature_types(&tools::ListFeatureTypes { kind: None }).unwrap();
        let types = all["types"].as_array().unwrap();
        assert_eq!(types.len(), FEATURE_TYPES.len());
        for t in types {
            let name = t["type"].as_str().unwrap();
            assert!(feature_type(name).is_some(), "{name}");
            assert!(
                !t["fields"].as_array().unwrap().is_empty() || name == "DeletePart",
                "{name} has no fields"
            );
        }
        let one = |name: &str| {
            list_feature_types(&tools::ListFeatureTypes {
                kind: Some(name.into()),
            })
        };
        let flange = one("flange").unwrap();
        assert_eq!(flange["type"], "Flange");
        assert!(flange["defaults"]["distance"].is_number(), "{flange}");
        let extrude = one("Extrude").unwrap();
        assert_eq!(extrude["defaults"]["depth"], 25.0);
        let var = one("variable").unwrap();
        assert_eq!(var["defaults"]["var_type"], "Length");
        assert_eq!(one("LinearPattern").unwrap()["type"], "Pattern");
        assert!(one("Nope").unwrap_err().contains("Extrude"));
        // The defaults, given back as params, make the same feature.
        for t in FEATURE_TYPES {
            if let Some(make) = t.template {
                let d = type_defaults(t);
                assert_eq!(patched(&make(), &d).unwrap(), make(), "{}", t.name);
            }
        }
    }
}
