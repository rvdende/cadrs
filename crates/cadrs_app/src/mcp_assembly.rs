//! The MCP server's tools for editing an assembly that is already there (issue #378): place,
//! delete, fix and hide instances (`move_instance`, `delete_instances`, `set_instances`), and
//! delete or change mates (`delete_mates`, `set_mate`). Each is the command the app's own menus
//! run, so each is one undo step of the open document.

use bevy::prelude::*;
use cadrs_core::ElementId;
use cadrs_core::assembly::commands::{
    DeleteInstances, DeleteMateFeatures, MoveInstances, SetInstancesFixed, SetInstancesHidden,
    SetMateFeature,
};
use cadrs_core::assembly::mate::MateId;
use cadrs_core::assembly::solver::SolveOptions;
use cadrs_core::assembly::{Assembly, InstanceId, Pose};
use cadrs_core::command::{Batch, Command, Scope};
use cadrs_mcp::tools;
use serde_json::{Value, json};

use crate::ActiveDocument;
use crate::mcp::{
    assembly, describe_assembly, doc, doc_mut, frame_connector, instance_named, mate_solids,
};

/// The Assembly tab a tool names, and its model.
fn model<'a>(
    d: &'a ActiveDocument,
    name: Option<&str>,
) -> Result<(ElementId, &'a Assembly), String> {
    let element = assembly(d, name)?;
    let asm = d
        .doc
        .element(element)
        .and_then(|e| e.assembly_model())
        .ok_or("not an Assembly")?;
    Ok((element, asm))
}

/// The instances a tool names (each once).
fn instances_named(
    d: &ActiveDocument,
    asm: &Assembly,
    names: &[String],
) -> Result<Vec<InstanceId>, String> {
    if names.is_empty() {
        return Err("name at least one instance".into());
    }
    let mut ids = Vec::new();
    for n in names {
        let id = instance_named(d, asm, n)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// A mate feature of an assembly by its name.
fn mate_named(asm: &Assembly, name: &str) -> Result<MateId, String> {
    asm.mates
        .iter()
        .find(|m| m.name == name)
        .map(|m| m.id)
        .ok_or_else(|| {
            let names: Vec<&str> = asm.mates.iter().map(|m| m.name.as_str()).collect();
            format!("no mate named {name:?}; the mates are {}", names.join(", "))
        })
}

/// Puts an instance at a placement, as it is given: the mates are not solved.
pub fn move_instance(world: &mut World, p: &tools::MoveInstance) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, asm) = model(d, p.assembly.as_deref())?;
    let id = instance_named(d, asm, &p.instance)?;
    let now = asm.instance(id).ok_or("the instance is gone")?.pose;
    if p.translation.is_none() && p.rotation.is_none() {
        return Err("give a translation, a rotation or both".into());
    }
    if let Some(r) = &p.rotation
        && r.axis.iter().map(|x| x * x).sum::<f64>() < 1e-24
    {
        return Err("the rotation's axis has no length".into());
    }
    let mut pose = now;
    if p.relative {
        // Turned about its own origin, then moved.
        if let Some(r) = &p.rotation {
            pose = pose.then(&Pose::rotation_about(
                now.translation,
                r.axis,
                r.angle.to_radians(),
            ));
        }
        if let Some(t) = p.translation {
            pose = pose.then(&Pose::translation(t));
        }
    } else {
        if let Some(r) = &p.rotation {
            pose.rotation = Pose::rotation_about([0.0; 3], r.axis, r.angle.to_radians()).rotation;
        }
        if let Some(t) = p.translation {
            pose.translation = t;
        }
    }
    doc_mut(world)?
        .execute(&MoveInstances {
            element,
            poses: vec![(id, pose)],
            label: "Move instance".into(),
        })
        .map_err(|e| e.to_string())?;
    describe_assembly(doc(world)?, element)
}

/// Drags a part as the pointer does ([`crate::assembly::drag::drag_through`]).
pub fn drag_part(world: &mut World, p: &tools::DragPart) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, asm) = model(d, p.assembly.as_deref())?;
    let top = instance_named(d, asm, &p.instance)?;
    let one = |inst: &cadrs_core::assembly::Instance| Assembly {
        instances: std::iter::once(inst.clone()).collect(),
        ..Default::default()
    };
    let id = match &p.part {
        // (A Part Studio instance by its first part, as a pick on it is.)
        None => match asm.instance(top) {
            Some(i) if i.source.part().is_none() => {
                cadrs_core::assembly::structure::occurrences(&d.doc, &one(i))
                    .first()
                    .map(|o| o.id)
                    .ok_or("the instance has no parts")?
            }
            _ => top,
        },
        Some(name) => {
            let inst = asm.instance(top).ok_or("the instance is gone")?;
            let child = d
                .doc
                .element(inst.source.element())
                .and_then(|e| e.assembly_model())
                .ok_or("the instance is not a subassembly: leave part out")?;
            let cid = instance_named(d, child, name)?;
            cadrs_core::assembly::structure::occurrences(&d.doc, &one(inst))
                .into_iter()
                .find(|o| o.child == Some(cid))
                .map(|o| o.id)
                .ok_or("that part is not shown in the subassembly")?
        }
    };
    let r = crate::assembly::drag::drag_through(
        world,
        element,
        id,
        p.grab,
        p.to,
        p.steps.unwrap_or(10).clamp(1, 1000),
    )?;
    let round = |x: f64| (x * 1000.0).round() / 1000.0;
    let steps: Vec<Value> = r
        .steps
        .iter()
        .map(|(at, off, held)| {
            json!({
                "at_mm": at.map(round),
                "off_mm": round(*off),
                "held_moved_mm": round(*held),
            })
        })
        .collect();
    Ok(json!({
        "steps": steps,
        "moved": r.moved,
        "posed_subassemblies": r.flexed.len(),
        "release_jump_mm": round(r.release_jump_mm),
    }))
}

/// Deletes instances, as the instance menu's Delete.
pub fn delete_instances(world: &mut World, p: &tools::DeleteInstances) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, asm) = model(d, p.assembly.as_deref())?;
    let instances = instances_named(d, asm, &p.instances)?;
    doc_mut(world)?
        .execute(&DeleteInstances { element, instances })
        .map_err(|e| e.to_string())?;
    describe_assembly(doc(world)?, element)
}

/// Fixes or frees, hides or shows instances: one undo step for both.
pub fn set_instances(world: &mut World, p: &tools::SetInstances) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, asm) = model(d, p.assembly.as_deref())?;
    let instances = instances_named(d, asm, &p.instances)?;
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    if let Some(fixed) = p.fixed {
        commands.push(Box::new(SetInstancesFixed {
            element,
            instances: instances.clone(),
            fixed,
        }));
    }
    if let Some(hidden) = p.hidden {
        commands.push(Box::new(SetInstancesHidden {
            element,
            instances,
            hidden,
        }));
    }
    if commands.is_empty() {
        return Err("give fixed, hidden or both".into());
    }
    doc_mut(world)?
        .execute(&Batch {
            label: "Set instances".into(),
            scope: Scope::Element(element),
            commands,
        })
        .map_err(|e| e.to_string())?;
    describe_assembly(doc(world)?, element)
}

/// Deletes mate features, as the mate menu's Delete.
pub fn delete_mates(world: &mut World, p: &tools::DeleteMates) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, asm) = model(d, p.assembly.as_deref())?;
    if p.mates.is_empty() {
        return Err("name at least one mate".into());
    }
    let mut mates = Vec::new();
    for n in &p.mates {
        let id = mate_named(asm, n)?;
        if !mates.contains(&id) {
            mates.push(id);
        }
    }
    doc_mut(world)?
        .execute(&DeleteMateFeatures { element, mates })
        .map_err(|e| e.to_string())?;
    describe_assembly(doc(world)?, element)
}

/// Changes a mate (its name, suppression, connectors, limits), then solves the assembly with
/// it as it now is, as its dialog's ✓ does.
pub fn set_mate(world: &mut World, p: &tools::SetMate) -> Result<Value, String> {
    let d = doc(world)?;
    let (element, asm) = model(d, p.assembly.as_deref())?;
    let id = mate_named(asm, &p.mate)?;
    let mut feature = asm.mate(id).ok_or("the mate is gone")?.clone();
    if let Some(name) = &p.name {
        if name.trim().is_empty() {
            return Err("the name is empty".into());
        }
        if asm.mates.iter().any(|m| m.id != id && m.name == *name) {
            return Err(format!("there is already a mate named {name:?}"));
        }
        feature.name = name.clone();
    }
    if let Some(s) = p.suppressed {
        feature.suppressed = s;
    }
    if p.a.is_some() || p.b.is_some() || p.limits.is_some() || p.no_limits {
        let occ = cadrs_core::assembly::structure::occurrences(&d.doc, asm);
        // The top-level instance each connector is on, to refuse a mate of one instance.
        let top_of = |c: InstanceId| occ.iter().find(|o| o.id == c).map_or(c, |o| o.top);
        let mate = feature
            .mate_mut()
            .ok_or_else(|| format!("{:?} has no connectors or limits: it is not a mate", p.mate))?;
        let mut tops = mate.connectors.map(|c| top_of(c.instance));
        for (k, f) in [&p.a, &p.b].into_iter().enumerate() {
            if let Some(f) = f {
                let (top, c) = frame_connector(d, asm, &occ, f)?;
                mate.connectors[k] = c;
                tops[k] = top;
            }
        }
        if tops[0] == tops[1] {
            return Err("a mate needs two instances".into());
        }
        if p.no_limits {
            mate.limits = None;
        }
        if let Some([lo, hi]) = p.limits {
            let ty = mate.mate_type;
            let dof = *ty
                .limit_dofs()
                .first()
                .ok_or_else(|| format!("a {} mate has no limits", ty.label()))?;
            let k = if dof.is_angle() {
                std::f64::consts::PI / 180.0
            } else {
                1.0
            };
            let mut l = mate.limits.unwrap_or_default();
            l.set(dof, Some((lo.min(hi) * k, lo.max(hi) * k)));
            mate.limits = Some(l);
        }
    }
    if p.name.is_none()
        && p.suppressed.is_none()
        && p.a.is_none()
        && p.b.is_none()
        && p.limits.is_none()
        && !p.no_limits
    {
        return Err("nothing to change: give name, suppressed, a, b, limits or no_limits".into());
    }
    // The whole assembly settles with the mate as it now is, from where the parts are.
    let mut flat = cadrs_core::assembly::structure::solver_model(&d.doc, asm);
    if let Some(slot) = flat.mates.iter_mut().find(|m| m.id == id) {
        *slot = feature.clone();
    }
    let solids = mate_solids(&d.doc, element, &flat);
    let sol = cadrs_core::assembly::solve(&flat, &solids, &SolveOptions::default());
    let poses: Vec<_> = sol.poses.iter().map(|(id, p)| (*id, *p)).collect();
    doc_mut(world)?
        .execute(&SetMateFeature {
            element,
            feature,
            poses,
        })
        .map_err(|e| e.to_string())?;
    let d = doc(world)?;
    let mut out = describe_assembly(d, element)?;
    out["solved"] = json!(sol.converged);
    if !sol.broken.is_empty() {
        let a = d.doc.element(element).and_then(|e| e.assembly_model());
        let names: Vec<String> = sol
            .broken
            .iter()
            .filter_map(|id| a.and_then(|a| a.mate(*id)).map(|f| f.name.clone()))
            .collect();
        out["broken"] = json!(names);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::Document;
    use cadrs_mcp::Call;

    fn p<T: serde::de::DeserializeOwned>(v: Value) -> T {
        serde_json::from_value(v).unwrap()
    }

    fn call(w: &mut World, c: Call) -> Result<Value, String> {
        crate::mcp::run(w, &c)
    }

    fn undo_len(w: &World) -> usize {
        w.resource::<ActiveDocument>().history.undo_len()
    }

    /// Two boxes in a Part Studio, the second renamed, each an instance of "Assembly 1".
    fn two_parts() -> World {
        let mut w = World::new();
        w.insert_resource(ActiveDocument::new(Document::new("Doc")));
        let sketch = call(
            &mut w,
            Call::AddSketch(p(json!({ "plane": "Top", "entities": [
                { "type": "rectangle", "x0": 0, "y0": 0, "x1": 10, "y1": 10 },
                { "type": "rectangle", "x0": 20, "y0": 0, "x1": 30, "y1": 10 },
            ] }))),
        )
        .unwrap();
        call(
            &mut w,
            Call::Extrude(p(json!({ "sketch": sketch["sketch"], "depth": 5 }))),
        )
        .unwrap();
        call(
            &mut w,
            Call::SetPart(p(json!({ "part": "Part 2", "name": "Pedal" }))),
        )
        .unwrap();
        for (part, fixed) in [("Part 1", true), ("Pedal", false)] {
            call(
                &mut w,
                Call::InsertInstance(p(json!({
                    "assembly": "Assembly 1", "part_studio": "Part Studio 1",
                    "part": part, "fixed": fixed,
                }))),
            )
            .unwrap();
        }
        w
    }

    /// #378: a renamed part is inserted by the name its list shows (and still by its first),
    /// and the refusal lists the names as shown.
    #[test]
    fn a_renamed_part_is_inserted_by_its_name() {
        let mut w = two_parts();
        let asm = call(
            &mut w,
            Call::GetAssembly(p(json!({ "assembly": "Assembly 1" }))),
        )
        .unwrap();
        assert_eq!(asm["instances"][1]["name"], "Pedal <1>");
        let asm = call(
            &mut w,
            Call::InsertInstance(p(json!({
                "assembly": "Assembly 1", "part_studio": "Part Studio 1", "part": "Part 2",
            }))),
        )
        .unwrap();
        assert_eq!(asm["instances"][2]["name"], "Pedal <2>");
        let e = call(
            &mut w,
            Call::InsertInstance(p(json!({
                "assembly": "Assembly 1", "part_studio": "Part Studio 1", "part": "Lever",
            }))),
        )
        .unwrap_err();
        assert!(e.contains("Part 1, Pedal"), "{e}");
    }

    /// Another Assembly is inserted whole, as a subassembly; it can't be given a part.
    #[test]
    fn an_assembly_is_inserted_as_a_subassembly() {
        let mut w = two_parts();
        call(&mut w, Call::AddAssembly(p(json!({ "name": "Line" })))).unwrap();
        let asm = call(
            &mut w,
            Call::InsertInstance(p(json!({
                "assembly": "Line", "part_studio": "Assembly 1", "translation": [100, 0, 0],
            }))),
        )
        .unwrap();
        let line = &asm["instances"][0];
        assert_eq!(line["name"], "Assembly 1 <1>", "{asm}");
        let e = call(
            &mut w,
            Call::InsertInstance(p(json!({
                "assembly": "Line", "part_studio": "Assembly 1", "part": "Pedal",
            }))),
        )
        .unwrap_err();
        assert!(e.contains("inserted whole"), "{e}");
        // Not into itself.
        assert!(
            call(
                &mut w,
                Call::InsertInstance(p(json!({
                    "assembly": "Line", "part_studio": "Line",
                }))),
            )
            .is_err()
        );
    }

    /// One instance goes on each point of a sketch (a point patterned into a grid in the
    /// sketch), all one undo step; the sketch's curves' points are not places.
    #[test]
    fn instances_go_on_a_sketchs_points() {
        let mut w = two_parts();
        call(&mut w, Call::AddPartStudio(p(json!({ "name": "Layout" })))).unwrap();
        call(
            &mut w,
            Call::AddSketch(p(json!({ "plane": "Front", "entities": [
                { "type": "point", "x": 0, "y": 0 },
                { "type": "point", "x": 50, "y": 0 },
                { "type": "point", "x": 0, "y": 50 },
                { "type": "line", "x0": 200, "y0": 0, "x1": 200, "y1": 10 },
            ] }))),
        )
        .unwrap();
        call(&mut w, Call::AddAssembly(p(json!({ "name": "Line" })))).unwrap();
        let n = undo_len(&w);
        let out = call(
            &mut w,
            Call::InsertInstance(p(json!({
                "assembly": "Line", "part_studio": "Assembly 1",
                "on_sketch_points": { "part_studio": "Layout", "sketch": "Sketch 1" },
            }))),
        )
        .unwrap();
        assert_eq!(out["inserted"], 3, "{out}");
        assert_eq!(undo_len(&w), n + 1);
        let asm = call(&mut w, Call::GetAssembly(p(json!({ "assembly": "Line" })))).unwrap();
        let mut at: Vec<String> = asm["instances"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["translation_mm"].to_string())
            .collect();
        at.sort();
        // Front: the sketch's y is world Z.
        assert_eq!(
            at,
            ["[0.0,0.0,0.0]", "[0.0,0.0,50.0]", "[50.0,0.0,0.0]"],
            "{asm}"
        );
        let e = call(
            &mut w,
            Call::InsertInstance(p(json!({
                "assembly": "Line", "part_studio": "Assembly 1",
                "on_sketch_points": { "part_studio": "Layout", "sketch": "Sketch 9" },
            }))),
        )
        .unwrap_err();
        assert!(e.contains("no sketch named"), "{e}");
    }

    /// An instance is placed, moved from where it is, fixed, hidden and deleted, each one undo
    /// step.
    #[test]
    fn instances_are_placed_set_and_deleted() {
        let mut w = two_parts();
        let n = undo_len(&w);
        let asm = move_instance(
            &mut w,
            &p(json!({ "assembly": "Assembly 1", "instance": "Pedal <1>", "translation": [5, 0, 40] })),
        )
        .unwrap();
        assert_eq!(
            asm["instances"][1]["translation_mm"],
            json!([5.0, 0.0, 40.0])
        );
        assert_eq!(undo_len(&w), n + 1);
        // From where it is: a quarter turn about Z through its origin, then 10 mm along X.
        let asm = move_instance(
            &mut w,
            &p(json!({
                "assembly": "Assembly 1", "instance": "Pedal <1>", "relative": true,
                "translation": [10, 0, 0], "rotation": { "axis": [0, 0, 1], "angle": 90 },
            })),
        )
        .unwrap();
        assert_eq!(
            asm["instances"][1]["translation_mm"],
            json!([15.0, 0.0, 40.0])
        );
        assert_eq!(
            asm["instances"][1]["rotation"],
            json!([[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]])
        );
        // Not relative: the orientation is from the Part Studio's own.
        let asm = move_instance(
            &mut w,
            &p(json!({
                "assembly": "Assembly 1", "instance": "Pedal <1>",
                "rotation": { "axis": [0, 0, 1], "angle": 0 },
            })),
        )
        .unwrap();
        assert!(asm["instances"][1].get("rotation").is_none(), "{asm}");
        assert_eq!(
            asm["instances"][1]["translation_mm"],
            json!([15.0, 0.0, 40.0])
        );
        assert!(
            move_instance(
                &mut w,
                &p(json!({ "assembly": "Assembly 1", "instance": "Pedal <1>" }))
            )
            .is_err()
        );

        let n = undo_len(&w);
        let asm = set_instances(
            &mut w,
            &p(json!({
                "assembly": "Assembly 1", "instances": ["Pedal <1>", "Part 1 <1>"],
                "fixed": false, "hidden": true,
            })),
        )
        .unwrap();
        assert_eq!(undo_len(&w), n + 1);
        for i in 0..2 {
            assert!(asm["instances"][i].get("fixed").is_none(), "{asm}");
            assert_eq!(asm["instances"][i]["hidden"], true);
        }
        let asm = delete_instances(
            &mut w,
            &p(json!({ "assembly": "Assembly 1", "instances": ["Part 1 <1>"] })),
        )
        .unwrap();
        assert_eq!(asm["instances"].as_array().unwrap().len(), 1);
        assert_eq!(asm["instances"][0]["name"], "Pedal <1>");
        let e = delete_instances(
            &mut w,
            &p(json!({ "assembly": "Assembly 1", "instances": ["Part 1 <1>"] })),
        )
        .unwrap_err();
        assert!(e.contains("Pedal <1>"), "{e}");
    }

    /// A mate is listed with its connectors and limits, renamed, moved, suppressed and deleted.
    #[test]
    fn a_mate_is_listed_changed_and_deleted() {
        let mut w = two_parts();
        let asm = call(
            &mut w,
            Call::AddMate(p(json!({
                "assembly": "Assembly 1", "mate_type": "Slider", "name": "Slide",
                "a": { "instance": "Part 1 <1>", "origin": [0, 0, 5] },
                "b": { "instance": "Pedal <1>", "origin": [20, 0, 0] },
                "limits": [0, 30],
            }))),
        )
        .unwrap();
        let m = &asm["mates"][0];
        assert_eq!(m["a"]["instance"], "Part 1 <1>");
        assert_eq!(m["a"]["origin"], json!([0.0, 0.0, 5.0]));
        assert_eq!(m["b"]["instance"], "Pedal <1>");
        assert_eq!(m["b"]["z"], json!([0.0, 0.0, 1.0]));
        assert_eq!(m["limits"]["z_mm"], json!([0.0, 30.0]));
        // The pedal's connector sits on the plate's: its origin is 20 mm back along X, 5 up.
        assert_eq!(
            asm["instances"][1]["translation_mm"],
            json!([-20.0, 0.0, 5.0])
        );

        // Its connector on the plate moves 10 mm along Y, and the pedal follows.
        let n = undo_len(&w);
        let asm = set_mate(
            &mut w,
            &p(json!({
                "assembly": "Assembly 1", "mate": "Slide", "name": "Rail",
                "a": { "instance": "Part 1 <1>", "origin": [0, 10, 5] },
                "no_limits": true,
            })),
        )
        .unwrap();
        assert_eq!(undo_len(&w), n + 1);
        assert_eq!(asm["solved"], true);
        let m = &asm["mates"][0];
        assert_eq!(m["name"], "Rail");
        assert_eq!(m["a"]["origin"], json!([0.0, 10.0, 5.0]));
        assert!(m.get("limits").is_none(), "{m}");
        assert_eq!(
            asm["instances"][1]["translation_mm"],
            json!([-20.0, 10.0, 5.0])
        );

        let asm = set_mate(
            &mut w,
            &p(json!({ "assembly": "Assembly 1", "mate": "Rail", "suppressed": true })),
        )
        .unwrap();
        assert_eq!(asm["mates"][0]["suppressed"], true);
        // What it refuses: both connectors on one instance, a name that isn't there, nothing.
        let e = set_mate(
            &mut w,
            &p(json!({
                "assembly": "Assembly 1", "mate": "Rail",
                "b": { "instance": "Part 1 <1>" },
            })),
        )
        .unwrap_err();
        assert!(e.contains("two instances"), "{e}");
        let e = set_mate(
            &mut w,
            &p(json!({ "assembly": "Assembly 1", "mate": "Slide", "suppressed": false })),
        )
        .unwrap_err();
        assert!(e.contains("Rail"), "{e}");
        assert!(
            set_mate(
                &mut w,
                &p(json!({ "assembly": "Assembly 1", "mate": "Rail" }))
            )
            .is_err()
        );

        let asm = delete_mates(
            &mut w,
            &p(json!({ "assembly": "Assembly 1", "mates": ["Rail"] })),
        )
        .unwrap();
        assert!(asm["mates"].as_array().unwrap().is_empty());
        assert_eq!(asm["instances"].as_array().unwrap().len(), 2);
    }
}
