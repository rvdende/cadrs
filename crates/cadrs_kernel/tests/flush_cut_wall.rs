//! A cut whose wall runs on in the plane of a face of the target is one face with it, all along
//! (Onshape's pedal in the kids cart: Extrude 5 cuts a plate down to the face of a block under
//! it, and the wall beyond the block was a face of its own, so a sketch on the face had
//! neither its outline nor the region Onshape extrudes from it).

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::native::topo::CheckLevel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3};

fn boxed(k: &mut NativeKernel, lo: [f64; 3], hi: [f64; 3]) -> BodyId {
    let pts = [
        (lo[0], lo[1]),
        (hi[0], lo[1]),
        (hi[0], hi[1]),
        (lo[0], hi[1]),
    ];
    let outer = Loop {
        curves: (0..4)
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % 4]);
                Curve2::Line {
                    a: Point2::new(a.0, a.1),
                    b: Point2::new(b.0, b.1),
                    source: None,
                }
            })
            .collect(),
    };
    let plane = Plane {
        origin: Point3::new(0.0, 0.0, lo[2]),
        ..Plane::top()
    };
    let region = Region {
        outer,
        holes: vec![],
        source: None,
    };
    k.extrude(
        &Profile::new(plane, vec![region]),
        Extent::Blind(hi[2] - lo[2]),
    )
    .unwrap()
    .bodies[0]
}

#[test]
fn a_cut_wall_flush_with_a_face_is_one_face_with_it() {
    let mut k = NativeKernel::new();
    let plate = boxed(&mut k, [-20.6, -35.0, 0.0], [24.5, 35.0, 2.0]);
    let block = boxed(&mut k, [-9.0, -24.6, -20.6], [-5.0, -8.2, 0.0]);
    let joined = k.boolean(BoolOp::Union, plate, &[block]).unwrap().bodies[0];
    let tool = boxed(&mut k, [-5.0, -24.6, -23.0], [15.9, 28.5, 2.0]);
    let cut = k.boolean(BoolOp::Subtract, joined, &[tool]).unwrap();
    assert_eq!(cut.bodies.len(), 1);
    let b = cut.bodies[0];
    let issues = k.get(b).unwrap().check_with(CheckLevel::Full);
    assert!(issues.is_empty(), "invalid body: {issues:?}");
    let at_x = |x: f64| {
        k.faces(b)
            .unwrap()
            .into_iter()
            .filter(|f| {
                f.plane
                    .as_ref()
                    .is_some_and(|p| p.normal.x.abs() > 0.999 && (f.center.x - x).abs() < 1e-9)
            })
            .map(|f| f.area)
            .collect::<Vec<f64>>()
    };
    // The block's end (16.4 × 20.6) and the wall above it and beyond (53.1 × 2).
    let faces = at_x(-5.0);
    assert_eq!(faces.len(), 1, "one face at x = -5, not {faces:?}");
    assert!(
        (faces[0] - (16.4 * 20.6 + 53.1 * 2.0)).abs() < 1e-6,
        "area {}",
        faces[0]
    );
}
