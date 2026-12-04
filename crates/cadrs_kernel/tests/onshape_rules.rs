//! Onshape's rules ([`KernelRules::Onshape`]): where Onshape's features do more than another
//! kernel's operations. One for the process, which is why these tests are a program of their
//! own.

use cadrs_kernel::native::NativeKernel;
use cadrs_kernel::native::tol::KernelRules;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Unit, Vector3};

/// A surface sweep of an open profile round a closed path with sharp corners (a stadium of
/// two lines and two arcs about the centre, which meet the lines at an angle): by Onshape's
/// rules one sheet, joined at each corner where the pieces meet (the profile lies inside every
/// turn), whose two open rims each go once round.
#[test]
fn surface_sweep_joined_at_sharp_corners() {
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let (x, r) = (17.5f64, 25.0f64);
    let y = (r * r - x * x).sqrt();
    let top = Plane::top();
    let p = |a: f64, b: f64| Point2::new(a, b);
    let line = |a, b| PathCurve::Sketch {
        plane: top,
        curve: Curve2::Line { a, b, source: None },
    };
    let arc = |from: f64, sweep: f64| PathCurve::Sketch {
        plane: top,
        curve: Curve2::Arc {
            center: p(0.0, 0.0),
            radius: r,
            start_angle: from,
            sweep,
            source: None,
        },
    };
    let a0 = y.atan2(x);
    let path = vec![
        line(p(x, y), p(x, -y)),
        arc(-a0, -(std::f64::consts::PI - 2.0 * a0)),
        line(p(-x, -y), p(-x, y)),
        arc(
            std::f64::consts::PI - a0,
            -(std::f64::consts::PI - 2.0 * a0),
        ),
    ];
    // The profile on the plane y = 0 (its normal −y): a quarter circle of radius 3 inside the
    // line x = 17.5, from (17.5, 0) up to (14.5, 3) (x across, z up).
    let plane = Plane {
        origin: Point3::origin(),
        x_dir: Unit::new_normalize(Vector3::x()),
        normal: Unit::new_normalize(-Vector3::y()),
    };
    let profile = Profile {
        plane,
        regions: vec![],
        chains: vec![Chain {
            curves: vec![Curve2::Arc {
                center: p(14.5, 0.0),
                radius: 3.0,
                start_angle: 0.0,
                sweep: std::f64::consts::FRAC_PI_2,
                source: Some(7),
            }],
            source: Some(1),
        }],
    };
    let spec = SweepSpec {
        body: BodyKind::Surface,
        path,
        control: SweepControl::None,
        corners: Default::default(),
        faces: vec![],
    };
    let r = k.sweep_with(&profile, &spec).unwrap();
    assert_eq!(r.bodies.len(), 1);
    let edges = k.edges(r.bodies[0]).unwrap();
    // Every edge but the rims is between two faces: the rims are the open edges, two loops.
    let open: Vec<_> = edges
        .iter()
        .filter(|e| e.faces.iter().filter(|f| f.is_some()).count() == 1)
        .collect();
    let near = |a: Point3<f64>, b: Point3<f64>| (a - b).norm() < 1e-6;
    let mut loops = 0;
    let mut left: Vec<_> = open.clone();
    while let Some(first) = left.pop() {
        loops += 1;
        let (start, mut at) = (first.start, first.end);
        while !near(at, start) {
            let i = left
                .iter()
                .position(|e| near(e.start, at) || near(e.end, at))
                .expect("the rim goes on");
            let e = left.remove(i);
            at = if near(e.start, at) { e.end } else { e.start };
        }
    }
    assert_eq!(loops, 2, "{} open edges", open.len());
}
