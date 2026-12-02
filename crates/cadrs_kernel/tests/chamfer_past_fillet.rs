//! A rim chamfered wider than the face beside it, where the face beyond is turned about the
//! same axis: the chamfer runs on across the narrow face to where its line meets the face
//! beyond (an Onshape document, "test filet": a stepped ring whose step is filleted 5 mm, its
//! outer top rim then chamfered 7 mm over the 5 mm of flat the fillet leaves). The narrow face
//! goes whole and the face beyond is cut back to that circle; the chamfer used to stop where
//! the flat would have been and leave a lip between itself and the fillet.
//!
//! Expected volumes are the profiles' integrals about the axis, worked out apart from the
//! kernel (the chamfer's line r + z = 45 − d, where d is the chamfer, against the fillet's
//! circle).

use cadrs_kernel::native::*;
use cadrs_kernel::*;
use nalgebra::{Point3, Unit, Vector3};

fn cylinder(k: &mut NativeKernel, r: f64, z0: f64, h: f64) -> BodyId {
    k.primitive(&Primitive::Cylinder {
        base: Point3::new(0.0, 0.0, z0),
        axis: Unit::new_normalize(Vector3::z()),
        radius: r,
        height: h,
    })
    .unwrap()
    .bodies[0]
}

/// The edge of `b` that is the circle of radius `r` at height `z`.
fn circle(k: &NativeKernel, b: BodyId, r: f64, z: f64) -> EdgeId {
    k.edges(b)
        .unwrap()
        .iter()
        .find(|e| {
            let p = e.mid;
            (p.z - z).abs() < 1e-6 && ((p.x * p.x + p.y * p.y).sqrt() - r).abs() < 1e-6
        })
        .unwrap_or_else(|| panic!("no circle r {r} at z {z}"))
        .id
}

/// The test document's part before its chamfer: a ring r 35 x 10 mm and a hub r 25 x 20 mm
/// round a r 15 bore, the step between them filleted `fillet`.
fn stepped_ring(k: &mut NativeKernel, fillet: f64) -> BodyId {
    let ring = cylinder(k, 35.0, 0.0, 10.0);
    let hub = cylinder(k, 25.0, 0.0, 20.0);
    let both = k.boolean(BoolOp::Union, ring, &[hub]).unwrap().bodies[0];
    let bore = cylinder(k, 15.0, -1.0, 22.0);
    let body = k.boolean(BoolOp::Subtract, both, &[bore]).unwrap().bodies[0];
    let step = circle(k, body, 25.0, 10.0);
    k.fillet(body, &[step], fillet).unwrap().bodies[0]
}

/// `edge` of `body` chamfered `d`: sound, of volume `want`, with `faces` faces, none of them a
/// sliver (the lip was a 125 mm² cone; at the flat's exact width, a flat face of no area).
fn chamfered(k: &mut NativeKernel, body: BodyId, edge: EdgeId, d: f64, want: f64, faces: usize) {
    let out = k
        .chamfer_with(
            body,
            &[edge],
            &ChamferOpts::new(ChamferSpec::EqualDistance(d)),
        )
        .unwrap()
        .bodies[0];
    let problems = k.get(out).unwrap().check();
    assert!(problems.is_empty(), "chamfer {d}: {problems:?}");
    let v = k.mass_properties(out).unwrap().volume;
    assert!(
        (v - want).abs() < 0.01,
        "chamfer {d}: volume {v}, want {want}"
    );
    let fs = k.faces(out).unwrap();
    let areas: Vec<f64> = fs.iter().map(|f| f.area).collect();
    assert_eq!(fs.len(), faces, "chamfer {d}: faces {areas:?}");
    assert!(
        areas.iter().all(|&a| a > 50.0),
        "chamfer {d}: a sliver among {areas:?}"
    );
}

/// The document's own: 7 mm over the 5 mm flat. The chamfer meets the fillet at r 27, z 11.
#[test]
fn chamfer_past_the_flat_onto_a_fillet() {
    let mut k = NativeKernel::new();
    let body = stepped_ring(&mut k, 5.0);
    let rim = circle(&k, body, 35.0, 10.0);
    chamfered(&mut k, body, rim, 7.0, 39753.2796, 7);
}

/// 6 mm: the line meets the fillet nearer its foot (r 28.87).
#[test]
fn chamfer_a_little_past_the_flat() {
    let mut k = NativeKernel::new();
    let body = stepped_ring(&mut k, 5.0);
    let rim = circle(&k, body, 35.0, 10.0);
    chamfered(&mut k, body, rim, 6.0, 41123.1293, 7);
}

/// Exactly the flat's width: the flat goes whole and the chamfer meets the fillet at its
/// foot, with no flat face of no area left between them.
#[test]
fn chamfer_as_wide_as_the_flat() {
    let mut k = NativeKernel::new();
    let body = stepped_ring(&mut k, 5.0);
    let rim = circle(&k, body, 35.0, 10.0);
    chamfered(&mut k, body, rim, 5.0, 42244.6909, 7);
}

/// Narrower than the flat: the chamfer stays on it, as before (8 faces, the flat among them).
#[test]
fn chamfer_within_the_flat() {
    let mut k = NativeKernel::new();
    let body = stepped_ring(&mut k, 5.0);
    let rim = circle(&k, body, 35.0, 10.0);
    chamfered(&mut k, body, rim, 3.0, 43901.3574, 8);
}

/// Another fillet: 4 mm leaves 6 of flat, chamfered 6.5.
#[test]
fn chamfer_past_the_flat_onto_a_smaller_fillet() {
    let mut k = NativeKernel::new();
    let body = stepped_ring(&mut k, 4.0);
    let rim = circle(&k, body, 35.0, 10.0);
    chamfered(&mut k, body, rim, 6.5, 40181.8427, 7);
}

/// The face beyond a cone, the narrow face a cylinder's band: a disc r 35 x 10 chamfered 1 mm
/// round its top, then 10 mm round its bottom, past the 9 mm of side left. The line z = r − 25
/// meets the first chamfer's cone (z = 44 − r) at r 34.5: the side goes, the first chamfer is
/// cut back to half its width.
#[test]
fn chamfer_past_a_side_onto_a_chamfer() {
    let mut k = NativeKernel::new();
    let disc = cylinder(&mut k, 35.0, 0.0, 10.0);
    let top = circle(&k, disc, 35.0, 10.0);
    let once = k
        .chamfer(disc, &[top], ChamferSpec::EqualDistance(1.0))
        .unwrap()
        .bodies[0];
    let v = k.mass_properties(once).unwrap().volume;
    assert!((v - 38375.6015).abs() < 0.01, "{v}");
    let bottom = circle(&k, once, 35.0, 0.0);
    chamfered(&mut k, once, bottom, 10.0, 28481.9408, 4);
}
