//! Issue #456 (Publish geometry): faces copied as a surface body of their own, and an edge's
//! exact curve as a B-spline.

use cadrs_kernel::native::NativeKernel;
use cadrs_kernel::*;
use nalgebra::{Point3, Unit, Vector3};

fn p(x: f64, y: f64, z: f64) -> Point3<f64> {
    Point3::new(x, y, z)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} != {b}");
}

#[test]
fn copied_faces_are_a_sheet_and_keep_their_names() {
    let mut k = NativeKernel::new();
    let b = k
        .primitive(&Primitive::Box {
            min: p(0.0, 0.0, 0.0),
            max: p(10.0, 20.0, 30.0),
        })
        .unwrap()
        .bodies[0];
    let faces = k.faces(b).unwrap();
    // The top face and one side: they share an edge.
    let top = faces
        .iter()
        .find(|f| (f.center.z - 30.0).abs() < 1e-9)
        .unwrap()
        .id;
    let side = faces.iter().find(|f| f.center.x.abs() < 1e-9).unwrap().id;
    let r = k.copy_faces(b, &[top, side]).unwrap();
    let s = r.bodies[0];
    assert_eq!(k.body_class(s).unwrap(), BodyClass::Sheet);
    let m = k.mass_properties(s).unwrap();
    close(m.volume, 0.0);
    close(m.surface_area, 10.0 * 20.0 + 20.0 * 30.0);
    // The two copies still share their edge: 4 + 4 − 1.
    assert_eq!(k.edges(s).unwrap().len(), 7);
    // Each copy is `modified` from the face it copies, in order.
    assert_eq!(r.history.modified.len(), 2);
    assert_eq!(r.history.modified[0].1.face, top);
    assert_eq!(r.history.modified[1].1.face, side);
    // The source is untouched.
    close(k.mass_properties(b).unwrap().volume, 6000.0);
    assert!(k.copy_faces(b, &[]).is_err());
}

#[test]
fn an_edges_curve_is_exact() {
    let mut k = NativeKernel::new();
    let c = k
        .primitive(&Primitive::Cylinder {
            base: p(0.0, 0.0, 0.0),
            axis: Unit::new_normalize(Vector3::z()),
            radius: 5.0,
            height: 10.0,
        })
        .unwrap()
        .bodies[0];
    let edges = k.edges(c).unwrap();
    // A straight edge: its ends are the B-spline's end poles.
    let b = k
        .primitive(&Primitive::Box {
            min: p(0.0, 0.0, 0.0),
            max: p(10.0, 20.0, 30.0),
        })
        .unwrap()
        .bodies[0];
    for e in k.edges(b).unwrap() {
        let s = k.edge_bspline(b, e.id).unwrap();
        assert!((s.poles[0] - e.start).norm() < 1e-9);
        assert!((s.poles.last().unwrap() - e.end).norm() < 1e-9);
    }
    // A circular edge: rational, every point on it 5 from the axis.
    let circle = edges.iter().find(|e| e.circle.is_some()).unwrap();
    let s = k.edge_bspline(c, circle.id).unwrap();
    assert!(!s.weights.is_empty());
    let len = k.path_length(&[PathCurve::Bspline(s)]).unwrap();
    close(len, 2.0 * std::f64::consts::PI * 5.0);
}

#[test]
fn a_compound_of_a_solid_and_a_sheet_has_the_solids_volume() {
    let mut k = NativeKernel::new();
    let a = k
        .primitive(&Primitive::Box {
            min: p(0.0, 0.0, 0.0),
            max: p(10.0, 20.0, 30.0),
        })
        .unwrap()
        .bodies[0];
    let b = k
        .primitive(&Primitive::Box {
            min: p(20.0, 0.0, 0.0),
            max: p(30.0, 10.0, 5.0),
        })
        .unwrap()
        .bodies[0];
    let top = k
        .faces(a)
        .unwrap()
        .iter()
        .find(|f| (f.center.z - 30.0).abs() < 1e-9)
        .unwrap()
        .id;
    let sheet = k.copy_faces(a, &[top]).unwrap().bodies[0];
    let c = k.compound(&[b, sheet]).unwrap().bodies[0];
    let m = k.mass_properties(c).unwrap();
    close(m.volume, 500.0);
    close(m.surface_area, 400.0 + 200.0);
    // Its centre of mass is the solid's.
    assert!((m.center_of_mass - p(25.0, 5.0, 2.5)).norm() < 1e-6);
}
