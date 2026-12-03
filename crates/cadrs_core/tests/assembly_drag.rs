//! Issue #191: dragging a part of a chain whose first link is fastened to the assembly's Origin
//! must keep the mates. The fixture is the reporter's document (`tests/fixtures/
//! issue191_assembly_tests.ron`): "serial_3_break" is three links, the first fastened to the
//! Origin, the others hung off it by revolutes. Each frame continues from the last one's result,
//! as the app's drag does ([`cadrs_app::assembly::drag`]).

use std::collections::HashMap;
use std::sync::Arc;

use cadrs_core::assembly::solver::{Pull, Solution};
use cadrs_core::assembly::{self, Assembly, InstanceId, structure};
use cadrs_core::{Document, ElementId};

fn document() -> Document {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/issue191_assembly_tests.ron"
    );
    cadrs_core::Store::load_path(std::path::Path::new(path))
        .unwrap()
        .document
}

/// The solver's model of the assembly named `name`, and its instances' solids.
fn flat(doc: &Document, name: &str) -> (Assembly, HashMap<InstanceId, Arc<cadrs_core::Solid>>) {
    let builds: HashMap<ElementId, Arc<cadrs_core::rebuild::Build>> = doc
        .elements
        .iter()
        .filter(|e| e.assembly_model().is_none())
        .map(|e| (e.id, cadrs_core::rebuild::build(e.features())))
        .collect();
    let el = doc.elements.iter().find(|e| e.name == name).unwrap();
    let asm = el.assembly_model().unwrap();
    (
        structure::solver_model(doc, asm),
        assembly::occurrence_solids(doc, asm, |e| builds.get(&e).cloned()),
    )
}

fn finite(s: &Solution) -> bool {
    s.poses.iter().all(|(_, p)| {
        p.translation.iter().all(|x| x.is_finite())
            && p.rotation.iter().flatten().all(|x| x.is_finite())
    })
}

/// Drags `instance` by the middle of its solid along a wide circle, with jumps as a fast pointer
/// makes, seen along `view`; every frame's result must hold the mates, stay finite, and leave
/// the link fastened to the Origin where it is.
fn drag_around(
    model: &Assembly,
    solids: &HashMap<InstanceId, Arc<cadrs_core::Solid>>,
    instance: InstanceId,
    fastened: InstanceId,
    view: [f64; 3],
) -> Result<(), String> {
    let mut model = model.clone();
    let (lo, hi) = solids[&instance].bounds().unwrap();
    let local = [
        (lo[0] + hi[0]) / 2.0,
        (lo[1] + hi[1]) / 2.0,
        (lo[2] + hi[2]) / 2.0,
    ];
    let start = model.instance(instance).unwrap().pose.apply(local);
    let still = model.instance(fastened).unwrap().pose;
    for k in 0..600 {
        let t = k as f64 / 30.0;
        // A wide circle about the grab point; every 25th frame a jump of half a turn.
        let a = if k % 25 == 24 { t + 3.0 } else { t };
        let r = 60.0 + 40.0 * (t * 0.7).sin();
        let target = [
            start[0] + r * a.cos(),
            start[1] + r * a.sin(),
            start[2] + 20.0 * (t * 1.3).sin(),
        ];
        let pull = Pull {
            instance,
            point: local,
            target,
            view: Some(view),
        };
        let s = assembly::drag(&model, solids, &[pull]);
        if !finite(&s) {
            return Err(format!("frame {k}: a placement is not finite"));
        }
        if !s.converged {
            return Err(format!(
                "frame {k}: the mates broke (residual {} mm)",
                s.residual
            ));
        }
        for (id, p) in s.changed(&model) {
            model.instance_mut(id).unwrap().pose = p;
        }
        let now = model.instance(fastened).unwrap().pose;
        let moved = (0..3)
            .map(|i| (now.translation[i] - still.translation[i]).abs())
            .fold(0.0f64, f64::max);
        if moved > 1e-6 {
            return Err(format!("frame {k}: the fastened link moved {moved} mm"));
        }
    }
    Ok(())
}

/// Issue #191: any link of "serial_3_break", dragged around from the top or from the default
/// isometric view, keeps the chain together and the fastened link where it is.
#[test]
fn dragging_a_chain_fastened_to_the_origin_keeps_its_mates() {
    let doc = document();
    let (model, solids) = flat(&doc, "serial_3_break");
    // The first link is the one fastened to the Origin.
    let fastened = model.instances[0].id;
    let iso = [1.0 / 3f64.sqrt(); 3];
    let mut failures = Vec::new();
    for inst in &model.instances {
        for (name, view) in [("top", [0.0, 0.0, 1.0]), ("isometric", iso)] {
            if let Err(e) = drag_around(&model, &solids, inst.id, fastened, view) {
                failures.push(format!("{} from the {name}: {e}", inst.id.0));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Issue 400: the instances tied to a dragged one are found in an assembly as it is when
/// its mates name only its own instances, and that is said: a mate that names a part inside
/// a subassembly needs the flattened assembly.
#[test]
fn the_tied_instances_say_whether_the_mates_name_only_the_assemblys_own() {
    let doc = document();
    let (model, _) = flat(&doc, "serial_3_break");
    let end = model.instances[2].id;
    let (part, own) = assembly::solver::coupled_with(&model, &[end]);
    assert!(own);
    assert_eq!(part.instances.len(), model.instances.len());
    assert_eq!(part.mates.len(), model.mates.len());
    // With an instance a mate names gone from the list, the mates no longer name only the
    // list's own.
    let mut fewer = model.clone();
    let gone = model.instances[1].id;
    fewer.instances.retain(|i| i.id != gone);
    let (part, own) = assembly::solver::coupled_with(&fewer, &[end]);
    assert!(!own);
    assert!(part.instances.iter().all(|i| i.id != gone));
    // An instance the assembly doesn't have is tied to nothing.
    let stranger = InstanceId(uuid::Uuid::from_u128(0x5712a));
    assert!(
        assembly::solver::coupled(&model, &[stranger])
            .instances
            .is_empty()
    );
}

/// Issue 400: a drag solves what the dragged instance is tied to, not the whole assembly.
/// The chain with a thousand unmated instances beside it drags as the chain alone does: the
/// same placements for its links, the others where they were, every instance answered for.
#[test]
fn a_drag_solves_only_what_the_dragged_instance_is_tied_to() {
    let doc = document();
    let (model, solids) = flat(&doc, "serial_3_break");
    let mut big = model.clone();
    let mut solids_big = solids.clone();
    let seed = model.instances[1].clone();
    for k in 0..1000u32 {
        let mut x = seed.clone();
        x.id = InstanceId(uuid::Uuid::from_u128(0xb16_0000_0000 + k as u128));
        x.pose.translation = [1000.0 + 50.0 * k as f64, 500.0, 0.0];
        solids_big.insert(x.id, solids[&seed.id].clone());
        big.instances.push(x);
    }
    let end = model.instances[2].id;
    // What the end link is tied to: the chain's three links and their mates, nothing else.
    let part = assembly::solver::coupled(&big, &[end]);
    assert_eq!(
        part.instances.iter().map(|i| i.id).collect::<Vec<_>>(),
        model.instances.iter().map(|i| i.id).collect::<Vec<_>>()
    );
    assert_eq!(part.mates.len(), model.mates.len());
    // An unmated instance is tied to itself alone.
    let alone = big.instances.last().unwrap().id;
    assert_eq!(assembly::solver::coupled(&big, &[alone]).instances.len(), 1);

    let start = model.instance(end).unwrap().pose.translation;
    let pull = Pull {
        instance: end,
        point: [0.0; 3],
        target: [start[0] + 25.0, start[1] + 15.0, start[2]],
        view: Some([0.0, 0.0, 1.0]),
    };
    let small = assembly::drag(&model, &solids, &[pull]);
    let large = assembly::drag(&big, &solids_big, &[pull]);
    assert!(small.converged && large.converged);
    assert_eq!(large.poses.len(), big.instances.len());
    for (k, i) in big.instances.iter().enumerate() {
        let (id, pose) = large.poses[k];
        assert_eq!(id, i.id);
        match small.poses.iter().find(|(x, _)| *x == id) {
            // A link: where the chain's own drag puts it.
            Some((_, alone)) => {
                for a in 0..3 {
                    assert!(
                        (pose.translation[a] - alone.translation[a]).abs() < 1e-9,
                        "link {k}: {pose:?} is not {alone:?}"
                    );
                }
            }
            // Beside the chain: not moved.
            None => assert_eq!(pose, i.pose, "instance {k} moved"),
        }
    }
    // The chain did move.
    assert!(!large.changed(&big).is_empty());
    assert!(large.changed(&big).len() <= model.instances.len());
}

/// How far a placement's rotation is from orthonormal (the largest entry of RᵀR − I).
fn off_orthonormal(p: &cadrs_core::assembly::Pose) -> f64 {
    let r = p.rotation_matrix();
    (r.transpose() * r - nalgebra::Matrix3::identity())
        .abs()
        .max()
}

/// The cause of #191: a placement a little off orthonormal (as saved, or as composed with
/// rounding) comes back orthonormal from a drag, instead of a little further off each frame
/// (the error doubled every frame until the mates broke).
#[test]
fn a_drag_keeps_placements_orthonormal() {
    let doc = document();
    let (mut model, solids) = flat(&doc, "serial_3_break");
    let end = model.instances[2].id;
    let pose = &mut model.instance_mut(end).unwrap().pose;
    pose.rotation[0][1] += 1e-9;
    pose.rotation[2][0] -= 1e-9;
    let start = model.instance(end).unwrap().pose.translation;
    for k in 0..200 {
        let a = k as f64 / 20.0;
        let pull = Pull {
            instance: end,
            point: [0.0; 3],
            target: [
                start[0] + 30.0 * a.cos(),
                start[1] + 30.0 * a.sin(),
                start[2],
            ],
            view: Some([0.0, 0.0, 1.0]),
        };
        let s = assembly::drag(&model, &solids, &[pull]);
        assert!(s.converged, "frame {k}: residual {}", s.residual);
        for (id, p) in s.changed(&model) {
            model.instance_mut(id).unwrap().pose = p;
        }
        for i in &model.instances {
            let off = off_orthonormal(&i.pose);
            assert!(
                off < 1e-12,
                "frame {k}: {} is {off:e} off orthonormal",
                i.id.0
            );
        }
    }
}

/// A placement that isn't a number (a diverged solve's) is refused, not saved (#191).
#[test]
fn a_placement_that_is_not_a_number_is_refused() {
    use cadrs_core::assembly::commands::MoveInstances;
    let mut doc = document();
    let el = doc
        .elements
        .iter()
        .find(|e| e.name == "serial_3_break")
        .unwrap();
    let (element, instance) = (el.id, el.assembly_model().unwrap().instances[1].id);
    let mut pose = el.assembly_model().unwrap().instances[1].pose;
    pose.translation[0] = f64::NAN;
    let moved = MoveInstances {
        element,
        poses: vec![(instance, pose)],
        label: "Drag instance".into(),
    };
    let mut history = cadrs_core::History::default();
    assert!(history.execute(&mut doc, &moved).is_err());
    let asm = doc.element(element).unwrap().assembly_model().unwrap();
    assert!(asm.instance(instance).unwrap().pose.is_finite());
}
