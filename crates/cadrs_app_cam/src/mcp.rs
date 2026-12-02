//! The MCP server's CAM tools (issue #278): read a CAM Studio (`get_cam`) and choose its job's
//! machine (`set_cam_machine`), as the Machine dialog does by hand: the same commands, so each
//! change is one undo step of the open document. The app's shared part hands the calls here
//! ([`cadrs_app::areas`]).

use bevy::prelude::*;
use cadrs_app::ActiveDocument;
use cadrs_app::mcp_machine::{assembly, catalogue_machine, doc};
use cadrs_core::ElementId;
use cadrs_core::cam::{CamStudio, Edit, EditCam, MachineSource, Mating, OpKind};
use cadrs_mcp::{Call, tools};
use serde_json::{Value, json};

/// The CAM Studio's calls, answered; `None` for any other.
pub fn calls(world: &mut World, call: &Call) -> Option<Result<Value, String>> {
    match call {
        Call::GetCam(p) => Some(get_cam(world, p)),
        Call::SetCamMachine(p) => Some(set_cam_machine(world, p)),
        _ => None,
    }
}

/// To the micrometre (and no "-0").
fn round(x: f64) -> f64 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// The CAM Studio tab a call names, else the active tab when it is one, else the document's
/// only one.
fn cam_studio<'a>(
    d: &'a ActiveDocument,
    name: Option<&str>,
) -> Result<(ElementId, &'a CamStudio), String> {
    let all: Vec<_> = d
        .doc
        .elements
        .iter()
        .filter_map(|e| e.cam().map(|c| (e, c)))
        .collect();
    let found = match name {
        Some(n) => all.iter().find(|(e, _)| e.name == n).ok_or_else(|| {
            format!(
                "no CAM Studio named {n:?}; the CAM Studios are {}",
                all.iter()
                    .map(|(e, _)| e.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?,
        None => all
            .iter()
            .find(|(e, _)| d.active == Some(e.id))
            .or(if all.len() == 1 { all.first() } else { None })
            .ok_or("name the CAM Studio (cam): the active tab is not one")?,
    };
    Ok((found.0.id, found.1))
}

fn describe_cam(world: &World, element: ElementId) -> Result<Value, String> {
    let d = doc(world)?;
    let e = d.doc.element(element).ok_or("the CAM Studio is gone")?;
    let cam = e.cam().ok_or("not a CAM Studio")?;
    // Toolpaths are calculated for the tab that is open.
    let computed = world
        .get_resource::<crate::Computed>()
        .filter(|_| d.active == Some(element));
    let active = cam.active().map(|j| j.id);
    let jobs: Vec<Value> = cam
        .jobs
        .iter()
        .map(|j| {
            let machine = j.machine.as_ref().map(|m| {
                json!({
                    "name": m.title(),
                    "kind": m.kind.label(),
                    "dialect": m.dialect.label(),
                    "axes": crate::dialogs::axes_summary(m),
                    "rotary_axes": m.rotary_axes(),
                    "from": match &j.machine_source {
                        Some(s) => json!({ "assembly": s.source_name, "label": s.label() }),
                        None => json!("catalogue"),
                    },
                })
            });
            let mut warnings: Vec<String> = Vec::new();
            let setups: Vec<Value> = j
                .setups
                .iter()
                .map(|s| {
                    let operations: Vec<Value> = s
                        .operations
                        .iter()
                        .map(|o| {
                            let mut v = json!({ "name": o.name, "suppressed": o.suppressed });
                            match &o.kind {
                                OpKind::Tool(t) => {
                                    v["kind"] = json!("tool");
                                    v["tool"] = json!(t.tool.name);
                                    v["number"] = json!(t.number);
                                }
                                OpKind::Toolpath(tp) => {
                                    v["kind"] = json!("toolpath");
                                    v["pattern"] = json!(tp.params.pattern.label());
                                    let done = computed.and_then(|c| c.current(o.id));
                                    v["computed"] = json!(done.is_some());
                                    if let Some(done) = done {
                                        v["warnings"] = json!(done.toolpath.warnings);
                                        warnings.extend(
                                            done.toolpath
                                                .warnings
                                                .iter()
                                                .map(|w| format!("{}: {w}", o.name)),
                                        );
                                    }
                                }
                                OpKind::WorkPlane(_) => v["kind"] = json!("work plane"),
                            }
                            v
                        })
                        .collect();
                    json!({
                        "name": s.name,
                        "program": s.program_number,
                        "suppressed": s.suppressed,
                        "mating": match s.mating {
                            Mating::Automatic => json!("automatic"),
                            Mating::Manual(o) => json!({ "manual": o.map(round) }),
                            Mating::Mount { origin, z, x } => json!({ "mount": {
                                "origin": origin.map(round), "z": z.map(round), "x": x.map(round),
                            } }),
                        },
                        "operations": operations,
                    })
                })
                .collect();
            json!({
                "name": j.name,
                "active": active == Some(j.id),
                "machine": machine,
                "setups": setups,
                "warnings": warnings,
            })
        })
        .collect();
    Ok(json!({
        "cam": e.name,
        "components": cam.components.iter().map(|c| json!({ "name": c.name, "role": format!("{:?}", c.role) })).collect::<Vec<_>>(),
        "jobs": jobs,
    }))
}

/// `get_cam`: a CAM Studio's jobs, each with its machine and where that comes from, its
/// setups with their mating, and their operations.
pub fn get_cam(world: &mut World, p: &tools::GetCam) -> Result<Value, String> {
    let (element, _) = cam_studio(doc(world)?, p.cam.as_deref())?;
    describe_cam(world, element)
}

/// `set_cam_machine`: a job's machine from the catalogue, or from an assembly of the document
/// set up as a machine (followed from then on).
pub fn set_cam_machine(world: &mut World, p: &tools::SetCamMachine) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, cam) = cam_studio(d, p.cam.as_deref())?;
    let job = match &p.job {
        Some(n) => cam.jobs.iter().find(|j| j.name == *n).ok_or_else(|| {
            format!(
                "no job named {n:?}; the jobs are {}",
                cam.jobs
                    .iter()
                    .map(|j| j.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?,
        None => cam.active().ok_or("the CAM Studio has no job")?,
    };
    let (job_id, followed) = (job.id, job.machine_source.is_some());
    let edits: Vec<Edit> = match (&p.catalogue, &p.assembly) {
        (Some(_), Some(_)) => return Err("give catalogue or assembly, not both".into()),
        (None, None) => {
            return Err("give catalogue (a machine's name) or assembly (a tab's name)".into());
        }
        (Some(name), None) => {
            let machine = catalogue_machine(name)?;
            let mut edits = Vec::new();
            if followed {
                edits.push(Edit::SetMachineSource {
                    job: job_id,
                    source: None,
                    links: Vec::new(),
                });
            }
            edits.push(Edit::SetMachine {
                job: job_id,
                machine: Some(Box::new(machine)),
            });
            edits
        }
        (None, Some(name)) => {
            let asm = assembly(d, Some(name))?;
            let source = MachineSource::workspace(&d.doc, asm).ok_or("not an Assembly")?;
            vec![Edit::SetMachineSource {
                job: job_id,
                source: Some(Box::new(source)),
                links: Vec::new(),
            }]
        }
    };
    for e in edits {
        world
            .resource_mut::<ActiveDocument>()
            .execute(&EditCam::new(element, e))
            .map_err(|e| e.to_string())?;
    }
    describe_cam(world, element)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_app::mcp_machine::set_machine;
    use cadrs_core::cam::cadrs_cam::machine::catalog;
    use cadrs_core::samples::cnc_machines as cnc;

    /// A world with the CNC machines sample open.
    fn world() -> World {
        let mut w = World::new();
        w.insert_resource(ActiveDocument::new(cnc::document().unwrap()));
        w.insert_resource(cadrs_app::side_panel::SidePanel::default());
        w
    }

    fn undo_len(w: &World) -> usize {
        w.resource::<ActiveDocument>().history.undo_len()
    }

    #[test]
    fn the_area_answers_its_calls_and_no_other() {
        let mut w = world();
        let get = Call::GetCam(tools::GetCam {
            cam: Some("CAM 5-axis".into()),
        });
        assert!(matches!(calls(&mut w, &get), Some(Ok(_))));
        let set = Call::SetCamMachine(tools::SetCamMachine {
            cam: Some("CAM 5-axis".into()),
            job: None,
            catalogue: None,
            assembly: None,
        });
        // (Its own call, refused: neither a catalogue machine nor an assembly was given.)
        assert!(matches!(calls(&mut w, &set), Some(Err(_))));
        assert!(calls(&mut w, &Call::GetDocument).is_none());
    }

    #[test]
    fn the_cam_machine_comes_from_the_catalogue_or_an_assembly() {
        let mut w = world();
        let cam = |c: &str| tools::GetCam {
            cam: Some(c.into()),
        };
        let v = get_cam(&mut w, &cam("CAM 5-axis")).unwrap();
        let job = &v["jobs"][0];
        assert_eq!(job["machine"]["from"]["assembly"], json!("5-axis mill"));
        assert_eq!(job["machine"]["axes"], json!("Z B · Y X C"));
        assert_eq!(job["machine"]["rotary_axes"], json!(2));
        let ops = job["setups"][0]["operations"].as_array().unwrap();
        assert!(
            ops.iter()
                .any(|o| o["kind"] == json!("toolpath") && o["pattern"].is_string())
        );
        assert!(
            ops.iter()
                .any(|o| o["kind"] == json!("tool") && o["number"] == json!(1))
        );
        assert!(job["setups"][0]["mating"].is_object() || job["setups"][0]["mating"].is_string());
        // With no CAM Studio named and several in the document, it asks which.
        assert!(get_cam(&mut w, &tools::GetCam { cam: None }).is_err());
        // To a catalogue machine: the source let go, then the machine set.
        let set = |catalogue: Option<&str>, assembly: Option<&str>| tools::SetCamMachine {
            cam: Some("CAM 5-axis".into()),
            job: None,
            catalogue: catalogue.map(str::to_string),
            assembly: assembly.map(str::to_string),
        };
        let first = catalog().remove(0);
        let v = set_cam_machine(&mut w, &set(Some(&first.model), None)).unwrap();
        assert_eq!(v["jobs"][0]["machine"]["from"], json!("catalogue"));
        assert_eq!(v["jobs"][0]["machine"]["name"], json!(first.title()));
        let steps = undo_len(&w);
        assert_eq!(steps, 2);
        // To another assembly's machine: one step.
        let v = set_cam_machine(&mut w, &set(None, Some("4-axis mill"))).unwrap();
        assert_eq!(
            v["jobs"][0]["machine"]["from"]["assembly"],
            json!("4-axis mill")
        );
        assert_eq!(v["jobs"][0]["machine"]["axes"], json!("Z · Y X A"));
        assert_eq!(undo_len(&w), steps + 1);
        // What it refuses.
        assert!(set_cam_machine(&mut w, &set(None, None)).is_err());
        assert!(set_cam_machine(&mut w, &set(Some("x"), Some("y"))).is_err());
        let e = set_cam_machine(&mut w, &set(Some("Lathe 9000"), None)).unwrap_err();
        assert!(e.contains("no catalogue machine"), "{e}");
        let e = set_cam_machine(&mut w, &set(None, Some("Test piece"))).unwrap_err();
        assert!(e.contains("not an Assembly"), "{e}");
        // An assembly that is no machine is refused with why, and nothing changes.
        set_machine(
            &mut w,
            &tools::SetMachine {
                assembly: Some("3-axis mill".into()),
                clear: true,
                ..Default::default()
            },
        )
        .unwrap();
        let steps = undo_len(&w);
        let e = set_cam_machine(&mut w, &set(None, Some("3-axis mill"))).unwrap_err();
        assert!(e.contains("not set up as a machine"), "{e}");
        assert_eq!(undo_len(&w), steps);
    }
}
