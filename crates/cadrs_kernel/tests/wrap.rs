//! Wrap (SolidWorks' Wrap): planar regions rolled onto a cylinder keep their area (the roll keeps
//! lengths round the cylinder and along it), and thickened outward by d they hold
//! A·(d + d²/2R) (the shell between radii R and R + d under them).

use std::f64::consts::PI;

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Vector3};

fn cylinder(k: &mut NativeKernel, r: f64, h: f64) -> BodyId {
    k.extrude(
        &Profile::new(
            Plane::top(),
            vec![Region {
                outer: Loop {
                    curves: vec![Curve2::Arc {
                        center: Point2::new(0.0, 0.0),
                        radius: r,
                        start_angle: 0.0,
                        sweep: 2.0 * PI,
                        source: None,
                    }],
                },
                holes: vec![],
                source: None,
            }],
        ),
        Extent::Blind(h),
    )
    .unwrap()
    .bodies[0]
}

fn line(a: (f64, f64), b: (f64, f64)) -> Curve2 {
    Curve2::Line {
        a: Point2::new(a.0, a.1),
        b: Point2::new(b.0, b.1),
        source: None,
    }
}

/// A 10 × 4 rectangle with a round hole of radius 1 (and a slot's end arc) rolled onto the side
/// of a 10-radius cylinder: one face of area 40 − π; thickened 1 outward, 41/40 of that a mm.
#[test]
fn a_rolled_region_keeps_its_area() {
    let mut k = NativeKernel::new();
    let b = cylinder(&mut k, 10.0, 10.0);
    let side = k
        .faces(b)
        .unwrap()
        .into_iter()
        .find(|f| f.kind == SurfaceKind::Cylinder)
        .unwrap()
        .id;
    let outer = Loop {
        curves: vec![
            line((-5.0, 3.0), (5.0, 3.0)),
            line((5.0, 3.0), (5.0, 7.0)),
            line((5.0, 7.0), (-5.0, 7.0)),
            line((-5.0, 7.0), (-5.0, 3.0)),
        ],
    };
    let hole = Loop {
        curves: vec![Curve2::Arc {
            center: Point2::new(1.0, 5.0),
            radius: 1.0,
            start_angle: 0.0,
            sweep: -2.0 * PI,
            source: None,
        }],
    };
    let spec = WrapSheetSpec {
        body: b,
        face: side,
        start: Point3::new(10.0, 0.0, 0.0),
        axis: Vector3::z(),
        regions: vec![Region {
            outer,
            holes: vec![hole],
            source: None,
        }],
    };
    let sheet = k.wrap_sheet(&spec).unwrap().bodies[0];
    let issues = k.get(sheet).unwrap().check();
    assert!(issues.is_empty(), "{issues:?}");
    let faces = k.faces(sheet).unwrap();
    assert_eq!(faces.len(), 1);
    let area = 40.0 - PI;
    assert!(
        (faces[0].area - area).abs() < 1e-6 * area,
        "{} vs {area}",
        faces[0].area
    );
    let v0 = k.mass_properties(b).unwrap().volume;
    let tool = k
        .thicken_surfaces(&ThickenSpec {
            bodies: vec![sheet],
            faces: vec![],
            profiles: vec![],
            along: 1.0,
            against: 0.0,
            sharp: false,
            source: 0,
        })
        .unwrap()
        .bodies[0];
    let relief = k.mass_properties(tool).unwrap().volume;
    let want = area * (1.0 + 1.0 / 20.0);
    assert!((relief - want).abs() < 1e-6 * want, "{relief} vs {want}");
    let joined = k.boolean(BoolOp::Union, b, &[tool]).unwrap().bodies[0];
    let v = k.mass_properties(joined).unwrap().volume;
    assert!((v - v0 - want).abs() < 1e-6 * want, "{} vs {want}", v - v0);
}
